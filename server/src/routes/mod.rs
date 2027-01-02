pub mod admin_routes;
pub mod auth_routes;
pub mod web_routes;

use crate::error::AppError;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, USER_AGENT};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chatoverlay_shared::UpdateManifest;
use serde_json::{json, Value};

pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health_check))
        .route("/api/update/latest", get(latest_update_manifest))
        .route("/releases/{asset}", get(download_release_asset))
        .route("/robots.txt", get(admin_routes::robots_txt))
        .route("/favicon.ico", get(admin_routes::favicon_ico))
        .route("/logo.svg", get(admin_routes::logo_svg))
        .route("/apple-touch-icon.png", get(admin_routes::apple_touch_icon))
        .route("/roblox-icon.png", get(admin_routes::roblox_rpc_icon))
        .route("/badges/tolyan.png", get(admin_routes::badge_tolyan_png))
        .route("/og/home.png", get(admin_routes::og_home_png))
        .route("/og/privacy.png", get(admin_routes::og_privacy_png))
        .route("/og/sessions.png", get(admin_routes::og_sessions_png))
        .route("/og/cabinet.png", get(admin_routes::og_cabinet_png))
        .route("/scene-voxel.svg", get(admin_routes::scene_voxel_svg))
        .route("/preview-game-2k.webp", get(admin_routes::preview_game_webp))
        .route("/fonts/montserrat-medium.ttf", get(admin_routes::montserrat_medium_ttf))
        .route("/fonts/montserrat-semibold.ttf", get(admin_routes::montserrat_semibold_ttf))
        .route("/", get(admin_routes::home_page))
        .route("/web-common.css", get(admin_routes::web_common_css))
        .route("/web-common.js", get(admin_routes::web_common_js))
        .route("/home.css", get(admin_routes::home_css))
        .route("/home.js", get(admin_routes::home_js))
        .route("/sessions", get(admin_routes::sessions_page))
        .route("/sessions.css", get(admin_routes::sessions_css))
        .route("/sessions.js", get(admin_routes::sessions_js))
        .route("/cabinet", get(web_routes::cabinet_page))
        .route("/cabinet.css", get(web_routes::cabinet_css))
        .route("/cabinet.js", get(web_routes::cabinet_js))
        .route("/profile", get(web_routes::cabinet_page))
        .route("/privacy", get(web_routes::legal_page))
        .route("/rules", get(web_routes::legal_page))
        .route("/legal.css", get(web_routes::legal_css))
        .route("/legal.js", get(web_routes::legal_js))
        .route("/error.css", get(web_routes::error_css))
        .route("/error.js", get(web_routes::error_js))
        .route("/api/rpc/config", get(web_routes::rpc_config_handler))
        .route("/api/rpc/place/{place_id}", get(web_routes::rpc_place_info_handler))
        .route("/api/web/me", get(web_routes::web_me_handler))
        .route("/api/web/auth/register", post(web_routes::web_register_handler))
        .route("/api/web/auth/login", post(web_routes::web_login_handler))
        .route("/api/web/auth/logout", post(web_routes::web_logout_handler))
        .route("/api/web/auth/google/start", get(web_routes::google_oauth_start))
        .route("/api/web/auth/google/callback", get(web_routes::google_oauth_callback))
        .route("/api/web/link/bio/start", post(web_routes::bio_link_start_handler))
        .route("/api/web/link/bio/verify", post(web_routes::bio_link_verify_handler))
        .route(
            "/api/web/link/ticket",
            get(web_routes::web_peek_ticket_handler).post(web_routes::web_confirm_ticket_handler),
        )
        .route("/api/web/link/code", post(web_routes::web_generate_link_code_handler))
        .route(
            "/api/web/link/manual",
            get(web_routes::web_manual_link_status_handler)
                .post(web_routes::web_manual_link_submit_handler),
        )
        .route(
            "/api/web/link/manual/cancel",
            post(web_routes::web_manual_link_cancel_handler),
        )
        .route("/api/web/profiles/unlink", post(web_routes::web_unlink_profile_handler))
        .route("/api/web/profiles/custom-nick", post(web_routes::web_set_custom_nick_handler))
        .route("/api/web/profiles/custom-nick/reset", post(web_routes::web_reset_custom_nick_handler))
        .route("/api/web/overview", get(web_routes::web_overview_handler))
        .route("/api/web/sessions", get(web_routes::web_sessions_handler))
        .route(
            "/api/web/sessions/messages",
            get(web_routes::web_session_messages_handler),
        )
        .route("/api/web/sessions/send", post(web_routes::web_session_send_handler))
        .route("/api/web/sessions/presence", post(web_routes::web_session_presence_handler))
        .route("/api/web/sessions/typing", post(web_routes::web_session_typing_handler))
        .route("/api/web/events", get(web_routes::web_events_sse))
        .route("/api/client/link-ticket", post(web_routes::client_create_link_ticket_handler))
        .route("/api/client/redeem-link-code", post(web_routes::client_redeem_link_code_handler))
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
        .route(
            "/api/admin/announcements",
            get(admin_routes::get_announcements_handler)
                .post(admin_routes::create_announcement_handler),
        )
        .route(
            "/api/admin/announcements/{id}/toggle",
            post(admin_routes::toggle_announcement_handler),
        )
        .route(
            "/api/admin/announcements/{id}/send",
            post(admin_routes::send_announcement_now_handler),
        )
        .route(
            "/api/admin/announcements/{id}/delete",
            post(admin_routes::delete_announcement_handler),
        )
        .route("/api/admin/alerts", get(admin_routes::get_security_alerts))
        .route("/api/admin/link-attempts", get(admin_routes::get_link_attempts_handler))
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
        .route(
            "/api/admin/manual-links",
            get(admin_routes::get_manual_links_handler),
        )
        .route(
            "/api/admin/manual-links/{id}/approve",
            post(admin_routes::approve_manual_link_handler),
        )
        .route(
            "/api/admin/manual-links/{id}/reject",
            post(admin_routes::reject_manual_link_handler),
        )
        .route("/api/admin/accounts", get(admin_routes::list_accounts_handler))
        .route(
            "/api/admin/accounts/{id}",
            get(admin_routes::get_account_detail_handler),
        )
        .route(
            "/api/admin/accounts/{id}/update",
            post(admin_routes::update_account_handler),
        )
        .route(
            "/api/admin/accounts/{id}/hide-server",
            post(admin_routes::set_account_hide_server_handler),
        )
        .route(
            "/api/admin/accounts/{id}/unlink",
            post(admin_routes::unlink_account_profile_handler),
        )
        .route(
            "/api/admin/accounts/{id}/link",
            post(admin_routes::link_account_profile_handler),
        )
        .route(
            "/api/admin/users/create-roblox",
            post(admin_routes::create_roblox_account_handler),
        )
        .fallback(web_routes::not_found_fallback)
        .layer(middleware::from_fn(log_preview_crawlers))
}

