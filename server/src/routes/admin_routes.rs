use crate::analytics::AdminYearlyAnalyticsStatus;
use crate::auth::{
    constant_time_eq, extract_cookie, hash_client_ip, is_admin_ip_allowed,
    issue_admin_session_token, verify_admin_session_token, AdminUser, ADMIN_COOKIE_NAME,
};
use crate::db::{
    admin_create_or_link_roblox_account, apply_global_ban, approve_manual_link_request,
    approve_security_alert, block_device_from_alert, create_chat_announcement,
    delete_chat_announcement, dismiss_report, fetch_public_user_summaries, fetch_user_detail,
    fetch_web_account_detail, fetch_web_admin_sender, find_local_roblox_profile,
    get_chat_announcement_by_id, grant_badge, grant_verification, ignore_security_alert,
    list_active_bans, list_chat_announcements,
    list_open_reports, list_open_security_alerts, list_pending_manual_link_requests,
    list_player_diagnostics, list_recent_link_tickets_for_admin, list_user_ids_for_target,
    list_users_paginated, AdminLinkTicketAuditRow,
    list_web_accounts_paginated, load_recent_room_messages, load_report_chat_transcript,
    purge_user_messages_from_db, reject_manual_link_request, revoke_badge, revoke_global_ban,
    revoke_verification, set_user_custom_tags, set_user_role_color, set_web_account_hide_server,
    toggle_chat_announcement, unlink_web_account_profile, update_web_account_display_name,
    ActiveBanRow, ManualLinkRequestAdminView,
};
use crate::error::AppError;
use crate::state::{AdminLiveEvent, AppState, KickSignal};
use crate::ws::broadcast_user_profile_refresh;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chatoverlay_shared::{
    classify_and_format_message, encode_server_packet, sanitize_message_text, validate_room_id,
    AdminAnnouncementRequest, AdminAnnouncementView, AdminBadgeRequest, AdminBanRequest,
    AdminColorRequest, AdminCreateRobloxAccountRequest, AdminCustomTagsRequest,
    AdminLinkWebAccountProfileRequest, AdminPlayerDiagnosticView,
    AdminReportView, AdminSecurityAlertView, AdminSetHideServerRequest,
    AdminUnlinkWebAccountRequest, AdminUpdateWebAccountRequest, AdminUserDetailView,
    AdminUsersPage, AdminVerifyRequest, AdminWebAccountDetail, AdminWebAccountsPage,
    ChatAnnouncement, ChatMessage, ServerPacket, UpdateManifest, UserSummary,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

fn admin_csp_headers() -> [(&'static str, &'static str); 6] {
    [
        (
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'; object-src 'none'",
        ),
        ("X-Frame-Options", "DENY"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
        ("Strict-Transport-Security", "max-age=31536000"),
    ]
}

pub(super) fn static_asset_with_status(
    status: StatusCode,
    content_type: &'static str,
    body: &'static str,
) -> Response {
    let mut resp = (status, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    for (k, v) in admin_csp_headers() {
        headers.insert(k, HeaderValue::from_static(v));
    }
    resp
}

fn public_html_headers() -> [(&'static str, &'static str); 6] {
    [
        (
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'; object-src 'none'",
        ),
        ("X-Frame-Options", "DENY"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "strict-origin-when-cross-origin"),
        ("Cache-Control", "public, max-age=60, must-revalidate"),
        ("Strict-Transport-Security", "max-age=31536000"),
    ]
}

pub(super) fn public_base_url(state: &AppState) -> &str {
    let base = state.config.public_base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        "https://chatoverlay.online"
    } else {
        base
    }
}

pub(super) fn render_public_html(body: String) -> Response {
    let mut resp = (StatusCode::OK, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    for (k, v) in public_html_headers() {
        headers.insert(k, HeaderValue::from_static(v));
    }
    resp
}

pub(super) fn static_asset(content_type: &'static str, body: &'static str) -> Response {
    static_asset_with_status(StatusCode::OK, content_type, body)
}

fn static_bytes(content_type: &'static str, body: &'static [u8]) -> Response {
    let mut resp = (StatusCode::OK, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=300, must-revalidate"));
    resp
}

fn og_png_bytes(body: &'static [u8]) -> Response {
    let mut resp = (StatusCode::OK, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("image/png"));
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400, must-revalidate"),
    );
    headers.insert("Access-Control-Allow-Origin", HeaderValue::from_static("*"));
    resp
}

pub async fn favicon_ico() -> Response {
    static_bytes("image/x-icon", include_bytes!("../../../assets/logo/app-icon.ico"))
}

pub async fn logo_svg() -> Response {
    static_bytes("image/svg+xml; charset=utf-8", include_bytes!("../../../assets/logo/chatoverlay-app-icon.svg"))
}

pub async fn apple_touch_icon() -> Response {
    static_bytes("image/png", include_bytes!("../../../assets/logo/app-icon-192.png"))
}

pub async fn roblox_rpc_icon() -> Response {
    static_bytes("image/png", include_bytes!("../../../assets/logo/roblox-rpc-512.png"))
}

pub async fn badge_tolyan_png() -> Response {
    static_bytes("image/png", include_bytes!("../../../assets/badges/tolyan.png"))
}

pub async fn og_home_png() -> Response {
    og_png_bytes(include_bytes!("../../../assets/og/og-home.png"))
}

pub async fn og_privacy_png() -> Response {
    og_png_bytes(include_bytes!("../../../assets/og/og-privacy.png"))
}

pub async fn og_sessions_png() -> Response {
    og_png_bytes(include_bytes!("../../../assets/og/og-sessions.png"))
}

pub async fn og_cabinet_png() -> Response {
    og_png_bytes(include_bytes!("../../../assets/og/og-cabinet.png"))
}

pub async fn scene_voxel_svg() -> Response {
    static_bytes("image/svg+xml; charset=utf-8", include_bytes!("../scene-voxel.svg"))
}

pub async fn preview_game_webp() -> Response {
    static_bytes(
        "image/webp",
        include_bytes!("../../../assets/screenshots/preview-game-2k.webp"),
    )
}

pub async fn montserrat_medium_ttf() -> Response {
    static_bytes(
        "font/ttf",
        include_bytes!("../../../client/assets/fonts/Montserrat-Medium.ttf"),
    )
}

pub async fn montserrat_semibold_ttf() -> Response {
    static_bytes(
        "font/ttf",
        include_bytes!("../../../client/assets/fonts/Montserrat-SemiBold.ttf"),
    )
}

pub async fn admin_page() -> Response {
    static_asset("text/html; charset=utf-8", include_str!("../admin_panel.html"))
}

pub async fn admin_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../admin_panel.css"))
}

pub async fn admin_js() -> Response {
    static_asset(
        "application/javascript; charset=utf-8",
        include_str!("../admin_panel.js"),
    )
}

pub async fn report_chat_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../report_chat.css"))
}

pub async fn web_common_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../web_common.css"))
}

pub async fn web_common_js() -> Response {
    static_asset("application/javascript; charset=utf-8", include_str!("../web_common.js"))
}

pub async fn home_page(State(state): State<AppState>) -> Response {
    let html = include_str!("../home.html").replace("{{OG_BASE_URL}}", public_base_url(&state));
    render_public_html(html)
}

pub async fn home_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../home.css"))
}

pub async fn home_js() -> Response {
    static_asset("application/javascript; charset=utf-8", include_str!("../home.js"))
}

pub async fn sessions_page(State(state): State<AppState>) -> Response {
    let html = include_str!("../sessions.html").replace("{{OG_BASE_URL}}", public_base_url(&state));
    render_public_html(html)
}

pub async fn sessions_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../sessions.css"))
}

pub async fn sessions_js() -> Response {
    static_asset(
        "application/javascript; charset=utf-8",
        include_str!("../sessions.js"),
    )
}

