use crate::auth::{
    constant_time_eq, hash_client_ip, is_admin_ip_allowed, issue_admin_session_token, AdminUser,
    ADMIN_COOKIE_NAME,
};
use crate::db::{
    apply_global_ban, approve_security_alert, block_device_from_alert, dismiss_report,
    fetch_user_detail, grant_badge, grant_verification, ignore_security_alert, list_active_bans,
    list_open_reports, list_open_security_alerts, list_player_diagnostics,
    list_user_ids_for_target, list_users_paginated, revoke_badge, revoke_global_ban,
    revoke_verification, set_user_custom_tags, set_user_role_color, ActiveBanRow,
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
    encode_server_packet, AdminBadgeRequest, AdminBanRequest, AdminColorRequest,
    AdminCustomTagsRequest, AdminPlayerDiagnosticView, AdminReportView, AdminSecurityAlertView,
    AdminUserDetailView, AdminUsersPage, AdminVerifyRequest, ServerPacket,
};
use serde::Deserialize;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

fn admin_csp_headers() -> [(&'static str, &'static str); 6] {
    [
        (
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'; object-src 'none'",
        ),
        ("X-Frame-Options", "DENY"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
        ("Strict-Transport-Security", "max-age=31536000"),
    ]
}

fn static_asset(content_type: &'static str, body: &'static str) -> Response {
    let mut resp = (StatusCode::OK, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    for (k, v) in admin_csp_headers() {
        headers.insert(k, HeaderValue::from_static(v));
    }
    resp
}

fn static_bytes(content_type: &'static str, body: &'static [u8]) -> Response {
    let mut resp = (StatusCode::OK, body).into_response();
    let headers = resp.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("public, max-age=86400"));
    resp
}

pub async fn favicon_ico() -> Response {
    static_bytes("image/x-icon", include_bytes!("../../../assets/logo/favicon.ico"))
}

pub async fn logo_svg() -> Response {
    static_bytes("image/svg+xml; charset=utf-8", include_bytes!("../../../assets/logo/chatoverlay.svg"))
}

pub async fn apple_touch_icon() -> Response {
    static_bytes("image/png", include_bytes!("../../../assets/logo/apple-touch-icon.png"))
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

pub async fn robots_txt() -> Response {
    let mut resp = (StatusCode::OK, "User-agent: *\nDisallow: /\n").into_response();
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

pub async fn logout_admin_session() -> Response {
    let cookie = format!("{ADMIN_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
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
                    if let Ok(json) = serde_json::to_string(&evt) {
                        return Some((
                            Ok::<Event, Infallible>(Event::default().event("admin_update").data(json)),
                            rx,
                        ));
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    if let Ok(json) =
                        serde_json::to_string(&AdminLiveEvent::UserChanged { user_id: None })
                    {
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
    let (online_ids, in_game_ids) = state.hub.online_presence().await;
    let page = list_users_paginated(
        &state.pool,
        query.q.as_deref().unwrap_or(""),
        query.sort.as_deref().unwrap_or("last_seen"),
        query.page.unwrap_or(1),
        query.limit.unwrap_or(100),
        &online_ids,
        &in_game_ids,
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
    let (online_ids, in_game_ids) = state.hub.online_presence().await;
    let detail = fetch_user_detail(&state.pool, &state.config, q, &online_ids, &in_game_ids)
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