async fn log_preview_crawlers(req: Request, next: Next) -> Response {
    let ua = req
        .headers()
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let ua_lower = ua.to_ascii_lowercase();
    let is_crawler = ua_lower.contains("telegram")
        || ua_lower.contains("discord")
        || ua_lower.contains("twitterbot")
        || ua_lower.contains("whatsapp")
        || ua_lower.contains("vkshare")
        || ua_lower.contains("slackbot")
        || ua_lower.contains("facebookexternalhit");
    let method = req.method().clone();
    let uri = req.uri().path().to_string();
    let resp = next.run(req).await;
    if is_crawler {
        tracing::info!(
            method = %method,
            path = %uri,
            status = %resp.status().as_u16(),
            ua = %ua,
            "Preview crawler request"
        );
    }
    resp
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
    let mut manifest: UpdateManifest = serde_json::from_str(&raw)
        .map_err(|e| AppError::Internal(format!("Invalid update manifest JSON: {e}")))?;
    if manifest.size_bytes.is_none() {
        let exe_path = state.config.releases_dir.join("ChatOverlay.exe");
        if let Ok(exe_meta) = tokio::fs::metadata(&exe_path).await {
            manifest.size_bytes = Some(exe_meta.len());
        }
    }

    let mut resp = Json(manifest).into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

fn allowed_release_asset(asset: &str) -> Option<&'static str> {
    match asset {
        "ChatOverlay.exe" => Some("application/octet-stream"),
        "ChatOverlay-macos-universal.dmg" | "ChatOverlay-macos-universal-beta.dmg" => {
            Some("application/x-apple-diskimage")
        }
        "ChatOverlay-macos-universal.app.tar.gz"
        | "ChatOverlay-macos-universal-beta.app.tar.gz"
        | "ChatOverlay-linux-x86_64.tar.gz"
        | "ChatOverlay-linux-x86_64-beta.tar.gz" => Some("application/gzip"),
        "ChatOverlay-linux-x86_64.AppImage" | "ChatOverlay-linux-x86_64-beta.AppImage" => {
            Some("application/octet-stream")
        }
        _ => None,
    }
}