pub async fn get_admin_session(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !is_admin_ip_allowed(&headers, Some(peer), &state.config.admin_allowed_ips) {
        return Json(serde_json::json!({ "authenticated": false })).into_response();
    }
    let ip_key = hash_client_ip(&headers, peer, &state.config.ip_hash_salt);
    if state.admin_lockout.is_blocked(&ip_key).await {
        return Json(serde_json::json!({ "authenticated": false })).into_response();
    }
    if let Some(cookie_tok) = extract_cookie(&headers, ADMIN_COOKIE_NAME) {
        if let Some(claims) = verify_admin_session_token(&cookie_tok, &state.config.jwt_secret) {
            let mut resp = Json(serde_json::json!({
                "authenticated": true,
                "csrf_token": claims.csrf,
            }))
            .into_response();
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return resp;
        }
    }
    let mut resp = Json(serde_json::json!({ "authenticated": false })).into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub async fn robots_txt() -> Response {
    let body = "User-agent: *\nAllow: /\nDisallow: /admin\nDisallow: /api/\n";
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

#[derive(Deserialize)]
pub struct AdminSessionRequest {
    pub admin_key: String,
}

pub async fn create_admin_session(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AdminSessionRequest>,
) -> Result<Response, AppError> {
    if !is_admin_ip_allowed(&headers, Some(peer), &state.config.admin_allowed_ips) {
        return Err(AppError::Forbidden("IP not in admin allowlist".to_string()));
    }
    if state.config.admin_api_key.len() < 32 {
        return Err(AppError::Forbidden(
            "ADMIN_API_KEY is not configured".to_string(),
        ));
    }

    let ip_key = hash_client_ip(&headers, peer, &state.config.ip_hash_salt);
    if state.admin_lockout.is_blocked(&ip_key).await {
        return Err(AppError::TooManyRequests(
            "Доступ заблокирован на 1 час".to_string(),
        ));
    }

    if !constant_time_eq(req.admin_key.trim(), &state.config.admin_api_key) {
        state.admin_lockout.block(&ip_key).await;
        tracing::warn!(ip_hash = %ip_key, "Failed admin login attempt; locked for 1 hour");
        return Err(AppError::TooManyRequests(
            "Неверный ключ — IP заблокирован на 1 час".to_string(),
        ));
    }

    let (jwt, csrf) = issue_admin_session_token(&state.config.jwt_secret)?;
    let is_https = peer.ip().is_loopback()
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .map(|p| p.eq_ignore_ascii_case("https"))
            .unwrap_or(false);

    let cookie = if is_https {
        format!(
            "{ADMIN_COOKIE_NAME}={jwt}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=7200"
        )
    } else {
        format!("{ADMIN_COOKIE_NAME}={jwt}; HttpOnly; SameSite=Strict; Path=/; Max-Age=7200")
    };

    let mut resp = Json(serde_json::json!({ "ok": true, "csrf_token": csrf })).into_response();
    resp.headers_mut()
        .insert(SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

pub async fn logout_admin_session(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let is_https = peer.ip().is_loopback()
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .map(|p| p.eq_ignore_ascii_case("https"))
            .unwrap_or(false);
    let cookie = if is_https {
        format!("{ADMIN_COOKIE_NAME}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0")
    } else {
        format!("{ADMIN_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
    };
    let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
    resp.headers_mut()
        .insert(SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    resp
}

pub async fn admin_events_sse(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Response {
    let rx = state.admin_tx.subscribe();
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    if matches!(evt, AdminLiveEvent::RoomTyping { .. }) {
                        continue;
                    }
                    if let Ok(json) = serde_json::to_string(&evt) {
                        return Some((
                            Ok::<Event, Infallible>(Event::default().event("admin_update").data(json)),
                            rx,
                        ));
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    if let Ok(json) = serde_json::to_string(&AdminLiveEvent::RoomsChanged) {
                        return Some((
                            Ok::<Event, Infallible>(Event::default().event("admin_update").data(json)),
                            rx,
                        ));
                    }
                }
                Err(RecvError::Closed) => return None,
            }
        }
    });

    let mut resp = Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)).text("ping"))
        .into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    resp
}

pub async fn get_reports(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<AdminReportView>>, AppError> {
    let reports = list_open_reports(&state.pool).await?;
    Ok(Json(reports))
}

pub async fn get_bans(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<ActiveBanRow>>, AppError> {
    let bans = list_active_bans(&state.pool).await?;
    Ok(Json(bans))
}

#[derive(Deserialize)]
pub struct LookupQuery {
    pub q: Option<String>,
    pub sort: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

pub async fn search_users(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<LookupQuery>,
) -> Result<Json<AdminUsersPage>, AppError> {
    let presence = state.hub.online_presence_full().await;
    let page = list_users_paginated(
        &state.pool,
        query.q.as_deref().unwrap_or(""),
        query.sort.as_deref().unwrap_or("last_seen"),
        query.page.unwrap_or(1),
        query.limit.unwrap_or(100),
        &presence,
    )
    .await?;
    Ok(Json(page))
}

pub async fn verify_user_handler(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<AdminVerifyRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    grant_verification(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
        req.note.as_deref(),
        &admin.username,
    )
    .await?;
    if let Ok(uids) = list_user_ids_for_target(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
    )
    .await
    {
        for uid in uids {
            broadcast_user_profile_refresh(&state, &uid).await;
            state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: Some(uid) });
        }
    } else {
        state.emit_admin_event(AdminLiveEvent::UserChanged {
            user_id: req.user_id.clone(),
        });
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn unverify_user_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<AdminVerifyRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let uids = list_user_ids_for_target(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
    )
    .await
    .unwrap_or_default();
    revoke_verification(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
    )
    .await?;
    for uid in uids {
        broadcast_user_profile_refresh(&state, &uid).await;
        state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: Some(uid) });
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn ban_user(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<AdminBanRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let reason = req.reason.trim();
    if reason.is_empty() || reason.len() > 200 {
        return Err(AppError::BadRequest("Invalid ban reason".to_string()));
    }

    let info = apply_global_ban(
        &state.pool,
        req.target_user_id.as_deref(),
        req.external_user_id.as_deref(),
        req.report_id.as_deref(),
        reason,
        &admin.username,
        req.duration_hours,
        req.ban_ip,
        req.ban_hwid,
        req.ban_external_id,
    )
    .await?;

    if req.delete_messages {
        let mut uids = list_user_ids_for_target(
            &state.pool,
            info.user_id.as_deref().or(req.target_user_id.as_deref()),
            info.external_user_id.as_deref().or(req.external_user_id.as_deref()),
        )
        .await
        .unwrap_or_default();
        if let Some(ref uid) = info.user_id {
            if !uids.iter().any(|x| x == uid) {
                uids.push(uid.clone());
            }
        }
        let ext_opt = info
            .external_user_id
            .clone()
            .or_else(|| req.external_user_id.clone());
        let _ = purge_user_messages_from_db(&state.pool, &uids, ext_opt.as_deref()).await;
        if let Ok(bytes) = encode_server_packet(&ServerPacket::PurgeUserMessages {
            user_ids: uids.clone(),
            external_user_id: ext_opt.clone(),
        }) {
            state
                .hub
                .purge_user_messages(&uids, ext_opt.as_deref(), Arc::new(bytes))
                .await;
        }
    }

    let kicked_uid = info.user_id.clone();
    let _ = state.kick_tx.send(KickSignal {
        user_id: info.user_id,
        external_user_id: info.external_user_id,
        ip_hash: info.ip_hash,
        hwid_hash: info.hwid_hash,
        reason: reason.to_string(),
    });
    state.emit_admin_event(AdminLiveEvent::BansChanged);
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: kicked_uid.or(req.target_user_id),
    });
    if req.report_id.is_some() {
        state.emit_admin_event(AdminLiveEvent::ReportsChanged);
    }

    Ok(Json(serde_json::json!({ "ok": true, "ban_id": info.ban_id })))
}

pub async fn dismiss_report_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(report_id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    dismiss_report(&state.pool, &report_id).await?;
    state.emit_admin_event(AdminLiveEvent::ReportsChanged);
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn revoke_ban_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(ban_id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    revoke_global_ban(&state.pool, &ban_id).await?;
    state.emit_admin_event(AdminLiveEvent::BansChanged);
    state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: None });
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn get_user_detail_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<LookupQuery>,
) -> Result<Json<AdminUserDetailView>, AppError> {
    let q = query.q.as_deref().unwrap_or("").trim();
    let presence = state.hub.online_presence_full().await;
    let detail = fetch_user_detail(&state.pool, &state.config, q, &presence)
        .await?
        .ok_or_else(|| AppError::NotFound("Пользователь не найден".to_string()))?;
    Ok(Json(detail))
}

pub async fn get_diagnostics_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<AdminPlayerDiagnosticView>>, AppError> {
    let rows = list_player_diagnostics(&state.pool, 100).await?;
    Ok(Json(rows))
}

