mod analytics;
mod auth;
mod config;
mod db;
mod error;
mod rate_limit;
mod routes;
mod state;
mod ws;

use crate::config::AppConfig;
use crate::state::AppState;
use axum::http::{HeaderValue, Request};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use chatoverlay_shared::{encode_server_packet, ServerPacket, UpdateManifest};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

async fn watch_release_manifest_loop(state: AppState) {
    let manifest_path = state.config.releases_dir.join("latest.json");
    let mut last_sig: Option<(Option<std::time::SystemTime>, u64)> = None;
    let mut first_load = true;

    loop {
        if let Ok(meta) = tokio::fs::metadata(&manifest_path).await {
            let sig = (meta.modified().ok(), meta.len());
            if last_sig.as_ref() != Some(&sig) {
                last_sig = Some(sig);
                if let Ok(raw) = tokio::fs::read_to_string(&manifest_path).await {
                    if let Ok(mut manifest) = serde_json::from_str::<UpdateManifest>(&raw) {
                        if manifest.size_bytes.is_none() {
                            let exe_path = state.config.releases_dir.join("ChatOverlay.exe");
                            if let Ok(exe_meta) = tokio::fs::metadata(&exe_path).await {
                                manifest.size_bytes = Some(exe_meta.len());
                            }
                        }
                        let changed = {
                            let mut guard = state.latest_manifest.write().await;
                            let prev = guard.as_ref().map(|m| (m.version.clone(), m.sha256.clone()));
                            let next = Some((manifest.version.clone(), manifest.sha256.clone()));
                            let diff = prev != next;
                            *guard = Some(manifest.clone());
                            diff
                        };
                        if changed && !first_load {
                            tracing::info!(
                                version = %manifest.version,
                                "Detected new release manifest; notifying connected clients"
                            );
                            if let Ok(bytes) = encode_server_packet(&ServerPacket::UpdateAvailable {
                                manifest,
                            }) {
                                state.hub.broadcast_to_all_online(Arc::new(bytes)).await;
                            }
                        }
                    }
                }
            }
        }
        first_load = false;
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

async fn security_headers_middleware(req: Request<axum::body::Body>, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers
        .entry("x-content-type-options")
        .or_insert_with(|| HeaderValue::from_static("nosniff"));
    headers
        .entry("x-frame-options")
        .or_insert_with(|| HeaderValue::from_static("DENY"));
    headers
        .entry("referrer-policy")
        .or_insert_with(|| HeaderValue::from_static("no-referrer"));
    resp
}

async fn cleanup_expired_messages_loop(pool: sqlx::SqlitePool) {
    const RETENTION_7D_MS: i64 = 7 * 24 * 60 * 60 * 1000;
    // Delay the initial cleanup briefly so it does not contend with client reconnect bursts at boot.
    tokio::time::sleep(Duration::from_secs(30)).await;
    loop {
        match db::cleanup_expired_messages(&pool, RETENTION_7D_MS).await {
            Ok(deleted) if deleted > 0 => {
                tracing::info!(deleted, "Cleaned up expired (>7d) unpinned chat messages");
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to clean up expired chat messages");
            }
            _ => {}
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

async fn run_web_presence_prune_loop(state: AppState) {
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let deltas = state.hub.prune_expired_web_rooms().await;
        ws::apply_web_room_deltas(&state, deltas).await;
    }
}

async fn run_yearly_analytics_loop(state: AppState) {
    let mut tick: u64 = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let snap = state.hub.analytics_minute_snapshot().await;
        state.analytics.sample_online_minute(snap);
        tick = tick.saturating_add(1);
        if tick % 3 == 0 {
            state.flush_yearly_analytics().await;
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("Shutdown signal received; flushing pending message logs");
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("chatoverlay_server=info,tower_http=info")),
        )
        .init();

    let config = AppConfig::from_env().map_err(|e| format!("Config error: {e}"))?;
    let pool = db::init_pool(&config.database_url).await?;
    let bind_addr = config.bind_addr.clone();
    let state = AppState::new(pool, config);
    state.refresh_announcements_cache().await;
    tokio::spawn(watch_release_manifest_loop(state.clone()));
    tokio::spawn(cleanup_expired_messages_loop(state.pool.clone()));
    tokio::spawn(run_yearly_analytics_loop(state.clone()));
    tokio::spawn(run_web_presence_prune_loop(state.clone()));

    let app = Router::new()
        .merge(routes::api_router())
        .route("/ws", get(ws::ws_handler))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(security_headers_middleware))
        .layer(TraceLayer::new_for_http())
        .with_state(state.clone());

    let listener = TcpListener::bind(&bind_addr).await?;
    tracing::info!(addr = %bind_addr, "ChatOverlay server listening");
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    );
    tokio::select! {
        res = server => {
            res?;
        }
        _ = shutdown_signal() => {}
    }

    state.flush_message_logs().await;
    state.flush_yearly_analytics().await;
    Ok(())
}