async fn download_release_asset(
    State(state): State<AppState>,
    axum::extract::Path(asset): axum::extract::Path<String>,
) -> Result<Response, AppError> {
    let Some(content_type) = allowed_release_asset(&asset) else {
        return Err(AppError::NotFound("Unknown release asset".to_string()));
    };

    let file_path = state.config.releases_dir.join(&asset);
    if let Ok(file) = tokio::fs::File::open(&file_path).await {
        let len = file.metadata().await.ok().map(|m| m.len());
        let stream = futures_util::stream::unfold(Some(file), |maybe_file| async move {
            use tokio::io::AsyncReadExt;
            let mut file = maybe_file?;
            let mut buf = vec![0u8; 64 * 1024];
            match file.read(&mut buf).await {
                Ok(0) | Err(_) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)), Some(file)))
                }
            }
        });
        let mut resp = Response::new(Body::from_stream(stream));
        *resp.status_mut() = StatusCode::OK;
        let headers = resp.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
        if let Some(size) = len {
            if let Ok(hv) = HeaderValue::from_str(&size.to_string()) {
                headers.insert(axum::http::header::CONTENT_LENGTH, hv);
            }
        }
        let disp = format!("attachment; filename=\"{asset}\"");
        if let Ok(hv) = HeaderValue::from_str(&disp) {
            headers.insert(CONTENT_DISPOSITION, hv);
        }
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=300"),
        );
        return Ok(resp);
    }

    let own_release_suffix = format!("/releases/{asset}");
    let is_self_redirect = |url: &str| -> bool {
        let trimmed = url.trim().trim_end_matches('/');
        if trimmed.starts_with('/') {
            return true;
        }
        let norm_base = state.config.public_base_url.trim().trim_end_matches('/');
        if !norm_base.is_empty() && trimmed.starts_with(norm_base) {
            return true;
        }
        trimmed.ends_with(&own_release_suffix) && !trimmed.contains("github.com/")
    };

    let manifest = state.latest_manifest.read().await.clone();
    if let Some(ref m) = manifest {
        if let Some(ref platforms) = m.platforms {
            for info in platforms.values() {
                if info.download_url.ends_with(&own_release_suffix)
                    && (info.download_url.starts_with("https://")
                        || info.download_url.starts_with("http://"))
                    && !is_self_redirect(&info.download_url)
                {
                    return Ok(axum::response::Redirect::temporary(&info.download_url).into_response());
                }
                if let Some(ref mirror) = info.mirror_url {
                    if mirror.ends_with(&own_release_suffix)
                        && (mirror.starts_with("https://") || mirror.starts_with("http://"))
                        && !is_self_redirect(mirror)
                    {
                        return Ok(axum::response::Redirect::temporary(mirror).into_response());
                    }
                }
            }
        }
        let ver = m.version.trim().trim_start_matches('v');
        if !ver.is_empty() && asset != "ChatOverlay.exe" {
            let gh_url = format!(
                "https://github.com/kaip0v/ChatOverlay/releases/download/v{ver}/{asset}"
            );
            return Ok(axum::response::Redirect::temporary(&gh_url).into_response());
        }
    }

    Err(AppError::NotFound(
        "Release binary not hosted on mirror".to_string(),
    ))
}