pub async fn grant_badge_handler(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<AdminBadgeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    grant_badge(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
        &req.badge_id,
        req.note.as_deref(),
        &admin.username,
    )
    .await?;
    if let Ok(uids) = list_user_ids_for_target(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
    )
    .await
    {
        for uid in uids {
            broadcast_user_profile_refresh(&state, &uid).await;
            state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: Some(uid) });
        }
    } else {
        state.emit_admin_event(AdminLiveEvent::UserChanged {
            user_id: req.user_id.clone(),
        });
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn revoke_badge_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<AdminBadgeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let uids = list_user_ids_for_target(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
    )
    .await
    .unwrap_or_default();
    revoke_badge(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
        &req.badge_id,
    )
    .await?;
    for uid in uids {
        broadcast_user_profile_refresh(&state, &uid).await;
        state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: Some(uid) });
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn set_user_color_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<AdminColorRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    set_user_role_color(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
        req.color.as_deref(),
    )
    .await?;
    if let Ok(uids) = list_user_ids_for_target(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
    )
    .await
    {
        for uid in uids {
            broadcast_user_profile_refresh(&state, &uid).await;
            state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: Some(uid) });
        }
    } else {
        state.emit_admin_event(AdminLiveEvent::UserChanged {
            user_id: req.user_id.clone(),
        });
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn set_user_tags_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<AdminCustomTagsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    set_user_custom_tags(&state.pool, &req).await?;
    if let Ok(uids) = list_user_ids_for_target(
        &state.pool,
        req.user_id.as_deref(),
        req.external_user_id.as_deref(),
    )
    .await
    {
        for uid in uids {
            broadcast_user_profile_refresh(&state, &uid).await;
            state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: Some(uid) });
        }
    } else {
        state.emit_admin_event(AdminLiveEvent::UserChanged {
            user_id: req.user_id.clone(),
        });
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn get_security_alerts(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<AdminSecurityAlertView>>, AppError> {
    let list = list_open_security_alerts(&state.pool).await?;
    Ok(Json(list))
}

pub async fn get_link_attempts_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<AdminLinkTicketAuditRow>>, AppError> {
    let list = list_recent_link_tickets_for_admin(&state.pool, 100).await?;
    Ok(Json(list))
}

pub async fn approve_alert_handler(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(alert_id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    approve_security_alert(&state.pool, &alert_id, &admin.username).await?;
    state.emit_admin_event(AdminLiveEvent::AlertsChanged);
    state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: None });
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn ignore_alert_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(alert_id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    ignore_security_alert(&state.pool, &alert_id).await?;
    state.emit_admin_event(AdminLiveEvent::AlertsChanged);
    state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: None });
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn block_alert_device_handler(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(alert_id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let info = block_device_from_alert(&state.pool, &alert_id, &admin.username).await?;
    let kicked_uid = info.user_id.clone();
    let _ = state.kick_tx.send(KickSignal {
        user_id: info.user_id,
        external_user_id: info.external_user_id,
        ip_hash: info.ip_hash,
        hwid_hash: info.hwid_hash,
        reason: "Подозрительное устройство заблокировано".to_string(),
    });
    state.emit_admin_event(AdminLiveEvent::AlertsChanged);
    state.emit_admin_event(AdminLiveEvent::BansChanged);
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: kicked_uid,
    });
    Ok(Json(serde_json::json!({ "ok": true, "ban_id": info.ban_id })))
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn avatar_palette_class(seed: &str) -> &'static str {
    const CLASSES: &[&str] = &[
        "av-0", "av-1", "av-2", "av-3", "av-4", "av-5", "av-6", "av-7", "av-8",
    ];
    let sum: usize = seed.bytes().map(|b| b as usize).sum();
    CLASSES[sum % CLASSES.len()]
}

fn author_initials(name: &str) -> String {
    let mut chars = name.trim().chars().filter(|c| !c.is_control());
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b.to_uppercase()),
        (Some(a), None) => a.to_uppercase().to_string(),
        _ => "?".to_string(),
    }
}

