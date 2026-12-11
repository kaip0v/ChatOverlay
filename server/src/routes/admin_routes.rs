use crate::auth::{
    constant_time_eq, hash_client_ip, is_admin_ip_allowed, issue_admin_session_token, AdminUser,
    ADMIN_COOKIE_NAME,
};
use crate::db::{
    apply_global_ban, approve_security_alert, block_device_from_alert, dismiss_report,
    fetch_user_detail, grant_badge, grant_verification, ignore_security_alert, list_active_bans,
    list_open_reports, list_open_security_alerts, list_player_diagnostics,
    list_user_ids_for_target, list_users_paginated, load_report_chat_transcript,
    purge_user_messages_from_db, revoke_badge, revoke_global_ban, revoke_verification,
    set_user_custom_tags, set_user_role_color, ActiveBanRow,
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

pub async fn report_chat_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../report_chat.css"))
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
  <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\" />\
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
