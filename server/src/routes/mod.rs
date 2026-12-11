pub mod admin_routes;
pub mod auth_routes;

use crate::error::AppError;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chatoverlay_shared::UpdateManifest;
use serde_json::{json, Value};

pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health_check))
        .route("/api/update/latest", get(latest_update_manifest))
        .route("/releases/ChatOverlay.exe", get(download_release_exe))
        .route("/robots.txt", get(admin_routes::robots_txt))
        .route("/favicon.ico", get(admin_routes::favicon_ico))
        .route("/logo.svg", get(admin_routes::logo_svg))
        .route("/apple-touch-icon.png", get(admin_routes::apple_touch_icon))
        .route("/", get(admin_routes::home_page))
        .route("/web-common.css", get(admin_routes::web_common_css))
        .route("/home.css", get(admin_routes::home_css))
        .route("/home.js", get(admin_routes::home_js))
        .route("/sessions", get(admin_routes::sessions_page))
        .route("/sessions.css", get(admin_routes::sessions_css))
        .route("/sessions.js", get(admin_routes::sessions_js))
        .route("/admin", get(admin_routes::admin_page))
        .route("/admin/styles.css", get(admin_routes::admin_css))
        .route("/admin/app.js", get(admin_routes::admin_js))
        .route("/admin/report-chat.css", get(admin_routes::report_chat_css))
        .route("/admin/reports/{id}/chat", get(admin_routes::report_chat_html_handler))
        .route("/api/auth/register", post(auth_routes::register))
        .route("/api/auth/login", post(auth_routes::login))
        .route("/api/auth/auto", post(auth_routes::auto_auth))
        .route("/api/auth/refresh", post(auth_routes::refresh))
        .route("/api/auth/logout-all", post(auth_routes::logout_all))
        .route("/api/me", get(auth_routes::me))
        .route(
            "/api/admin/session",
            get(admin_routes::get_admin_session).post(admin_routes::create_admin_session),
        )
        .route("/api/admin/logout", post(admin_routes::logout_admin_session))
        .route("/api/admin/overview", get(admin_routes::admin_overview_handler))
        .route("/api/admin/sessions", get(admin_routes::admin_sessions_handler))
        .route(
            "/api/admin/sessions/messages",
            get(admin_routes::admin_session_messages_handler),
        )
        .route(
            "/api/admin/sessions/send",
            post(admin_routes::admin_session_send_handler),
        )
        .route("/api/admin/events", get(admin_routes::admin_events_sse))
        .route("/api/admin/reports", get(admin_routes::get_reports))
        .route("/api/admin/bans", get(admin_routes::get_bans))
        .route("/api/admin/users", get(admin_routes::search_users))
        .route("/api/admin/user-detail", get(admin_routes::get_user_detail_handler))
        .route("/api/admin/verify", post(admin_routes::verify_user_handler))
        .route("/api/admin/unverify", post(admin_routes::unverify_user_handler))
        .route("/api/admin/badge/grant", post(admin_routes::grant_badge_handler))
        .route("/api/admin/badge/revoke", post(admin_routes::revoke_badge_handler))
        .route("/api/admin/color", post(admin_routes::set_user_color_handler))
        .route("/api/admin/user-tags", post(admin_routes::set_user_tags_handler))
        .route("/api/admin/ban", post(admin_routes::ban_user))
        .route("/api/admin/diagnostics", get(admin_routes::get_diagnostics_handler))
        .route("/api/admin/alerts", get(admin_routes::get_security_alerts))
        .route(
            "/api/admin/alerts/{id}/approve",
            post(admin_routes::approve_alert_handler),
        )
        .route(
            "/api/admin/alerts/{id}/ignore",
            post(admin_routes::ignore_alert_handler),
        )
        .route(
            "/api/admin/alerts/{id}/block-device",
            post(admin_routes::block_alert_device_handler),
        )
        .route(
            "/api/admin/reports/{id}/dismiss",
            post(admin_routes::dismiss_report_handler),
        )
        .route(
            "/api/admin/bans/{id}/revoke",
            post(admin_routes::revoke_ban_handler),
        )
}

async fn health_check(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    sqlx::query("SELECT 1").execute(&state.pool).await?;
    Ok(Json(json!({
        "status": "ok",
        "service": "chatoverlay",
        "version": env!("CARGO_PKG_VERSION"),
    })))
}

async fn latest_update_manifest(State(state): State<AppState>) -> Result<Response, AppError> {
    let manifest_path = state.config.releases_dir.join("latest.json");
    let raw = tokio::fs::read_to_string(&manifest_path)
        .await
        .map_err(|_| AppError::NotFound("Update manifest not published yet".to_string()))?;
    let manifest: UpdateManifest = serde_json::from_str(&raw)
        .map_err(|e| AppError::Internal(format!("Invalid update manifest JSON: {e}")))?;

    let mut resp = Json(manifest).into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

async fn download_release_exe(State(state): State<AppState>) -> Result<Response, AppError> {
    let exe_path = state.config.releases_dir.join("ChatOverlay.exe");
    let bytes = tokio::fs::read(&exe_path)
        .await
        .map_err(|_| AppError::NotFound("Release binary not hosted on mirror".to_string()))?;

    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    let headers = resp.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"ChatOverlay.exe\""),
    );
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    Ok(resp)
}