pub async fn report_chat_html_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(report_id): Path<String>,
) -> Result<Response, AppError> {
    let transcript = load_report_chat_transcript(&state.pool, &state.config, &report_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Жалоба не найдена".to_string()))?;

    let status_pill = if transcript.status == "open" {
        "<span class=\"tg-pill open\">Открыта • диалог закреплён</span>"
    } else {
        "<span class=\"tg-pill\">Закрыта</span>"
    };

    let target_ext = transcript
        .target_external_user_id
        .as_deref()
        .unwrap_or("—");
    let created_str = chrono::DateTime::from_timestamp_millis(transcript.created_at)
        .map(|dt| dt.format("%d.%m.%Y %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| transcript.created_at.to_string());

    let mut feed_html = String::new();
    let mut last_date = String::new();
    let mut has_reported_anchor = false;

    if transcript.messages.is_empty() {
        feed_html.push_str("<div class=\"tg-empty\">Сохранённых сообщений в этом чате нет.</div>");
    } else {
        for msg in &transcript.messages {
            let (date_str, time_str) = chrono::DateTime::from_timestamp_millis(msg.created_at)
                .map(|dt| {
                    (
                        dt.format("%d.%m.%Y").to_string(),
                        dt.format("%H:%M:%S").to_string(),
                    )
                })
                .unwrap_or_else(|| ("—".to_string(), "—".to_string()));

            if date_str != last_date {
                last_date = date_str.clone();
                feed_html.push_str(&format!(
                    "<div class=\"tg-date-sep\">{}</div>",
                    escape_html(&date_str)
                ));
            }

            let is_reported = !transcript.message_id.is_empty() && msg.id == transcript.message_id;
            let is_target = msg.author.id == transcript.target_user_id;
            let mut row_classes = String::from("tg-row");
            if is_target {
                row_classes.push_str(" target-author");
            }
            if is_reported {
                row_classes.push_str(" reported");
                has_reported_anchor = true;
            }
            let row_id = if is_reported {
                " id=\"reported\""
            } else {
                ""
            };

            let display = msg
                .author
                .custom_nick
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&msg.author.display_name);
            let initials = author_initials(display);
            let avatar_cls = avatar_palette_class(&msg.author.username);

            let mut tags_html = String::new();
            if msg.from_web {
                tags_html.push_str("<span class=\"tg-tag\" title=\"Отправлено с сайта\">🌐 Web</span>");
            }
            if is_reported {
                tags_html.push_str("<span class=\"tg-tag report-flag\">⚠ Жалоба</span>");
            }
            if let Some(ref prefix) = msg.author.custom_prefix {
                tags_html.push_str(&format!(
                    "<span class=\"tg-tag\">{}</span>",
                    escape_html(prefix)
                ));
            } else if let Some(ref badge) = msg.author.active_badge {
                tags_html.push_str(&format!(
                    "<span class=\"tg-tag\">{}</span>",
                    escape_html(badge)
                ));
            }
            if msg.author.verified && !msg.author.hide_verification {
                tags_html.push_str("<span class=\"tg-tag\">✓</span>");
            }
            match msg.kind {
                chatoverlay_shared::MessageKind::RpAction => {
                    tags_html.push_str("<span class=\"tg-tag rp\">RP</span>");
                }
                chatoverlay_shared::MessageKind::Ooc => {
                    tags_html.push_str("<span class=\"tg-tag ooc\">OOC</span>");
                }
                _ => {}
            }

            let ext_id = msg.author.external_user_id.as_deref().unwrap_or("—");

            feed_html.push_str(&format!(
                "<div class=\"{row_classes}\"{row_id}>\
                   <div class=\"tg-avatar {avatar_cls}\">{initials}</div>\
                   <div class=\"tg-bubble\">\
                     <div class=\"tg-author-line\">\
                       <span class=\"tg-author-name\">{display_name}</span>\
                       <span class=\"tg-author-meta\">@{username} • ID {ext_id}</span>\
                       {tags_html}\
                     </div>\
                     <div class=\"tg-text\">{text}</div>\
                     <div class=\"tg-time\">{time_str}</div>\
                   </div>\
                 </div>",
                initials = escape_html(&initials),
                display_name = escape_html(display),
                username = escape_html(&msg.author.username),
                ext_id = escape_html(ext_id),
                text = escape_html(&msg.text),
                time_str = escape_html(&time_str),
            ));
        }
    }

    let jump_btn = if has_reported_anchor {
        "<a class=\"tg-btn primary\" href=\"#reported\">К нарушению</a>"
    } else {
        ""
    };

    let html = format!(
        "<!doctype html>\
<html lang=\"ru\">\
<head>\
  <meta charset=\"utf-8\" />\
  <meta name=\"viewport\" content=\"width=device-width,initial-scale=1,viewport-fit=cover\" />\
  <title>Чат жалобы — ChatOverlay</title>\
  <link rel=\"icon\" href=\"/favicon.ico\" sizes=\"any\" />\
  <link rel=\"stylesheet\" href=\"/admin/report-chat.css\" />\
</head>\
<body>\
  <header class=\"tg-topbar\">\
    <div class=\"tg-topbar-inner\">\
      <div class=\"tg-title\">\
        <img src=\"/logo.svg\" alt=\"ChatOverlay\" />\
        <div>\
          <h1>Архив диалога по жалобе</h1>\
          <div class=\"tg-sub\">Комната: {room_id} • Сообщений: {msg_count}</div>\
        </div>\
      </div>\
      <div class=\"tg-actions\">\
        {status_pill}\
        {jump_btn}\
        <a class=\"tg-btn\" href=\"/admin\">← В админку</a>\
      </div>\
    </div>\
  </header>\
  <section class=\"tg-summary\">\
    <strong>Нарушитель:</strong> {target_username} (Roblox ID: <code>{target_ext}</code>) &nbsp;•&nbsp;\
    <strong>От:</strong> {reporter} &nbsp;•&nbsp;\
    <strong>Причина:</strong> {reason} &nbsp;•&nbsp;\
    <strong>Создана:</strong> {created}\
  </section>\
  <main class=\"tg-feed\">\
    {feed_html}\
  </main>\
</body>\
</html>",
        room_id = escape_html(&transcript.room_id),
        msg_count = transcript.messages.len(),
        target_username = escape_html(&transcript.target_username),
        target_ext = escape_html(target_ext),
        reporter = escape_html(&transcript.reporter_username),
        reason = escape_html(&transcript.reason),
        created = escape_html(&created_str),
    );

    let mut resp = (StatusCode::OK, html).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    for (k, v) in admin_csp_headers() {
        headers.insert(k, HeaderValue::from_static(v));
    }
    Ok(resp)
}

#[derive(Serialize)]
pub struct AdminOverviewResponse {
    pub in_game_online: usize,
    pub total_online: usize,
    pub active_rooms: usize,
    pub latest_release: Option<UpdateManifest>,
    pub github_releases_url: &'static str,
    #[serde(default)]
    pub preview_profiles: Vec<UserSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analytics: Option<AdminYearlyAnalyticsStatus>,
}

pub async fn admin_overview_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<AdminOverviewResponse>, AppError> {
    let (total_online, in_game_online, active_rooms) = state.hub.presence_counts().await;
    let latest_release = state.latest_manifest.read().await.clone();
    let analytics = state.analytics.query_admin_status(&state.pool).await;
    Ok(Json(AdminOverviewResponse {
        in_game_online,
        total_online,
        active_rooms,
        latest_release,
        github_releases_url: "https://github.com/kaip0v/ChatOverlay/releases/latest",
        preview_profiles: Vec::new(),
        analytics: Some(analytics),
    }))
}

#[derive(Serialize)]
pub struct AdminSessionRoomView {
    pub scoped_key: String,
    pub version_tag: String,
    pub room_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_name: Option<String>,
    pub online_count: u32,
    pub members: Vec<UserSummary>,
    pub last_message_at: Option<i64>,
    pub last_preview: Option<String>,
    pub recent_count: usize,
    pub message_count: i64,
    #[serde(default)]
    pub hidden_on_site: bool,
    #[serde(skip_serializing)]
    pub in_game_member_ids: HashSet<String>,
}

#[derive(Serialize)]
pub struct AdminSessionsResponse {
    pub active_rooms: Vec<AdminSessionRoomView>,
    pub recent_rooms: Vec<AdminSessionRoomView>,
    pub web_sender: UserSummary,
}

pub async fn admin_sessions_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<AdminSessionsResponse>, AppError> {
    Ok(Json(build_active_sessions_response(&state).await?))
}

pub(super) async fn build_active_sessions_response(
    state: &AppState,
) -> Result<AdminSessionsResponse, AppError> {
    let snapshots: Vec<_> = state
        .hub
        .list_active_rooms()
        .await
        .into_iter()
        .filter(|s| {
            s.online_count > 0 && !s.room_id.starts_with("dm:") && !s.room_id.starts_with("group:")
        })
        .collect();
    let mut place_ids = Vec::new();
    let mut all_member_ids = Vec::new();
    let mut seen = HashSet::new();
    for s in &snapshots {
        if let Some(pid) = extract_place_id(&s.room_id) {
            place_ids.push(pid.to_string());
        }
        for uid in &s.member_ids {
            if seen.insert(uid.clone()) {
                all_member_ids.push(uid.clone());
            }
        }
    }
    let place_names = state.resolve_place_names(&place_ids).await;
    let member_summaries =
        fetch_public_user_summaries(&state.pool, &state.config, &all_member_ids, None)
            .await
            .unwrap_or_default();
    let member_map: HashMap<String, UserSummary> = member_summaries
        .into_iter()
        .map(|u| (u.id.clone(), u))
        .collect();

    let mut active_rooms = Vec::with_capacity(snapshots.len());
    for s in snapshots {
        let game_name = extract_place_id(&s.room_id).and_then(|pid| place_names.get(pid).cloned());
        let members = s
            .member_ids
            .iter()
            .filter_map(|uid| {
                let mut u = member_map.get(uid).cloned()?;
                u.from_web = s.web_only_member_ids.contains(uid);
                Some(u)
            })
            .collect();
        active_rooms.push(AdminSessionRoomView {
            scoped_key: s.scoped_key,
            version_tag: s.version_tag,
            room_id: s.room_id,
            game_name,
            online_count: s.online_count,
            members,
            last_message_at: s.last_message_at,
            last_preview: s.last_preview,
            recent_count: s.recent_count,
            message_count: s.recent_count as i64,
            hidden_on_site: s.hidden_on_site,
            in_game_member_ids: s.in_game_member_ids,
        });
    }

    let web_sender = fetch_web_admin_sender(&state.pool, &state.config).await?;
    Ok(AdminSessionsResponse {
        active_rooms,
        recent_rooms: Vec::new(),
        web_sender,
    })
}

#[derive(Deserialize)]
pub struct SessionMessagesQuery {
    pub scoped_key: String,
}

#[derive(Serialize)]
pub struct AdminSessionMessagesResponse {
    pub scoped_key: String,
    pub room_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_name: Option<String>,
    pub version_tag: String,
    pub messages: Vec<ChatMessage>,
    pub announcements: Vec<ChatAnnouncement>,
    pub online_members: Vec<UserSummary>,
}

fn extract_place_id(room_id: &str) -> Option<&str> {
    if let Some(rest) = room_id.strip_prefix("inst:") {
        let pid = rest.split(':').next()?;
        if !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit()) {
            return Some(pid);
        }
    } else if let Some(pid) = room_id.strip_prefix("world:") {
        if !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit()) {
            return Some(pid);
        }
    }
    None
}

pub(super) fn parse_scoped_key(scoped_key: &str) -> Result<(String, String), AppError> {
    let trimmed = scoped_key.trim();
    let Some(rest) = trimmed.strip_prefix("ver:") else {
        return Err(AppError::BadRequest("Invalid scoped_key".to_string()));
    };
    let Some((ver, room_id)) = rest.split_once('|') else {
        return Err(AppError::BadRequest("Invalid scoped_key".to_string()));
    };
    if !validate_room_id(room_id) {
        return Err(AppError::BadRequest("Invalid room identifier".to_string()));
    }
    Ok((ver.to_string(), room_id.to_string()))
}

pub async fn admin_session_messages_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<SessionMessagesQuery>,
) -> Result<Json<AdminSessionMessagesResponse>, AppError> {
    Ok(Json(build_session_messages_response(&state, query.scoped_key).await?))
}

pub(super) async fn build_session_messages_response(
    state: &AppState,
    scoped_key: String,
) -> Result<AdminSessionMessagesResponse, AppError> {
    let (version_tag, room_id) = parse_scoped_key(&scoped_key)?;
    let mut messages = if room_id.starts_with("dm:") {
        let mut db_msgs =
            load_recent_room_messages(&state.pool, &state.config, &version_tag, &room_id, 120)
                .await?;
        if let Some(ram_msgs) = state.hub.get_room_recent_messages(&scoped_key).await {
            let mut seen: HashSet<String> = db_msgs.iter().map(|m| m.id.clone()).collect();
            for m in ram_msgs {
                if seen.insert(m.id.clone()) {
                    db_msgs.push(m);
                }
            }
            db_msgs.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        }
        db_msgs
    } else {
        state
            .hub
            .get_room_recent_messages(&scoped_key)
            .await
            .unwrap_or_default()
    };
    let _ = &mut messages;

    let snapshots = state.hub.list_active_rooms().await;
    let room_snap = snapshots.into_iter().find(|s| s.scoped_key == scoped_key);
    let (member_ids, web_only_ids) = room_snap
        .map(|s| (s.member_ids, s.web_only_member_ids))
        .unwrap_or_default();
    let online_members = if member_ids.is_empty() {
        Vec::new()
    } else {
        let mut list = fetch_public_user_summaries(&state.pool, &state.config, &member_ids, None)
            .await
            .unwrap_or_default();
        for m in &mut list {
            m.from_web = web_only_ids.contains(&m.id);
        }
        list
    };
    let game_name = if let Some(pid) = extract_place_id(&room_id) {
        state
            .resolve_place_names(&[pid.to_string()])
            .await
            .remove(pid)
    } else {
        None
    };

    let announcements = if room_id.starts_with("dm:") || room_id.starts_with("group:") {
        Vec::new()
    } else {
        state.get_room_announcements(&scoped_key).await
    };

    Ok(AdminSessionMessagesResponse {
        scoped_key,
        room_id,
        game_name,
        version_tag,
        messages,
        announcements,
        online_members,
    })
}

#[derive(Deserialize)]
pub struct AdminWebSendRequest {
    pub scoped_key: String,
    pub text: String,
}

pub async fn admin_session_send_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<AdminWebSendRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let author = fetch_web_admin_sender(&state.pool, &state.config).await?;
    let chat_msg = dispatch_web_chat_message(&state, &req.scoped_key, &req.text, author).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "message": chat_msg,
    })))
}

pub(super) async fn dispatch_web_chat_message(
    state: &AppState,
    scoped_key: &str,
    raw_text: &str,
    author: UserSummary,
) -> Result<ChatMessage, AppError> {
    let (version_tag, room_id) = parse_scoped_key(scoped_key)?;
    let sanitized = sanitize_message_text(raw_text)
        .ok_or_else(|| AppError::BadRequest("Сообщение не может быть пустым".to_string()))?;
    let (kind, formatted_text) = classify_and_format_message(&sanitized);

    let chat_msg = ChatMessage {
        id: Uuid::new_v4().to_string(),
        room_id: room_id.clone(),
        author: author.clone(),
        text: formatted_text,
        kind,
        created_at: chrono::Utc::now().timestamp_millis(),
        from_web: true,
    };

    if let Ok(encoded) = encode_server_packet(&ServerPacket::MessageCreate {
        message: chat_msg.clone(),
        client_nonce: None,
    }) {
        state
            .hub
            .push_and_broadcast(scoped_key, chat_msg.clone(), Arc::new(encoded))
            .await;
    }

    if let Some(rest) = room_id.strip_prefix("dm:") {
        let mut parts = rest.split(':');
        if let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) {
            for target_uid in [a, b] {
                if target_uid != author.id {
                    if let Ok(dm_pkt) = encode_server_packet(&ServerPacket::DmIncoming {
                        room_id: room_id.clone(),
                        peer: author.clone(),
                        message: chat_msg.clone(),
                    }) {
                        state
                            .hub
                            .notify_user_in_version(target_uid, &version_tag, Arc::new(dm_pkt))
                            .await;
                    }
                }
            }
        }
    }

    state.emit_admin_event(AdminLiveEvent::RoomMessage {
        scoped_key: scoped_key.to_string(),
        message: chat_msg.clone(),
    });
    state.enqueue_message_log(version_tag, chat_msg.clone());
    state
        .maybe_inject_room_announcement(scoped_key, &room_id)
        .await;

    Ok(chat_msg)
}

async fn broadcast_announcement_global(state: &AppState, view: &AdminAnnouncementView) {
    let ann = ChatAnnouncement {
        id: format!("{}:now:{}", view.id, chrono::Utc::now().timestamp_millis()),
        kind: view.kind,
        title: view.title.clone(),
        subtitle: view.subtitle.clone(),
        url: view.url.clone(),
        created_at: chrono::Utc::now().timestamp_millis(),
    };
    if let Ok(encoded) = encode_server_packet(&ServerPacket::ChatAnnouncement {
        room_id: None,
        announcement: ann.clone(),
    }) {
        state.hub.broadcast_to_all_online(Arc::new(encoded)).await;
    }
    state.record_room_announcement(None, ann.clone()).await;
    state.emit_admin_event(AdminLiveEvent::RoomAnnouncement {
        scoped_key: None,
        announcement: ann,
    });
}

pub async fn get_announcements_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<AdminAnnouncementView>>, AppError> {
    let list = list_chat_announcements(&state.pool).await?;
    Ok(Json(list))
}

pub async fn create_announcement_handler(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<AdminAnnouncementRequest>,
) -> Result<Json<AdminAnnouncementView>, AppError> {
    let view = create_chat_announcement(&state.pool, &req, &admin.username).await?;
    state.refresh_announcements_cache().await;
    state.emit_admin_event(AdminLiveEvent::AnnouncementsChanged);
    if req.send_now {
        broadcast_announcement_global(&state, &view).await;
    }
    Ok(Json(view))
}

pub async fn toggle_announcement_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let enabled = toggle_chat_announcement(&state.pool, &id).await?;
    state.refresh_announcements_cache().await;
    state.emit_admin_event(AdminLiveEvent::AnnouncementsChanged);
    Ok(Json(serde_json::json!({ "ok": true, "enabled": enabled })))
}

pub async fn send_announcement_now_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let view = get_chat_announcement_by_id(&state.pool, &id)
        .await?
        .ok_or_else(|| AppError::NotFound("Объявление не найдено".to_string()))?;
    broadcast_announcement_global(&state, &view).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_announcement_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    delete_chat_announcement(&state.pool, &id).await?;
    state.refresh_announcements_cache().await;
    state.remove_announcement_by_id(&id).await;
    if let Ok(encoded) = encode_server_packet(&ServerPacket::RemoveAnnouncement {
        announcement_id: id.clone(),
    }) {
        state.hub.broadcast_to_all_online(Arc::new(encoded)).await;
    }
    state.emit_admin_event(AdminLiveEvent::AnnouncementRemoved { announcement_id: id });
    state.emit_admin_event(AdminLiveEvent::AnnouncementsChanged);
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ApproveManualLinkRequest {
    pub roblox_user_id: String,
    #[serde(default)]
    pub roblox_username: Option<String>,
}

#[derive(Deserialize)]
struct RobloxUserLookup {
    name: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

pub async fn get_manual_links_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<ManualLinkRequestAdminView>>, AppError> {
    let list = list_pending_manual_link_requests(&state.pool).await?;
    Ok(Json(list))
}

pub async fn approve_manual_link_handler(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<String>,
    Json(req): Json<ApproveManualLinkRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let rbx_id = req.roblox_user_id.trim();
    if rbx_id.is_empty()
        || rbx_id.len() > 20
        || !rbx_id.bytes().all(|b| b.is_ascii_digit())
        || rbx_id.parse::<u64>().ok().filter(|n| *n > 0).is_none()
    {
        return Err(AppError::BadRequest(
            "Введите корректный числовой Roblox User ID".to_string(),
        ));
    }

    let mut resolved_username = req
        .roblox_username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut resolved_display: Option<String> = None;

    if let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    {
        let url = format!("https://users.roblox.com/v1/users/{rbx_id}");
        if let Ok(resp) = client.get(&url).send().await {
            if resp.status().is_success() {
                if let Ok(info) = resp.json::<RobloxUserLookup>().await {
                    if let Some(name) = info.name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                        resolved_username = Some(name);
                    }
                    if let Some(disp) = info.display_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                        resolved_display = Some(disp);
                    }
                }
            }
        }
    }

    let (web_id, linked_user_id) = approve_manual_link_request(
        &state.pool,
        &id,
        rbx_id,
        resolved_username.as_deref(),
        resolved_display.as_deref(),
        &admin.username,
    )
    .await?;

    state.emit_admin_event(AdminLiveEvent::ManualLinksChanged);
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(web_id),
    });
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: Some(linked_user_id.clone()),
    });
    broadcast_user_profile_refresh(&state, &linked_user_id).await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "user_id": linked_user_id,
    })))
}

#[derive(Deserialize)]
pub struct RejectManualLinkRequest {
    #[serde(default)]
    pub reason: Option<String>,
}

pub async fn reject_manual_link_handler(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<String>,
    Json(req): Json<RejectManualLinkRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    reject_manual_link_request(&state.pool, &id, req.reason.as_deref(), &admin.username).await?;
    state.emit_admin_event(AdminLiveEvent::ManualLinksChanged);
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged { account_id: None });
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_accounts_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<LookupQuery>,
) -> Result<Json<AdminWebAccountsPage>, AppError> {
    let presence = state.hub.online_presence_full().await;
    let page = list_web_accounts_paginated(
        &state.pool,
        query.q.as_deref().unwrap_or(""),
        query.sort.as_deref().unwrap_or("last_login"),
        query.page.unwrap_or(1),
        query.limit.unwrap_or(50),
        &presence,
    )
    .await?;
    Ok(Json(page))
}

pub async fn get_account_detail_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(account_id): Path<String>,
) -> Result<Json<AdminWebAccountDetail>, AppError> {
    let presence = state.hub.online_presence_full().await;
    let detail = fetch_web_account_detail(&state.pool, &account_id, &presence)
        .await?
        .ok_or_else(|| AppError::NotFound("Аккаунт не найден".to_string()))?;
    Ok(Json(detail))
}

pub async fn update_account_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(account_id): Path<String>,
    Json(req): Json<AdminUpdateWebAccountRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let display_name = update_web_account_display_name(&state.pool, &account_id, &req.display_name).await?;
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(account_id),
    });
    Ok(Json(serde_json::json!({
        "ok": true,
        "display_name": display_name,
    })))
}

pub async fn set_account_hide_server_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(account_id): Path<String>,
    Json(req): Json<AdminSetHideServerRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let linked_uids =
        set_web_account_hide_server(&state.pool, &account_id, req.enabled).await?;
    for uid in linked_uids {
        state.hub.invalidate_cached_user(&uid).await;
        broadcast_user_profile_refresh(&state, &uid).await;
        state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: Some(uid) });
    }
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(account_id),
    });
    Ok(Json(serde_json::json!({
        "ok": true,
        "can_hide_server": req.enabled,
    })))
}

pub async fn unlink_account_profile_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(account_id): Path<String>,
    Json(req): Json<AdminUnlinkWebAccountRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let unlinked_uid =
        unlink_web_account_profile(&state.pool, &account_id, req.roblox_user_id.trim()).await?;
    if let Some(uid) = unlinked_uid {
        broadcast_user_profile_refresh(&state, &uid).await;
    }
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(account_id),
    });
    state.emit_admin_event(AdminLiveEvent::UserChanged { user_id: None });
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RobloxUsernameLookupResp {
    #[serde(default)]
    data: Vec<RobloxUsernameLookupItem>,
}

#[derive(Deserialize)]
struct RobloxUsernameLookupItem {
    id: Option<u64>,
    name: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

async fn resolve_roblox_identity_from_inputs(
    pool: &sqlx::SqlitePool,
    existing_user_id: Option<&str>,
    raw_id: Option<&str>,
    raw_username: Option<&str>,
    raw_display_name: Option<&str>,
) -> Result<(Option<String>, String, String, String), AppError> {
    if let Some((uid, rbx_id, rbx_name, rbx_disp)) =
        find_local_roblox_profile(pool, raw_username, existing_user_id).await?
    {
        return Ok((Some(uid), rbx_id, rbx_name, rbx_disp));
    }

    let mut rbx_id = raw_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref id_str) = rbx_id {
        if id_str.len() > 20
            || !id_str.bytes().all(|b| b.is_ascii_digit())
            || id_str.parse::<u64>().ok().filter(|n| *n > 0).is_none()
        {
            return Err(AppError::BadRequest(
                "Введите корректный числовой Roblox User ID".to_string(),
            ));
        }
    }

    let mut rbx_username = raw_username
        .map(str::trim)
        .map(|s| s.trim_start_matches('@'))
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut rbx_display = raw_display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    {
        if let Some(ref id_str) = rbx_id {
            let url = format!("https://users.roblox.com/v1/users/{id_str}");
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    if let Ok(info) = resp.json::<RobloxUserLookup>().await {
                        if rbx_username.is_none() {
                            rbx_username = info
                                .name
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                        }
                        if rbx_display.is_none() {
                            rbx_display = info
                                .display_name
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                        }
                    }
                }
            }
        } else if let Some(ref uname) = rbx_username {
            let body = serde_json::json!({
                "usernames": [uname],
                "excludeBannedUsers": false
            });
            if let Ok(resp) = client
                .post("https://users.roblox.com/v1/usernames/users")
                .json(&body)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(parsed) = resp.json::<RobloxUsernameLookupResp>().await {
                        if let Some(first) = parsed.data.into_iter().next() {
                            if let Some(num) = first.id.filter(|n| *n > 0) {
                                rbx_id = Some(num.to_string());
                            }
                            if let Some(nm) = first.name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                                rbx_username = Some(nm);
                            }
                            if rbx_display.is_none() {
                                rbx_display = first
                                    .display_name
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty());
                            }
                        }
                    }
                }
            }
        }
    }

    let final_id = rbx_id.ok_or_else(|| {
        AppError::BadRequest(
            "Укажите Roblox ID (или существующий ник, который удаётся найти в Roblox)"
                .to_string(),
        )
    })?;
    let final_username = rbx_username.unwrap_or_else(|| format!("rbx_{final_id}"));
    let final_display = rbx_display.unwrap_or_else(|| final_username.clone());
    Ok((None, final_id, final_username, final_display))
}

pub async fn create_roblox_account_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<AdminCreateRobloxAccountRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (local_uid, rbx_id, rbx_username, rbx_display) = resolve_roblox_identity_from_inputs(
        &state.pool,
        None,
        req.roblox_user_id.as_deref(),
        req.roblox_username.as_deref(),
        req.display_name.as_deref(),
    )
    .await?;

    let (user_id, bound_web_id) = admin_create_or_link_roblox_account(
        &state.pool,
        &rbx_id,
        &rbx_username,
        &rbx_display,
        req.web_account_id.as_deref(),
        local_uid.as_deref(),
        req.custom_prefix.as_deref(),
        req.custom_prefix_color.as_deref(),
        req.custom_nick.as_deref(),
        req.role_color.as_deref(),
    )
    .await?;

    state.hub.invalidate_cached_user(&user_id).await;
    broadcast_user_profile_refresh(&state, &user_id).await;
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: Some(user_id.clone()),
    });
    if let Some(wid) = bound_web_id {
        state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
            account_id: Some(wid),
        });
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "user_id": user_id,
        "roblox_user_id": rbx_id,
        "roblox_username": rbx_username,
        "display_name": rbx_display,
    })))
}

pub async fn link_account_profile_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(account_id): Path<String>,
    Json(req): Json<AdminLinkWebAccountProfileRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (local_uid, rbx_id, rbx_username, rbx_display) = resolve_roblox_identity_from_inputs(
        &state.pool,
        req.existing_user_id.as_deref(),
        req.roblox_user_id.as_deref(),
        req.roblox_username.as_deref(),
        req.display_name.as_deref(),
    )
    .await?;

    let (user_id, _) = admin_create_or_link_roblox_account(
        &state.pool,
        &rbx_id,
        &rbx_username,
        &rbx_display,
        Some(&account_id),
        local_uid.as_deref(),
        None,
        None,
        None,
        None,
    )
    .await?;

    state.hub.invalidate_cached_user(&user_id).await;
    broadcast_user_profile_refresh(&state, &user_id).await;
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(account_id),
    });
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: Some(user_id.clone()),
    });

    Ok(Json(serde_json::json!({
        "ok": true,
        "user_id": user_id,
        "roblox_user_id": rbx_id,
        "roblox_username": rbx_username,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::db::init_pool;
    use tokio::sync::mpsc;

    fn test_config() -> AppConfig {
        AppConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            database_url: "sqlite::memory:".to_string(),
            jwt_secret: "test-jwt-secret-key-at-least-32-bytes!".to_string(),
            ip_hash_salt: "test-salt".to_string(),
            admin_api_key: "admin-key-at-least-32-characters-long!".to_string(),
            admin_allowed_ips: Vec::new(),
            admin_usernames: vec!["kaip0v".to_string()],
            access_token_ttl_secs: 900,
            refresh_token_ttl_days: 30,
            allowed_build_codes: Vec::new(),
            allow_opensource_build: true,
            releases_dir: std::path::PathBuf::from("releases"),
            public_base_url: "https://chatoverlay.online".to_string(),
            google_client_id: None,
            google_client_secret: None,
            discord_app_id: None,
            nick_moderation_api_base: "https://ai.starimg.ru/v1".to_string(),
            nick_moderation_api_key: None,
            nick_moderation_model: "deepseek-chat".to_string(),
        }
    }

    #[test]
    fn parse_scoped_key_validates_format() {
        assert_eq!(
            parse_scoped_key("ver:abc123|inst:100:200").unwrap(),
            ("abc123".to_string(), "inst:100:200".to_string())
        );
        assert!(parse_scoped_key("bad-key").is_err());
        assert!(parse_scoped_key("ver:abc|bad room").is_err());
    }

    #[tokio::test]
    async fn overview_sessions_and_web_send_work_together() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let state = AppState::new(pool.clone(), cfg);

        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "INSERT INTO users (id, username, display_name, password_hash, is_admin, active_badge, created_at) VALUES ('u_kaip', 'kaip0v', 'kaip0v', '!hash', 1, 'tolyan', ?1)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, display_name, password_hash, is_admin, created_at) VALUES ('u_p1', 'player1', 'PlayerOne', '!auto', 0, ?1)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        let (tx, _rx) = mpsc::channel(8);
        state
            .hub
            .register_online_user("u_p1", 1, "ver1".to_string(), tx)
            .await;
        let scoped = crate::state::scoped_room_key("ver1", "inst:555:abc");
        let (mut room_rx, _, _, _, _, _, _, _) = state
            .hub
            .subscribe(&scoped, 1, "u_p1", Vec::new())
            .await;

        let admin = AdminUser {
            username: "admin-web".to_string(),
        };
        let Json(ov) = admin_overview_handler(State(state.clone()), admin.clone())
            .await
            .unwrap();
        assert_eq!(ov.in_game_online, 1);
        assert_eq!(ov.total_online, 1);
        assert_eq!(ov.active_rooms, 1);

        let Json(sess) = admin_sessions_handler(State(state.clone()), admin.clone())
            .await
            .unwrap();
        assert_eq!(sess.active_rooms.len(), 1);
        assert_eq!(sess.active_rooms[0].room_id, "inst:555:abc");
        assert_eq!(sess.web_sender.username, "kaip0v");

        let Json(sent) = admin_session_send_handler(
            State(state.clone()),
            admin.clone(),
            Json(AdminWebSendRequest {
                scoped_key: scoped.clone(),
                text: "Привет из веб-админки!".to_string(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(sent["ok"], true);
        assert_eq!(sent["message"]["from_web"], true);
        assert_eq!(sent["message"]["author"]["username"], "kaip0v");

        // Connected WS subscriber should receive MessageCreate immediately
        let pkt_bytes = room_rx.recv().await.unwrap();
        let pkt = chatoverlay_shared::decode_server_packet(&pkt_bytes).unwrap();
        match pkt {
            ServerPacket::MessageCreate { message, .. } => {
                assert!(message.from_web);
                assert_eq!(message.author.username, "kaip0v");
                assert_eq!(message.text, "Привет из веб-админки!");
            }
            other => panic!("Unexpected packet: {other:?}"),
        }

        let Json(msgs_resp) = admin_session_messages_handler(
            State(state.clone()),
            admin,
            Query(SessionMessagesQuery { scoped_key: scoped }),
        )
        .await
        .unwrap();
        assert_eq!(msgs_resp.messages.len(), 1);
        assert!(msgs_resp.messages[0].from_web);
    }

    #[tokio::test]
    async fn room_and_global_announcements_both_persist_and_delete() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let state = AppState::new(pool.clone(), cfg);
        let scoped = crate::state::scoped_room_key("ver1", "inst:777:xyz");
        let _sub = state
            .hub
            .subscribe(&scoped, 1, "u_ann", Vec::new())
            .await;

        let ad = crate::db::create_chat_announcement(
            &pool,
            &chatoverlay_shared::AdminAnnouncementRequest {
                kind: chatoverlay_shared::AnnouncementKind::Ad,
                title: "Реклама".to_string(),
                subtitle: "Подпись".to_string(),
                url: None,
                every_n_messages: Some(1),
                send_now: false,
            },
            "admin-web",
        )
        .await
        .unwrap();
        let notice = crate::db::create_chat_announcement(
            &pool,
            &chatoverlay_shared::AdminAnnouncementRequest {
                kind: chatoverlay_shared::AnnouncementKind::AdminNotice,
                title: "Важно".to_string(),
                subtitle: String::new(),
                url: None,
                every_n_messages: Some(1),
                send_now: true,
            },
            "admin-web",
        )
        .await
        .unwrap();

        state.refresh_announcements_cache().await;
        broadcast_announcement_global(&state, &notice).await;
        state
            .maybe_inject_room_announcement(&scoped, "inst:777:xyz")
            .await;

        let resp = build_session_messages_response(&state, scoped.clone())
            .await
            .unwrap();
        assert!(resp
            .announcements
            .iter()
            .any(|a| a.kind == chatoverlay_shared::AnnouncementKind::Ad));
        assert!(resp
            .announcements
            .iter()
            .any(|a| a.kind == chatoverlay_shared::AnnouncementKind::AdminNotice));

        state.remove_announcement_by_id(&ad.id).await;
        let resp_after = build_session_messages_response(&state, scoped)
            .await
            .unwrap();
        assert!(!resp_after
            .announcements
            .iter()
            .any(|a| a.kind == chatoverlay_shared::AnnouncementKind::Ad));
        assert!(resp_after
            .announcements
            .iter()
            .any(|a| a.kind == chatoverlay_shared::AnnouncementKind::AdminNotice));
    }

    #[tokio::test]
    async fn manual_zero_cooldown_and_delete_broadcasts_removal() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let state = AppState::new(pool.clone(), cfg);
        let admin = AdminUser {
            username: "admin-web".to_string(),
        };

        let (tx, mut rx) = mpsc::channel(16);
        state
            .hub
            .register_online_user("u_client", 1, "ver1".to_string(), tx)
            .await;
        let scoped = crate::state::scoped_room_key("ver1", "inst:888:abc");
        let _sub = state
            .hub
            .subscribe(&scoped, 1, "u_client", Vec::new())
            .await;
        let mut admin_rx = state.admin_tx.subscribe();

        // Cooldown = 0 with send_now = true: sends immediately once, never auto-injects on messages.
        let Json(created) = create_announcement_handler(
            State(state.clone()),
            admin.clone(),
            Json(chatoverlay_shared::AdminAnnouncementRequest {
                kind: chatoverlay_shared::AnnouncementKind::Ad,
                title: "Тест 0".to_string(),
                subtitle: String::new(),
                url: None,
                every_n_messages: Some(0),
                send_now: true,
            }),
        )
        .await
        .unwrap();
        assert_eq!(created.every_n_messages, 0);

        let pkt_bytes = rx.recv().await.unwrap();
        match chatoverlay_shared::decode_server_packet(&pkt_bytes).unwrap() {
            ServerPacket::ChatAnnouncement { room_id, announcement } => {
                assert!(room_id.is_none());
                assert!(announcement.id.starts_with(&format!("{}:", created.id)));
            }
            other => panic!("unexpected packet: {other:?}"),
        }

        // Sending room messages should NOT auto-inject an every_n_messages=0 announcement.
        state
            .maybe_inject_room_announcement(&scoped, "inst:888:abc")
            .await;
        assert!(rx.try_recv().is_err());

        // Deleting must broadcast RemoveAnnouncement to clients and AnnouncementRemoved to SSE.
        let _ = delete_announcement_handler(
            State(state.clone()),
            admin,
            Path(created.id.clone()),
        )
        .await
        .unwrap();

        let rm_bytes = rx.recv().await.unwrap();
        assert_eq!(
            chatoverlay_shared::decode_server_packet(&rm_bytes).unwrap(),
            ServerPacket::RemoveAnnouncement {
                announcement_id: created.id.clone(),
            }
        );

        let mut saw_removed_evt = false;
        while let Ok(evt) = admin_rx.try_recv() {
            if matches!(
                evt,
                AdminLiveEvent::AnnouncementRemoved { ref announcement_id }
                    if announcement_id == &created.id
            ) {
                saw_removed_evt = true;
            }
        }
        assert!(saw_removed_evt);
    }

    #[tokio::test]
    async fn admin_create_roblox_with_prefix_and_hidden_private_room_toggle() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let state = AppState::new(pool.clone(), cfg);

        let cab = crate::db::create_email_web_account(&pool, "adm-test@example.com", "pw", "AdmCab")
            .await
            .unwrap();

        let (uid1, _) = admin_create_or_link_roblox_account(
            &pool,
            "111222333",
            "FirstRbx",
            "First Display",
            None,
            None,
            Some("[РУГВ]"),
            Some("#39D8B0"),
            None,
            Some("#60A5FA"),
        )
        .await
        .unwrap();

        let (uid2, wid) = admin_create_or_link_roblox_account(
            &pool,
            "111222333",
            "FirstRbx",
            "First Display",
            Some(&cab.id),
            Some(&uid1),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(uid1, uid2);
        assert_eq!(wid.as_deref(), Some(cab.id.as_str()));

        let empty_pres = crate::state::OnlinePresenceSets::default();
        let detail = fetch_web_account_detail(&pool, &cab.id, &empty_pres)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.account.linked_profiles.len(), 1);
        assert_eq!(detail.account.linked_profiles[0].custom_prefix.as_deref(), Some("[РУГВ]"));
        assert!(!detail.account.linked_profiles[0].verified);

        // Web-linked profile shows up in Users immediately with last_seen_at = 0 (sorted last until actual login/web chat)
        let users_before = list_users_paginated(&pool, "", "last_seen", 1, 50, &empty_pres)
            .await
            .unwrap();
        assert_eq!(users_before.total, 1);
        assert_eq!(users_before.items[0].last_seen_at, 0);
        assert!(
            crate::db::get_linked_profile_for_web_send(&pool, &state.config, &cab.id, &uid1)
                .await
                .unwrap()
                .is_some()
        );

        crate::db::record_user_telemetry(&pool, &uid1, Some("ip:test"), Some("hw:test"), Some("111222333"), Some("FirstRbx"))
            .await
            .unwrap();
        let users_after = list_users_paginated(&pool, "", "last_seen", 1, 50, &empty_pres)
            .await
            .unwrap();
        assert_eq!(users_after.total, 1);
        assert!(users_after.items[0].last_seen_at > 0);

        let scoped_priv = crate::state::scoped_room_key("ver1", "inst:891852901:priv-job");
        let (_, _, _, _, _, _, _, visible_initial) = state
            .hub
            .subscribe(&scoped_priv, 77, &uid1, Vec::new())
            .await;
        assert!(visible_initial);
        assert!(!state.hub.is_room_hidden_on_site(&scoped_priv).await);

        let admin = AdminUser {
            username: "admin-web".to_string(),
        };
        let sess_visible = build_active_sessions_response(&state).await.unwrap();
        assert_eq!(sess_visible.active_rooms.len(), 1);
        assert!(!sess_visible.active_rooms[0].hidden_on_site);

        assert!(state.hub.set_room_site_visibility(&scoped_priv, false).await);
        assert!(state.hub.is_room_hidden_on_site(&scoped_priv).await);
        let sess_hidden = build_active_sessions_response(&state).await.unwrap();
        assert!(sess_hidden.active_rooms[0].hidden_on_site);

        // Another client joining later must NOT unhide or reset the hidden state
        let (_, _, _, _, _, _, _, visible_for_joiner) = state
            .hub
            .subscribe(&scoped_priv, 88, "u_other", Vec::new())
            .await;
        assert!(!visible_for_joiner);
        assert!(state.hub.is_room_hidden_on_site(&scoped_priv).await);

        // First client leaving while second remains must keep the room hidden
        assert!(state.hub.unsubscribe(&scoped_priv, 77).await.is_some());
        assert!(state.hub.is_room_hidden_on_site(&scoped_priv).await);

        // Last client leaving evicts the room and resets visibility for future sessions
        assert!(state.hub.unsubscribe(&scoped_priv, 88).await.is_none());
        assert!(!state.hub.is_room_hidden_on_site(&scoped_priv).await);
        let (_, _, _, _, _, _, _, visible_after_reset) = state
            .hub
            .subscribe(&scoped_priv, 99, &uid1, Vec::new())
            .await;
        assert!(visible_after_reset);

        // Cabinet hide-server permission toggle
        let linked = set_web_account_hide_server(&pool, &cab.id, true)
            .await
            .unwrap();
        assert_eq!(linked, vec![uid1.clone()]);
        let (summary_granted, _) =
            crate::db::fetch_user_summary_with_admin(&pool, &state.config, &uid1, None)
                .await
                .unwrap()
                .unwrap();
        assert!(summary_granted.can_hide_server);
        set_web_account_hide_server(&pool, &cab.id, false)
            .await
            .unwrap();
        let (summary_revoked, _) =
            crate::db::fetch_user_summary_with_admin(&pool, &state.config, &uid1, None)
                .await
                .unwrap()
                .unwrap();
        assert!(!summary_revoked.can_hide_server);
        let _ = admin;
    }

    #[tokio::test]
    async fn public_pages_render_open_graph_splashes_and_assets_and_robots_allows_og() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let state = AppState::new(pool, test_config());

        let home_resp = home_page(State(state.clone())).await;
        let home_html = String::from_utf8(
            axum::body::to_bytes(home_resp.into_body(), 1024 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(home_html.contains("https://chatoverlay.online/og/home.png?v=0.1.17"));
        assert!(!home_html.contains("{{OG_BASE_URL}}"));

        let sessions_resp = sessions_page(State(state.clone())).await;
        let sessions_html = String::from_utf8(
            axum::body::to_bytes(sessions_resp.into_body(), 1024 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(sessions_html.contains("https://chatoverlay.online/og/sessions.png?v=0.1.17"));
        assert!(sessions_html.contains("id=\"authConsentCheck\""));

        let cab_resp = crate::routes::web_routes::cabinet_page(State(state.clone())).await;
        let cab_html = String::from_utf8(
            axum::body::to_bytes(cab_resp.into_body(), 1024 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(cab_html.contains("https://chatoverlay.online/og/cabinet.png?v=0.1.17"));
        assert!(cab_html.contains("id=\"authConsentCheck\""));

        let priv_resp = crate::routes::web_routes::legal_page(
            State(state.clone()),
            "/privacy".parse::<axum::http::Uri>().unwrap(),
        )
        .await;
        let priv_html = String::from_utf8(
            axum::body::to_bytes(priv_resp.into_body(), 1024 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(priv_html.contains("https://chatoverlay.online/og/privacy.png?v=0.1.17"));
        assert!(priv_html.contains("https://chatoverlay.online/privacy"));
        assert!(!priv_html.contains("{{LEGAL_OG_TITLE}}"));

        let rules_resp = crate::routes::web_routes::legal_page(
            State(state.clone()),
            "/rules".parse::<axum::http::Uri>().unwrap(),
        )
        .await;
        let rules_html = String::from_utf8(
            axum::body::to_bytes(rules_resp.into_body(), 1024 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(rules_html.contains("https://chatoverlay.online/rules"));
        assert!(rules_html.contains("Правила сервиса"));

        let admin_resp = admin_page().await;
        let admin_html = String::from_utf8(
            axum::body::to_bytes(admin_resp.into_body(), 1024 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(!admin_html.contains("alertCount"));
        assert!(!admin_html.contains("modalAlertsList"));
        assert!(admin_html.contains("recapCombinedUsersVal"));

        for resp in [
            og_home_png().await,
            og_privacy_png().await,
            og_sessions_png().await,
            og_cabinet_png().await,
        ] {
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
                .await
                .unwrap();
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }

        let robots = String::from_utf8(
            axum::body::to_bytes(robots_txt().await.into_body(), 4096)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(robots.contains("Allow: /"));
        assert!(robots.contains("Disallow: /admin"));
        assert_eq!(
            home_page(State(state.clone()))
                .await
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("public, max-age=60, must-revalidate")
        );
    }
}
