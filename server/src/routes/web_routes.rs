use super::admin_routes::{
    build_active_sessions_response, build_session_messages_response, dispatch_web_chat_message,
    parse_scoped_key, static_asset, static_asset_with_status, SessionMessagesQuery,
};
use crate::auth::{
    constant_time_eq, extract_cookie, extract_ip_prefix, extract_raw_client_ip, hash_ip_str,
    issue_manual_phrase_token, issue_oauth_state_token, issue_web_session_token,
    verify_admin_session_token, verify_manual_phrase_token, verify_oauth_state_token,
    verify_web_session_token, AuthUser, ADMIN_COOKIE_NAME, OAUTH_STATE_COOKIE_NAME,
    WEB_COOKIE_NAME, WebUser,
};
use crate::db::{
    apply_cabinet_custom_nick, cancel_user_manual_link_request, check_global_ban,
    consume_overlay_to_web_ticket, create_manual_link_request, create_overlay_to_web_ticket,
    fetch_public_user_summaries, get_linked_profile_for_web_send, get_web_account_by_id,
    list_user_ids_for_web_account, list_user_manual_link_requests, list_web_account_profiles,
    peek_overlay_to_web_ticket, record_link_attempt_and_check_alerts, reset_cabinet_custom_nick,
    touch_user_last_seen, unlink_web_account_profile, upsert_google_web_account,
    validate_custom_nick_change_preconditions,
};
use crate::error::AppError;
use crate::state::{AdminLiveEvent, AppState};
use crate::ws::{apply_web_room_deltas, broadcast_user_profile_refresh};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chatoverlay_shared::{
    encode_server_packet, sanitize_display_name, validate_cabinet_custom_nick, ServerPacket,
};
use std::sync::Arc;
use rand::rngs::OsRng;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

fn base64url_nopad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4 + 2) / 3);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = *chunk.get(1).unwrap_or(&0) as usize;
        let b2 = *chunk.get(2).unwrap_or(&0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[b2 & 0x3f] as char);
        }
    }
    out
}

fn generate_confirm_code() -> String {
    let mut rng = OsRng;
    let a: u16 = rng.gen_range(100..1000);
    let b: u16 = rng.gen_range(100..1000);
    format!("{a:03}-{b:03}")
}

fn is_https_request(peer: SocketAddr, headers: &HeaderMap) -> bool {
    peer.ip().is_loopback()
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .map(|p| p.eq_ignore_ascii_case("https"))
            .unwrap_or(false)
}

fn build_web_session_cookie(jwt: &str, https: bool) -> String {
    if https {
        format!("{WEB_COOKIE_NAME}={jwt}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=604800")
    } else {
        format!("{WEB_COOKIE_NAME}={jwt}; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800")
    }
}

fn sanitize_next_path(raw: Option<&str>) -> String {
    let s = raw.unwrap_or("/cabinet").trim();
    if s.contains('\\') || s.chars().any(|c| c.is_control()) {
        return "/cabinet".to_string();
    }
    if matches!(s, "/" | "/cabinet" | "/sessions" | "/privacy" | "/rules") {
        return s.to_string();
    }
    if let Some(ticket) = s.strip_prefix("/cabinet?ticket=") {
        if !ticket.is_empty()
            && ticket.len() <= 128
            && ticket
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return format!("/cabinet?ticket={ticket}");
        }
    }
    "/cabinet".to_string()
}

fn append_auth_error(next: &str, code: &str) -> String {
    if next.contains('?') {
        format!("{next}&auth_error={code}")
    } else {
        format!("{next}?auth_error={code}")
    }
}

pub async fn cabinet_page(State(state): State<AppState>) -> Response {
    let html = include_str!("../profile.html")
        .replace("{{OG_BASE_URL}}", super::admin_routes::public_base_url(&state));
    super::admin_routes::render_public_html(html)
}

pub async fn cabinet_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../profile.css"))
}

pub async fn cabinet_js() -> Response {
    static_asset(
        "application/javascript; charset=utf-8",
        include_str!("../profile.js"),
    )
}

pub async fn legal_page(State(state): State<AppState>, uri: axum::http::Uri) -> Response {
    let is_rules = uri.path() == "/rules";
    let (title, desc, path) = if is_rules {
        (
            "Правила сервиса — ChatOverlay",
            "Правила общения в ChatOverlay, порядок разбора жалоб и защита от спама, доксинга и обхода блокировок.",
            "/rules",
        )
    } else {
        (
            "Приватность и политика данных — ChatOverlay",
            "Никаких паролей и чтения памяти Roblox: какие данные обрабатывает ChatOverlay, сроки хранения и ваши права.",
            "/privacy",
        )
    };
    let html = include_str!("../legal.html")
        .replace("{{OG_BASE_URL}}", super::admin_routes::public_base_url(&state))
        .replace("{{LEGAL_OG_TITLE}}", title)
        .replace("{{LEGAL_OG_DESC}}", desc)
        .replace("{{LEGAL_OG_PATH}}", path);
    super::admin_routes::render_public_html(html)
}

pub async fn legal_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../legal.css"))
}

pub async fn legal_js() -> Response {
    static_asset(
        "application/javascript; charset=utf-8",
        include_str!("../legal.js"),
    )
}

pub async fn error_css() -> Response {
    static_asset("text/css; charset=utf-8", include_str!("../error.css"))
}

pub async fn error_js() -> Response {
    static_asset(
        "application/javascript; charset=utf-8",
        include_str!("../error.js"),
    )
}

pub async fn not_found_fallback(uri: axum::http::Uri) -> Response {
    let path = uri.path();
    if path.starts_with("/api/") || path == "/ws" {
        return AppError::NotFound("Endpoint not found".to_string()).into_response();
    }
    static_asset_with_status(
        StatusCode::NOT_FOUND,
        "text/html; charset=utf-8",
        include_str!("../error.html"),
    )
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RpcConfigResponse {
    pub discord_app_id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RpcPlaceResponse {
    pub discord_app_id: Option<String>,
    pub place_id: String,
    pub game_name: Option<String>,
    pub icon_url: Option<String>,
}

pub async fn rpc_config_handler(State(state): State<AppState>) -> Json<RpcConfigResponse> {
    Json(RpcConfigResponse {
        discord_app_id: state.config.discord_app_id.clone(),
    })
}

pub async fn rpc_place_info_handler(
    State(state): State<AppState>,
    Path(place_id): Path<String>,
) -> Result<Json<RpcPlaceResponse>, AppError> {
    let pid = place_id.trim().to_string();
    if pid.is_empty() || pid.len() > 24 || !pid.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::BadRequest("Invalid place_id".to_string()));
    }
    let info = state.resolve_place_rpc_info(&pid).await;
    let base = state.config.public_base_url.trim().trim_end_matches('/');
    let fallback_icon = if base.starts_with("https://") {
        format!("{base}/roblox-icon.png")
    } else {
        "https://chatoverlay.online/roblox-icon.png".to_string()
    };
    Ok(Json(RpcPlaceResponse {
        discord_app_id: state.config.discord_app_id.clone(),
        place_id: pid,
        game_name: info.game_name,
        icon_url: Some(info.icon_url.unwrap_or(fallback_icon)),
    }))
}

pub async fn web_me_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let google_enabled =
        state.config.google_client_id.is_some() && state.config.google_client_secret.is_some();

    let mut admin_preview = false;
    let mut admin_csrf_token = None;
    if let Some(admin_tok) = extract_cookie(&headers, ADMIN_COOKIE_NAME) {
        if let Some(claims) = verify_admin_session_token(&admin_tok, &state.config.jwt_secret) {
            admin_preview = true;
            admin_csrf_token = Some(claims.csrf);
        }
    }

    if let Some(web_tok) = extract_cookie(&headers, WEB_COOKIE_NAME) {
        if let Some(claims) = verify_web_session_token(&web_tok, &state.config.jwt_secret) {
            if let Ok(Some(account)) = get_web_account_by_id(&state.pool, &claims.sub).await {
                let profiles = list_web_account_profiles(&state.pool, &state.config, &account.id)
                    .await
                    .unwrap_or_default();
                let mut resp = Json(serde_json::json!({
                    "authenticated": true,
                    "google_enabled": google_enabled,
                    "csrf_token": claims.csrf,
                    "account": account,
                    "profiles": profiles,
                    "admin_preview": admin_preview,
                    "admin_csrf_token": admin_csrf_token,
                }))
                .into_response();
                resp.headers_mut()
                    .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
                return resp;
            }
        }
    }

    let mut resp = Json(serde_json::json!({
        "authenticated": false,
        "google_enabled": google_enabled,
        "admin_preview": admin_preview,
        "admin_csrf_token": admin_csrf_token,
    }))
    .into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub async fn web_register_handler() -> Result<Response, AppError> {
    Err(AppError::Forbidden(
        "Регистрация по почте отключена — используйте «Войти через Google»".to_string(),
    ))
}

pub async fn web_login_handler() -> Result<Response, AppError> {
    Err(AppError::Forbidden(
        "Вход по почте и паролю отключён — используйте «Войти через Google»".to_string(),
    ))
}

pub async fn web_logout_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let https = is_https_request(peer, &headers);
    let cookie = if https {
        format!("{WEB_COOKIE_NAME}=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0")
    } else {
        format!("{WEB_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
    };
    let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
    resp.headers_mut()
        .insert(SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    resp
}

#[derive(Deserialize)]
pub struct GoogleStartQuery {
    pub next: Option<String>,
}

pub async fn google_oauth_start(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<GoogleStartQuery>,
) -> Response {
    let next = sanitize_next_path(query.next.as_deref());
    let ip_key = hash_ip_str(&extract_raw_client_ip(&headers, peer), &state.config.ip_hash_salt);
    if state.auth_limiter.check(&format!("oauth_start:{ip_key}")).await.is_err() {
        let dest = append_auth_error(&next, "rate_limited");
        return (StatusCode::FOUND, [(LOCATION, dest)]).into_response();
    }
    let Some(ref client_id) = state.config.google_client_id else {
        let dest = append_auth_error(&next, "google_not_configured");
        return (StatusCode::FOUND, [(LOCATION, dest)]).into_response();
    };
    if state.config.google_client_secret.is_none() {
        let dest = append_auth_error(&next, "google_not_configured");
        return (StatusCode::FOUND, [(LOCATION, dest)]).into_response();
    }

    let nonce = crate::auth::generate_refresh_token();
    let code_verifier = crate::auth::generate_refresh_token();
    let code_challenge = base64url_nopad(&Sha256::digest(code_verifier.as_bytes()));
    let Ok(state_jwt) = issue_oauth_state_token(&nonce, &next, &state.config.jwt_secret) else {
        return (StatusCode::FOUND, [(LOCATION, "/cabinet?auth_error=oauth_state")]).into_response();
    };
    let redirect_uri = format!("{}/api/web/auth/google/callback", state.config.public_base_url);
    let auth_url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=openid%20email%20profile&state={}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        url_encode(client_id),
        url_encode(&redirect_uri),
        url_encode(&state_jwt),
        url_encode(&code_challenge)
    );

    let https = is_https_request(peer, &headers);
    let state_cookie_val = format!("{nonce}.{code_verifier}");
    let state_cookie = if https {
        format!("{OAUTH_STATE_COOKIE_NAME}={state_cookie_val}; HttpOnly; Secure; SameSite=Lax; Path=/api/web/auth/google; Max-Age=600")
    } else {
        format!("{OAUTH_STATE_COOKIE_NAME}={state_cookie_val}; HttpOnly; SameSite=Lax; Path=/api/web/auth/google; Max-Age=600")
    };

    let mut resp = (StatusCode::FOUND, [(LOCATION, auth_url)]).into_response();
    resp.headers_mut()
        .insert(SET_COOKIE, HeaderValue::from_str(&state_cookie).unwrap());
    resp
}

#[derive(Deserialize)]
pub struct GoogleCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

#[derive(Deserialize)]
struct GoogleTokenResponse {
    access_token: String,
}

#[derive(Deserialize)]
struct GoogleUserInfo {
    sub: String,
    email: Option<String>,
    email_verified: Option<bool>,
    name: Option<String>,
}

pub async fn google_oauth_callback(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<GoogleCallbackQuery>,
) -> Response {
    let https = is_https_request(peer, &headers);
    let clear_oauth_cookie = if https {
        format!("{OAUTH_STATE_COOKIE_NAME}=; HttpOnly; Secure; SameSite=Lax; Path=/api/web/auth/google; Max-Age=0")
    } else {
        format!("{OAUTH_STATE_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/api/web/auth/google; Max-Age=0")
    };
    let redirect_err = |next: &str, code: &str, clr: &str| -> Response {
        let mut resp = (StatusCode::FOUND, [(LOCATION, append_auth_error(next, code))]).into_response();
        resp.headers_mut()
            .insert(SET_COOKIE, HeaderValue::from_str(clr).unwrap());
        resp
    };

    let ip_key = hash_ip_str(&extract_raw_client_ip(&headers, peer), &state.config.ip_hash_salt);
    if state.auth_limiter.check(&format!("oauth_cb:{ip_key}")).await.is_err() {
        return redirect_err("/cabinet", "rate_limited", &clear_oauth_cookie);
    }

    if query.error.is_some() {
        return redirect_err("/cabinet", "google_denied", &clear_oauth_cookie);
    }
    let Some(raw_state) = query.state.as_deref() else {
        return redirect_err("/cabinet", "missing_state", &clear_oauth_cookie);
    };
    let Some(claims) = verify_oauth_state_token(raw_state, &state.config.jwt_secret) else {
        return redirect_err("/cabinet", "invalid_state", &clear_oauth_cookie);
    };
    let next = sanitize_next_path(Some(&claims.next));
    let Some(cookie_state) = extract_cookie(&headers, OAUTH_STATE_COOKIE_NAME) else {
        return redirect_err(&next, "missing_nonce", &clear_oauth_cookie);
    };
    let Some((cookie_nonce, code_verifier)) = cookie_state.split_once('.') else {
        return redirect_err(&next, "nonce_mismatch", &clear_oauth_cookie);
    };
    if code_verifier.len() < 43 || !constant_time_eq(cookie_nonce, &claims.nonce) {
        return redirect_err(&next, "nonce_mismatch", &clear_oauth_cookie);
    }
    let Some(code) = query.code.as_deref() else {
        return redirect_err(&next, "missing_code", &clear_oauth_cookie);
    };
    let (Some(client_id), Some(client_secret)) = (
        state.config.google_client_id.as_deref(),
        state.config.google_client_secret.as_deref(),
    ) else {
        return redirect_err(&next, "google_not_configured", &clear_oauth_cookie);
    };

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(_) => return redirect_err(&next, "http_client", &clear_oauth_cookie),
    };
    let redirect_uri = format!("{}/api/web/auth/google/callback", state.config.public_base_url);
    let token_res = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", code),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("redirect_uri", redirect_uri.as_str()),
            ("code_verifier", code_verifier),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await;

    let Ok(tok_resp) = token_res else {
        return redirect_err(&next, "token_exchange", &clear_oauth_cookie);
    };
    if !tok_resp.status().is_success() {
        return redirect_err(&next, "token_rejected", &clear_oauth_cookie);
    }
    let Ok(tok_json) = tok_resp.json::<GoogleTokenResponse>().await else {
        return redirect_err(&next, "token_parse", &clear_oauth_cookie);
    };

    let info_res = client
        .get("https://openidconnect.googleapis.com/v1/userinfo")
        .bearer_auth(&tok_json.access_token)
        .send()
        .await;
    let Ok(info_resp) = info_res else {
        return redirect_err(&next, "userinfo_fetch", &clear_oauth_cookie);
    };
    if !info_resp.status().is_success() {
        return redirect_err(&next, "userinfo_rejected", &clear_oauth_cookie);
    }
    let Ok(info) = info_resp.json::<GoogleUserInfo>().await else {
        return redirect_err(&next, "userinfo_parse", &clear_oauth_cookie);
    };

    if info.sub.trim().is_empty() || info.email_verified != Some(true) {
        return redirect_err(&next, "email_unverified", &clear_oauth_cookie);
    }

    let clean_email = info.email.as_deref().map(|s| s.trim().to_ascii_lowercase());
    let fallback_name = clean_email
        .as_deref()
        .and_then(|e| e.split('@').next())
        .unwrap_or("Player");
    let display_name = info
        .name
        .as_deref()
        .and_then(sanitize_display_name)
        .unwrap_or_else(|| {
            sanitize_display_name(fallback_name).unwrap_or_else(|| "Player".to_string())
        });

    let Ok(account) = upsert_google_web_account(
        &state.pool,
        info.sub.trim(),
        clean_email.as_deref(),
        &display_name,
    )
    .await
    else {
        return redirect_err(&next, "db_error", &clear_oauth_cookie);
    };

    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(account.id.clone()),
    });

    let Ok((jwt, _)) = issue_web_session_token(&account.id, &state.config.jwt_secret) else {
        return redirect_err(&next, "jwt_error", &clear_oauth_cookie);
    };
    let session_cookie = build_web_session_cookie(&jwt, is_https_request(peer, &headers));

    let mut resp = (StatusCode::FOUND, [(LOCATION, next)]).into_response();
    resp.headers_mut()
        .append(SET_COOKIE, HeaderValue::from_str(&clear_oauth_cookie).unwrap());
    resp.headers_mut()
        .append(SET_COOKIE, HeaderValue::from_str(&session_cookie).unwrap());
    resp
}

fn url_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub async fn bio_link_start_handler() -> Result<Json<serde_json::Value>, AppError> {
    Err(AppError::BadRequest(
        "Привязка без запуска оверлея временно отключена: используйте кнопку или код в настройках ChatOverlay".to_string(),
    ))
}

pub async fn bio_link_verify_handler() -> Result<Json<serde_json::Value>, AppError> {
    Err(AppError::BadRequest(
        "Привязка без запуска оверлея временно отключена: используйте кнопку или код в настройках ChatOverlay".to_string(),
    ))
}

pub async fn client_create_link_ticket_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    auth: AuthUser,
) -> Result<Json<serde_json::Value>, AppError> {
    if state
        .auth_limiter
        .check(&format!("link_ticket:{}", auth.user_id))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много запросов привязки. Подождите немного.".to_string(),
        ));
    }

    let Some(room_id) = state.hub.active_game_room_for_user(&auth.user_id).await else {
        return Err(AppError::BadRequest(
            "Привязать профиль можно только находясь на игровом сервере Roblox (зайдите в любой плейс, не в лобби)".to_string(),
        ));
    };

    let row = sqlx::query(
        r#"
        SELECT
            u.username,
            u.display_name,
            u.last_hwid_hash,
            COALESCE(el.external_user_id, u.log_external_user_id) AS ext_id,
            COALESCE(el.external_username, u.log_external_username) AS ext_name
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id = ?1
        LIMIT 1
        "#,
    )
    .bind(&auth.user_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::Unauthorized("Профиль клиента не найден".to_string()))?;

    let ext_id: Option<String> = row.try_get("ext_id")?;
    let rbx_id = ext_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::BadRequest(
                "Сначала зайдите в Roblox, чтобы оверлей определил ваш профиль".to_string(),
            )
        })?
        .to_string();

    let hwid_hash: Option<String> = row.try_get("last_hwid_hash")?;
    let clean_hwid = hwid_hash
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::BadRequest(
                "Не удалось определить HWID устройства — перезапустите клиент и попробуйте снова".to_string(),
            )
        })?
        .to_string();
    let raw_ip = extract_raw_client_ip(&headers, peer);
    let ip_hash = hash_ip_str(&raw_ip, &state.config.ip_hash_salt);
    let ip_prefix = extract_ip_prefix(&raw_ip);

    let ext_name: Option<String> = row.try_get("ext_name")?;
    let username: String = row.try_get("username")?;
    let display_name: String = row.try_get("display_name")?;
    let mut rbx_name = ext_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(username);
    let mut rbx_dn = display_name;

    match state.resolve_roblox_user_identity(&rbx_id).await? {
        Some((auth_name, auth_dn)) => {
            rbx_name = auth_name;
            rbx_dn = auth_dn;
        }
        None => {
            #[cfg(not(test))]
            return Err(AppError::BadRequest(
                "Серверы Roblox временно не ответили — повторите попытку через пару секунд".to_string(),
            ));
        }
    }

    let (block_err, alerts_changed) = record_link_attempt_and_check_alerts(
        &state.pool,
        &auth.user_id,
        &rbx_id,
        &rbx_name,
        &rbx_dn,
        Some(&clean_hwid),
        Some(&ip_hash),
        Some(&ip_prefix),
        Some(&room_id),
    )
    .await?;
    if alerts_changed {
        state.emit_admin_event(AdminLiveEvent::AlertsChanged);
    }

    if let Some(reason) = check_global_ban(
        &state.pool,
        Some(&auth.user_id),
        Some(&rbx_id),
        Some(&ip_hash),
        Some(&clean_hwid),
    )
    .await?
    {
        return Err(AppError::Forbidden(format!(
            "Этот профиль заблокирован: {reason}"
        )));
    }

    if let Some(msg) = block_err {
        return Err(AppError::BadRequest(msg));
    }

    let ticket = crate::auth::generate_refresh_token();
    let confirm_code = generate_confirm_code();
    let secret_hash = sha256_hex(&ticket);
    let expires_at = create_overlay_to_web_ticket(
        &state.pool,
        &auth.user_id,
        &rbx_id,
        &rbx_name,
        &rbx_dn,
        &secret_hash,
        &confirm_code,
        5 * 60 * 1000,
        Some(&ip_hash),
        Some(&ip_prefix),
        Some(&clean_hwid),
        Some(&room_id),
    )
    .await?;

    let open_url = format!("{}/cabinet#ticket={ticket}", state.config.public_base_url);
    Ok(Json(serde_json::json!({
        "ticket": ticket,
        "confirm_code": confirm_code,
        "open_url": open_url,
        "expires_at": expires_at,
    })))
}

#[derive(Deserialize)]
pub struct TicketQuery {
    pub ticket: String,
}

pub async fn web_peek_ticket_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    _web: WebUser,
    Query(query): Query<TicketQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let ip_key = hash_ip_str(&extract_raw_client_ip(&headers, peer), &state.config.ip_hash_salt);
    if state.auth_limiter.check(&format!("peek_ticket:{ip_key}")).await.is_err() {
        return Err(AppError::TooManyRequests("Слишком много запросов".to_string()));
    }
    let hash = sha256_hex(query.ticket.trim());
    let info = peek_overlay_to_web_ticket(&state.pool, &hash)
        .await?
        .ok_or_else(|| {
            AppError::NotFound("Ссылка привязки недействительна или уже истекла".to_string())
        })?;
    Ok(Json(serde_json::json!({ "ticket": info })))
}

#[derive(Deserialize)]
pub struct ConfirmTicketRequest {
    pub ticket: String,
    #[serde(default)]
    pub confirm_code: String,
}

pub async fn web_confirm_ticket_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    web: WebUser,
    Json(req): Json<ConfirmTicketRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let raw_ip = extract_raw_client_ip(&headers, peer);
    let ip_hash = hash_ip_str(&raw_ip, &state.config.ip_hash_salt);
    let ip_prefix = extract_ip_prefix(&raw_ip);
    if state
        .auth_limiter
        .check(&format!("confirm_ticket:{}:{}", web.account_id, ip_hash))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много попыток подтверждения. Подождите немного.".to_string(),
        ));
    }
    let hash = sha256_hex(req.ticket.trim());
    let (bound_uid, alerts_changed) = consume_overlay_to_web_ticket(
        &state.pool,
        &hash,
        &req.confirm_code,
        &web.account_id,
        Some(&ip_hash),
        Some(&ip_prefix),
    )
    .await?;
    if alerts_changed {
        state.emit_admin_event(AdminLiveEvent::AlertsChanged);
    }
    broadcast_user_profile_refresh(&state, &bound_uid).await;
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(web.account_id.clone()),
    });
    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "profiles": profiles,
    })))
}

pub async fn web_generate_link_code_handler() -> Result<Json<serde_json::Value>, AppError> {
    Err(AppError::BadRequest(
        "Привязка по коду отключена. Откройте настройки оверлея на игровом сервере Roblox и нажмите «Привязать через браузер».".to_string(),
    ))
}

pub async fn client_redeem_link_code_handler() -> Result<Json<serde_json::Value>, AppError> {
    Err(AppError::BadRequest(
        "Привязка по коду отключена. Находясь на игровом сервере Roblox, нажмите «Привязать через браузер» в настройках оверлея.".to_string(),
    ))
}

#[derive(Deserialize)]
pub struct UnlinkProfileRequest {
    pub roblox_user_id: String,
}

#[derive(Deserialize)]
pub struct SetCustomNickRequest {
    pub roblox_user_id: String,
    pub custom_nick: String,
}

#[derive(Deserialize)]
struct AiModerationDecision {
    approved: bool,
    #[serde(default)]
    reason: Option<String>,
}

fn strip_json_fences(raw: &str) -> &str {
    let s = raw.trim();
    let s = s.strip_prefix("```json").or_else(|| s.strip_prefix("```")).unwrap_or(s);
    s.strip_suffix("```").unwrap_or(s).trim()
}

fn normalize_nick_for_filter(raw: &str, map_eight_to_b: bool, map_one_to_l: bool) -> (Vec<String>, String) {
    let mut words = Vec::new();
    let mut cur = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            let low = ch.to_ascii_lowercase();
            let mapped = match low {
                '0' => 'o',
                '1' => if map_one_to_l { 'l' } else { 'i' },
                '3' => 'e',
                '4' => 'a',
                '5' => 's',
                '7' => 't',
                '6' if map_eight_to_b => 'b',
                '8' if map_eight_to_b => 'b',
                '9' => 'g',
                other => other,
            };
            cur.push(mapped);
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let compact = words.concat();
    (words, compact)
}

fn check_custom_nick_blocklist(nick: &str) -> Result<(), AppError> {
    const EXACT_WORDS: &[&str] = &[
        "pisun", "pisyun", "pisyn", "pipiska", "pipka", "chlen", "hui", "xui", "huy", "xuy",
        "xyu", "blya", "blyat", "blyad", "suka", "syka", "pizda", "pizdec", "ebal", "ebat",
        "eban", "eblan", "ueban", "pidor", "pidar", "pidr", "gandon", "gondon", "mudak",
        "mudila", "shlyuha", "shluha", "droch", "zalupa", "zhopa", "jopa", "siski", "titki",
        "minet", "porno", "porn", "penis", "vagina", "dick", "cock", "pussy", "cunt", "whore",
        "slut", "bitch", "fuck", "shit", "asshole", "nigger", "nigga", "faggot", "fag", "kys",
        "nazi", "hitler", "gitler", "aue", "1488", "8814",
    ];
    const SUBSTR_ROOTS: &[&str] = &[
        "pisun", "pisyun", "pisyn", "pipisk", "pizd", "blyat", "blyad", "eblan", "ueban",
        "pidor", "pidar", "gandon", "gondon", "zalup", "shlyuh", "shluh", "nigger", "nigga",
        "faggot", "penis", "vagina", "pussy", "hitler", "gitler", "1488",
    ];

    let raw_low = nick.to_ascii_lowercase();
    if raw_low.contains("1488") || raw_low.contains("8814") {
        return Err(AppError::BadRequest(
            "Никнейм отклонён: запрещённая символика".to_string(),
        ));
    }

    for (map_b, map_l) in [(false, false), (true, false), (false, true), (true, true)] {
        let (words, compact) = normalize_nick_for_filter(nick, map_b, map_l);
        if words.iter().any(|w| EXACT_WORDS.contains(&w.as_str()))
            || SUBSTR_ROOTS.iter().any(|r| compact.contains(r))
        {
            return Err(AppError::BadRequest(
                "Никнейм отклонён: недопустимая лексика".to_string(),
            ));
        }
    }
    Ok(())
}

async fn moderate_custom_nick_with_ai(
    config: &crate::config::AppConfig,
    nick: &str,
) -> Result<(), AppError> {
    check_custom_nick_blocklist(nick)?;

    let Some(ref api_key) = config.nick_moderation_api_key else {
        return Err(AppError::ServiceUnavailable(
            "Сервис проверки никнеймов не настроен на сервере".to_string(),
        ));
    };

    let endpoint = format!("{}/chat/completions", config.nick_moderation_api_base);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|_| {
            AppError::ServiceUnavailable(
                "Сервис проверки никнеймов временно недоступен".to_string(),
            )
        })?;

    let system_prompt = concat!(
        "You are a strict nickname moderator for an in-game Roblox chat overlay. ",
        "Evaluate the proposed English nickname (3-20 chars). ",
        "ALLOW normal gaming/RP nicknames AND harmless random letter/number combinations ",
        "(e.g. 'xkcdzzq', 'qwerty123', 'asdfgh') as long as they are NOT an offensive, vulgar, or banned abbreviation/translit. ",
        "REJECT if the nickname contains or clearly encodes: ",
        "1) insults, profanity, slurs, harassment, hate speech, sexual/NSFW content, anatomical/genital/toilet vulgarity, extremism, drug or self-harm references ",
        "(including leetspeak, disguised spelling, or Russian/English vulgarity or genital slang written in Latin translit like 'pisun', 'pisyun', 'pipiska', 'chlen', 'zalupa', 'zhopa', 'siski', 'penis', 'vagina', 'cock', 'dick', 'pussy', 'blyat', 'suka', 'pizdec', 'nahuy', 'eban', 'pidor', 'xui'); ",
        "2) offensive, NSFW, extremist, or harmful abbreviations/codes ",
        "(e.g. 'KYS', 'NGR', 'FGT', 'CP', 'SS', '1488', 'XXX', 'AUE', 'NSFW', or Russian translit obscene abbreviations like 'PZD', 'EBL', 'XUI'); ",
        "3) impersonation of administration/brands ('Admin', 'Moderator', 'Support', 'Roblox', 'Discord', 'ChatOverlay'); ",
        "4) URLs, links, ads, or promo codes. ",
        "Reply ONLY with raw JSON: {\"approved\":true,\"reason\":\"ok\"} or {\"approved\":false,\"reason\":\"краткая причина по-русски\"}."
    );

    let body = serde_json::json!({
        "model": config.nick_moderation_model,
        "temperature": 0,
        "max_tokens": 120,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": format!("Proposed nickname: {nick}") }
        ]
    });

    let resp = client
        .post(&endpoint)
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .map_err(|err| {
            tracing::warn!(error = %err, "AI nickname moderation request failed");
            AppError::ServiceUnavailable(
                "Сервис проверки никнеймов временно недоступен, попробуйте позже".to_string(),
            )
        })?;

    if !resp.status().is_success() {
        tracing::warn!(status = %resp.status(), "AI nickname moderation returned non-2xx");
        return Err(AppError::ServiceUnavailable(
            "Сервис проверки никнеймов временно недоступен, попробуйте позже".to_string(),
        ));
    }

    let payload: serde_json::Value = resp.json().await.map_err(|err| {
        tracing::warn!(error = %err, "AI nickname moderation JSON parse error");
        AppError::ServiceUnavailable(
            "Сервис проверки никнеймов временно недоступен, попробуйте позже".to_string(),
        )
    })?;

    let content = payload["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("");
    let cleaned = strip_json_fences(content);
    let decision: AiModerationDecision = serde_json::from_str(cleaned).map_err(|err| {
        tracing::warn!(error = %err, raw = %content, "AI nickname moderation unexpected format");
        AppError::ServiceUnavailable(
            "Сервис проверки никнеймов временно недоступен, попробуйте позже".to_string(),
        )
    })?;

    if !decision.approved {
        let reason = decision
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("никнейм не прошёл проверку правил");
        return Err(AppError::BadRequest(format!(
            "Никнейм отклонён: {reason}"
        )));
    }
    Ok(())
}

pub async fn web_set_custom_nick_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<SetCustomNickRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    if state
        .auth_limiter
        .check(&format!("custom_nick:{}", web.account_id))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много попыток смены никнейма. Подождите минуту.".to_string(),
        ));
    }
    let clean_nick = validate_cabinet_custom_nick(&req.custom_nick)
        .map_err(|msg| AppError::BadRequest(msg.to_string()))?;

    let uid = validate_custom_nick_change_preconditions(
        &state.pool,
        &web.account_id,
        req.roblox_user_id.trim(),
        &clean_nick,
    )
    .await?;

    moderate_custom_nick_with_ai(&state.config, &clean_nick).await?;

    let now_ms = chrono::Utc::now().timestamp_millis();
    apply_cabinet_custom_nick(&state.pool, &uid, &clean_nick, now_ms).await?;

    state.hub.invalidate_cached_user(&uid).await;
    broadcast_user_profile_refresh(&state, &uid).await;
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: Some(uid),
    });
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(web.account_id.clone()),
    });

    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "profiles": profiles,
    })))
}

pub async fn web_reset_custom_nick_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<UnlinkProfileRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let uid = reset_cabinet_custom_nick(&state.pool, &web.account_id, req.roblox_user_id.trim()).await?;
    state.hub.invalidate_cached_user(&uid).await;
    broadcast_user_profile_refresh(&state, &uid).await;
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: Some(uid),
    });
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(web.account_id.clone()),
    });
    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "profiles": profiles,
    })))
}

pub async fn web_unlink_profile_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<UnlinkProfileRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let unlinked_uid =
        unlink_web_account_profile(&state.pool, &web.account_id, req.roblox_user_id.trim()).await?;
    if let Some(uid) = unlinked_uid {
        broadcast_user_profile_refresh(&state, &uid).await;
    }
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(web.account_id.clone()),
    });
    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "profiles": profiles,
    })))
}

pub async fn web_overview_handler(
    State(state): State<AppState>,
) -> Result<Json<super::admin_routes::AdminOverviewResponse>, AppError> {
    let (total_online, in_game_online, active_rooms) = state.hub.presence_counts().await;
    let mut latest_release = state.latest_manifest.read().await.clone();
    if let Some(ref mut rel) = latest_release {
        if rel.size_bytes.is_none() {
            let exe_path = state.config.releases_dir.join("ChatOverlay.exe");
            if let Ok(meta) = tokio::fs::metadata(&exe_path).await {
                rel.size_bytes = Some(meta.len());
            }
        }
        let platforms = rel.platforms.get_or_insert_with(Default::default);
        let ver = rel.version.trim().trim_start_matches('v').to_string();
        if !platforms.contains_key("windows-x64") {
            platforms.insert(
                "windows-x64".to_string(),
                chatoverlay_shared::PlatformReleaseAsset {
                    download_url: "/releases/ChatOverlay.exe".to_string(),
                    mirror_url: rel.mirror_url.clone().or_else(|| {
                        Some(format!(
                            "https://github.com/kaip0v/ChatOverlay/releases/download/v{ver}/ChatOverlay.exe"
                        ))
                    }),
                    sha256: rel.sha256.clone(),
                    signature: rel.signature.clone(),
                    size_bytes: rel.size_bytes,
                },
            );
        }
        if !platforms.contains_key("macos-universal") {
            let stable_dmg = state.config.releases_dir.join("ChatOverlay-macos-universal.dmg");
            let beta_dmg = state.config.releases_dir.join("ChatOverlay-macos-universal-beta.dmg");
            let (dmg_name, dmg_size) = if let Ok(meta) = tokio::fs::metadata(&stable_dmg).await {
                ("ChatOverlay-macos-universal.dmg", Some(meta.len()))
            } else if let Ok(meta) = tokio::fs::metadata(&beta_dmg).await {
                ("ChatOverlay-macos-universal-beta.dmg", Some(meta.len()))
            } else {
                ("ChatOverlay-macos-universal.dmg", None)
            };
            platforms.insert(
                "macos-universal".to_string(),
                chatoverlay_shared::PlatformReleaseAsset {
                    download_url: format!("/releases/{dmg_name}"),
                    mirror_url: Some(format!(
                        "https://github.com/kaip0v/ChatOverlay/releases/download/v{ver}/{dmg_name}"
                    )),
                    sha256: String::new(),
                    signature: String::new(),
                    size_bytes: dmg_size,
                },
            );
        }
        if !platforms.contains_key("macos-universal-targz") {
            let stable_tgz = state
                .config
                .releases_dir
                .join("ChatOverlay-macos-universal.app.tar.gz");
            let beta_tgz = state
                .config
                .releases_dir
                .join("ChatOverlay-macos-universal-beta.app.tar.gz");
            let (tgz_name, tgz_size) = if let Ok(meta) = tokio::fs::metadata(&stable_tgz).await {
                ("ChatOverlay-macos-universal.app.tar.gz", Some(meta.len()))
            } else if let Ok(meta) = tokio::fs::metadata(&beta_tgz).await {
                ("ChatOverlay-macos-universal-beta.app.tar.gz", Some(meta.len()))
            } else {
                ("ChatOverlay-macos-universal.app.tar.gz", None)
            };
            platforms.insert(
                "macos-universal-targz".to_string(),
                chatoverlay_shared::PlatformReleaseAsset {
                    download_url: format!("/releases/{tgz_name}"),
                    mirror_url: Some(format!(
                        "https://github.com/kaip0v/ChatOverlay/releases/download/v{ver}/{tgz_name}"
                    )),
                    sha256: String::new(),
                    signature: String::new(),
                    size_bytes: tgz_size,
                },
            );
        }
    }

    let mut candidate_ids: Vec<String> = state.hub.online_user_ids().await.into_iter().collect();
    candidate_ids.shuffle(&mut OsRng);

    if candidate_ids.len() < 5 {
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Ok(mut db_ids) = sqlx::query_scalar::<_, String>(
            r#"
            SELECT u.id
            FROM users u
            WHERE (u.last_seen_at IS NOT NULL OR EXISTS (SELECT 1 FROM web_account_links wal WHERE wal.user_id = u.id))
              AND (u.log_external_user_id IS NOT NULL OR EXISTS (SELECT 1 FROM external_links el WHERE el.user_id = u.id))
              AND NOT EXISTS (
                  SELECT 1 FROM bans b
                  WHERE b.revoked_at IS NULL
                    AND (b.expires_at IS NULL OR b.expires_at > ?1)
                    AND b.user_id = u.id
              )
            ORDER BY COALESCE(u.last_seen_at, u.created_at) DESC
            LIMIT 20
            "#,
        )
        .bind(now_ms)
        .fetch_all(&state.pool)
        .await
        {
            db_ids.shuffle(&mut OsRng);
            for uid in db_ids {
                if !candidate_ids.contains(&uid) {
                    candidate_ids.push(uid);
                }
                if candidate_ids.len() >= 8 {
                    break;
                }
            }
        }
    }

    candidate_ids.truncate(5);
    let preview_profiles = if candidate_ids.is_empty() {
        Vec::new()
    } else {
        fetch_public_user_summaries(&state.pool, &state.config, &candidate_ids, None)
            .await
            .unwrap_or_default()
    };

    Ok(Json(super::admin_routes::AdminOverviewResponse {
        in_game_online,
        total_online,
        active_rooms,
        latest_release,
        github_releases_url: "https://github.com/kaip0v/ChatOverlay/releases/latest",
        preview_profiles,
        analytics: None,
    }))
}

async fn can_web_account_access_room(
    state: &AppState,
    account_id: &str,
    scoped_key: &str,
) -> Result<bool, AppError> {
    if !state.hub.is_room_hidden_on_site(scoped_key).await {
        return Ok(true);
    }
    let uids = list_user_ids_for_web_account(&state.pool, account_id).await?;
    Ok(state.hub.is_any_user_in_game_room(scoped_key, &uids).await)
}

pub async fn web_sessions_handler(
    State(state): State<AppState>,
    web: WebUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let base = build_active_sessions_response(&state).await?;
    let my_user_ids = list_user_ids_for_web_account(&state.pool, &web.account_id).await?;
    let mut hidden_servers_count: u64 = 0;
    let mut hidden_in_game_count: u64 = 0;
    let mut visible_rooms = Vec::new();
    for r in base.active_rooms {
        if !(r.room_id.starts_with("inst:") || r.room_id.starts_with("world:")) {
            continue;
        }
        if r.hidden_on_site {
            let own_in_game = my_user_ids
                .iter()
                .any(|uid| r.in_game_member_ids.contains(uid));
            if own_in_game {
                visible_rooms.push(r);
            } else if r.online_count > 0 {
                hidden_servers_count += 1;
                hidden_in_game_count += u64::from(r.online_count);
            }
        } else {
            visible_rooms.push(r);
        }
    }
    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "active_rooms": visible_rooms,
        "recent_rooms": [],
        "profiles": profiles,
        "hidden_servers_count": hidden_servers_count,
        "hidden_in_game_count": hidden_in_game_count,
    })))
}

pub async fn web_session_messages_handler(
    State(state): State<AppState>,
    web: WebUser,
    Query(query): Query<SessionMessagesQuery>,
) -> Result<Json<super::admin_routes::AdminSessionMessagesResponse>, AppError> {
    let (_, room_id) = parse_scoped_key(&query.scoped_key)?;
    if !(room_id.starts_with("inst:") || room_id.starts_with("world:")) {
        return Err(AppError::Forbidden(
            "Личные переписки и закрытые каналы недоступны через общий список комнат".to_string(),
        ));
    }
    if !state.hub.has_room(&query.scoped_key).await {
        return Err(AppError::NotFound(
            "Сервер уже закрыт или неактивен".to_string(),
        ));
    }
    if !can_web_account_access_room(&state, &web.account_id, &query.scoped_key).await? {
        return Err(AppError::Forbidden(
            "Этот сервер скрыт из списка сессий".to_string(),
        ));
    }
    Ok(Json(
        build_session_messages_response(&state, query.scoped_key).await?,
    ))
}

#[derive(Deserialize)]
pub struct WebChatSendRequest {
    pub scoped_key: String,
    pub text: String,
    pub profile_user_id: Option<String>,
}

pub async fn web_session_send_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<WebChatSendRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (_, room_id) = parse_scoped_key(&req.scoped_key)?;
    if !(room_id.starts_with("inst:") || room_id.starts_with("world:")) {
        return Err(AppError::Forbidden(
            "Отправка в чужие личные сообщения и закрытые каналы запрещена".to_string(),
        ));
    }
    if !state.hub.has_room(&req.scoped_key).await {
        return Err(AppError::NotFound(
            "Сервер уже закрыт или неактивен".to_string(),
        ));
    }
    if !can_web_account_access_room(&state, &web.account_id, &req.scoped_key).await? {
        return Err(AppError::Forbidden(
            "Этот сервер скрыт из списка сессий".to_string(),
        ));
    }

    let pid = req
        .profile_user_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::BadRequest(
                "Выберите привязанный Roblox-профиль (или привяжите его в личном кабинете)"
                    .to_string(),
            )
        })?;
    let mut author = get_linked_profile_for_web_send(&state.pool, &state.config, &web.account_id, pid)
        .await?
        .ok_or_else(|| {
            AppError::Forbidden("Выбранный профиль не привязан к вашему кабинету".to_string())
        })?;
    if let Some(reason) = check_global_ban(
        &state.pool,
        Some(&summary_id(&author)),
        author.external_user_id.as_deref(),
        None,
        None,
    )
    .await?
    {
        return Err(AppError::Forbidden(format!(
            "Выбранный профиль заблокирован: {reason}"
        )));
    }
    if state.msg_limiter.check(&author.id).await.is_err() {
        return Err(AppError::TooManyRequests(
            "Вы отправляете сообщения слишком быстро".to_string(),
        ));
    }
    let sender_uid = author.id.clone();
    author.badges.clear();
    author.can_hide_server = false;

    let chat_msg = dispatch_web_chat_message(&state, &req.scoped_key, &req.text, author).await?;
    touch_user_last_seen(&state.pool, &sender_uid).await;
    state
        .hub
        .mark_web_chat_active(&sender_uid, Some(&web.account_id), 180_000)
        .await;
    state.emit_admin_event(AdminLiveEvent::PresenceChanged {
        user_id: sender_uid.clone(),
        is_online: true,
    });
    let exp_state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(181)).await;
        if exp_state.hub.prune_expired_web_chat().await {
            exp_state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                user_id: sender_uid,
                is_online: false,
            });
        }
    });
    Ok(Json(serde_json::json!({
        "ok": true,
        "message": chat_msg,
    })))
}

#[derive(Deserialize)]
pub struct WebSessionPresenceRequest {
    pub scoped_key: String,
    #[serde(default)]
    pub profile_user_id: Option<String>,
    pub active: bool,
}

pub async fn web_session_presence_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<WebSessionPresenceRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (_, room_id) = parse_scoped_key(&req.scoped_key)?;
    if !(room_id.starts_with("inst:") || room_id.starts_with("world:")) {
        return Err(AppError::Forbidden(
            "Просмотр приватных комнат недоступен через веб-сессии".to_string(),
        ));
    }

    if !req.active {
        let deltas = state
            .hub
            .set_web_room_presence(&req.scoped_key, &web.account_id, None, false, false, 0)
            .await;
        apply_web_room_deltas(&state, deltas).await;
        return Ok(Json(serde_json::json!({ "ok": true })));
    }

    if state
        .msg_limiter
        .check(&format!("web_pres:{}", web.account_id))
        .await
        .is_err()
    {
        return Ok(Json(serde_json::json!({ "ok": true })));
    }

    if !state.hub.has_room(&req.scoped_key).await {
        return Err(AppError::NotFound(
            "Сервер уже закрыт или неактивен".to_string(),
        ));
    }
    if !can_web_account_access_room(&state, &web.account_id, &req.scoped_key).await? {
        return Err(AppError::Forbidden(
            "Этот сервер скрыт из списка сессий".to_string(),
        ));
    }

    let Some(pid) = req
        .profile_user_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        let deltas = state
            .hub
            .clear_web_room_presence_for_account(&web.account_id)
            .await;
        apply_web_room_deltas(&state, deltas).await;
        return Ok(Json(serde_json::json!({ "ok": true })));
    };

    let author = get_linked_profile_for_web_send(&state.pool, &state.config, &web.account_id, pid)
        .await?
        .ok_or_else(|| {
            AppError::Forbidden("Выбранный профиль не привязан к вашему кабинету".to_string())
        })?;
    if check_global_ban(
        &state.pool,
        Some(&author.id),
        author.external_user_id.as_deref(),
        None,
        None,
    )
    .await?
    .is_some()
    {
        return Err(AppError::Forbidden("Выбранный профиль заблокирован".to_string()));
    }

    let deltas = state
        .hub
        .set_web_room_presence(
            &req.scoped_key,
            &web.account_id,
            Some(&author.id),
            true,
            true,
            35_000,
        )
        .await;
    apply_web_room_deltas(&state, deltas).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct WebSessionTypingRequest {
    pub scoped_key: String,
    pub profile_user_id: String,
    pub is_typing: bool,
}

pub async fn web_session_typing_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<WebSessionTypingRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (_, room_id) = parse_scoped_key(&req.scoped_key)?;
    if !(room_id.starts_with("inst:") || room_id.starts_with("world:")) {
        return Err(AppError::Forbidden(
            "Комната недоступна через веб-чат".to_string(),
        ));
    }
    if !state.hub.has_room(&req.scoped_key).await
        || !can_web_account_access_room(&state, &web.account_id, &req.scoped_key).await?
    {
        return Ok(Json(serde_json::json!({ "ok": false })));
    }
    let pid = req.profile_user_id.trim();
    if pid.is_empty() {
        return Ok(Json(serde_json::json!({ "ok": false })));
    }
    let rl_key = if req.is_typing {
        format!("web_typ_acc:{}", web.account_id)
    } else {
        format!("web_typ_stop:{}", web.account_id)
    };
    if state.typing_limiter.check(&rl_key).await.is_err() {
        return Ok(Json(serde_json::json!({ "ok": true })));
    }

    let author = get_linked_profile_for_web_send(&state.pool, &state.config, &web.account_id, pid)
        .await?
        .ok_or_else(|| {
            AppError::Forbidden("Выбранный профиль не привязан к вашему кабинету".to_string())
        })?;
    if check_global_ban(
        &state.pool,
        Some(&author.id),
        author.external_user_id.as_deref(),
        None,
        None,
    )
    .await?
    .is_some()
    {
        return Err(AppError::Forbidden("Выбранный профиль заблокирован".to_string()));
    }

    if req.is_typing {
        let deltas = state
            .hub
            .set_web_room_presence(
                &req.scoped_key,
                &web.account_id,
                Some(&author.id),
                true,
                true,
                35_000,
            )
            .await;
        apply_web_room_deltas(&state, deltas).await;
    }

    if let Ok(bytes) = encode_server_packet(&ServerPacket::TypingState {
        room_id,
        user_id: author.id.clone(),
        username: author.username.clone(),
        display_name: author.display_name.clone(),
        custom_nick: author.custom_nick.clone(),
        external_username: author.external_username.clone(),
        is_typing: req.is_typing,
        from_web: true,
    }) {
        state
            .hub
            .broadcast_bytes(&req.scoped_key, Arc::new(bytes))
            .await;
    }
    state.emit_admin_event(AdminLiveEvent::RoomTyping {
        scoped_key: req.scoped_key,
        user_id: author.id,
        username: author.username,
        display_name: author.display_name,
        custom_nick: author.custom_nick,
        external_username: author.external_username,
        from_web: true,
        is_typing: req.is_typing,
    });
    Ok(Json(serde_json::json!({ "ok": true })))
}

const MANUAL_PHRASE_WORDS: &[&str] = &[
    "apple", "basket", "beach", "bench", "berry", "bird", "boat", "bread", "brick", "bridge",
    "brook", "cabin", "candle", "cedar", "chair", "chalk", "cloud", "clover", "comet", "coral",
    "creek", "crown", "dawn", "door", "feather", "field", "flame", "flute", "forest", "frost",
    "garden", "gate", "glass", "grass", "harbor", "hill", "honey", "island", "jade", "kettle",
    "lake", "lamp", "lantern", "leaf", "lemon", "maple", "meadow", "melon",
];

fn generate_manual_phrase() -> String {
    let mut words: Vec<&str> = MANUAL_PHRASE_WORDS.to_vec();
    words.shuffle(&mut OsRng);
    words.into_iter().take(6).collect::<Vec<_>>().join(" ")
}

fn validate_manual_roblox_username(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim().trim_start_matches('@');
    if !(3..=20).contains(&trimmed.len()) {
        return Err(AppError::BadRequest(
            "Никнейм Roblox должен содержать от 3 до 20 символов".to_string(),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AppError::BadRequest(
            "Никнейм Roblox может содержать только латинские буквы, цифры и _".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub async fn web_manual_link_status_handler(
    State(state): State<AppState>,
    web: WebUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let phrase = generate_manual_phrase();
    let phrase_token =
        issue_manual_phrase_token(&web.account_id, &phrase, &state.config.jwt_secret)?;
    let requests = list_user_manual_link_requests(&state.pool, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "phrase": phrase,
        "phrase_token": phrase_token,
        "requests": requests,
    })))
}

#[derive(Deserialize)]
pub struct ManualLinkSubmitRequest {
    pub roblox_username: String,
    pub phrase_token: String,
    #[serde(default)]
    pub contact: Option<String>,
}

pub async fn web_manual_link_submit_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<ManualLinkSubmitRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    if state
        .auth_limiter
        .check(&format!("manual_link:{}", web.account_id))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много заявок за короткое время. Подождите немного.".to_string(),
        ));
    }

    let username = validate_manual_roblox_username(&req.roblox_username)?;
    let phrase = verify_manual_phrase_token(
        req.phrase_token.trim(),
        &web.account_id,
        &state.config.jwt_secret,
    )
    .ok_or_else(|| {
        AppError::BadRequest(
            "Кодовые слова устарели. Нажмите «Обновить слова» и попробуйте снова.".to_string(),
        )
    })?;

    let contact_clean = req
        .contact
        .as_deref()
        .and_then(sanitize_display_name)
        .map(|s| s.trim().chars().take(64).collect::<String>())
        .filter(|s| !s.is_empty());

    let created = create_manual_link_request(
        &state.pool,
        &web.account_id,
        &username,
        &phrase,
        contact_clean.as_deref(),
    )
    .await?;

    state.emit_admin_event(AdminLiveEvent::ManualLinksChanged);
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(web.account_id.clone()),
    });

    let next_phrase = generate_manual_phrase();
    let next_token =
        issue_manual_phrase_token(&web.account_id, &next_phrase, &state.config.jwt_secret)?;
    let requests = list_user_manual_link_requests(&state.pool, &web.account_id).await?;

    Ok(Json(serde_json::json!({
        "ok": true,
        "request": created,
        "phrase": next_phrase,
        "phrase_token": next_token,
        "requests": requests,
    })))
}

#[derive(Deserialize)]
pub struct ManualLinkCancelRequest {
    pub id: String,
}

pub async fn web_manual_link_cancel_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<ManualLinkCancelRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let req_id = req.id.trim();
    if req_id.is_empty() {
        return Err(AppError::BadRequest("Не указан идентификатор заявки".to_string()));
    }
    cancel_user_manual_link_request(&state.pool, &web.account_id, req_id).await?;
    state.emit_admin_event(AdminLiveEvent::ManualLinksChanged);
    state.emit_admin_event(AdminLiveEvent::WebAccountsChanged {
        account_id: Some(web.account_id.clone()),
    });
    let requests = list_user_manual_link_requests(&state.pool, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "requests": requests,
    })))
}

fn summary_id(s: &chatoverlay_shared::UserSummary) -> &str {
    &s.id
}

struct WebSsePresenceGuard {
    state: AppState,
    account_id: String,
    conn_id: u64,
}

impl Drop for WebSsePresenceGuard {
    fn drop(&mut self) {
        let state = self.state.clone();
        let account_id = self.account_id.clone();
        let conn_id = self.conn_id;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if state.hub.unregister_web_sse(&account_id, conn_id).await {
                    let deltas = state
                        .hub
                        .clear_web_room_presence_for_account(&account_id)
                        .await;
                    apply_web_room_deltas(&state, deltas).await;
                    state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                        user_id: String::new(),
                        is_online: false,
                    });
                }
            });
        }
    }
}

async fn is_web_sse_room_allowed(
    state: &AppState,
    account_id: Option<&str>,
    scoped_key: &str,
) -> bool {
    if !(scoped_key.contains("|inst:") || scoped_key.contains("|world:")) {
        return false;
    }
    if !state.hub.is_room_hidden_on_site(scoped_key).await {
        return true;
    }
    let Some(acc_id) = account_id else {
        return false;
    };
    let uids = list_user_ids_for_web_account(&state.pool, acc_id)
        .await
        .unwrap_or_default();
    state.hub.is_any_user_in_game_room(scoped_key, &uids).await
}

pub async fn web_events_sse(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let web_account_id = match extract_cookie(&headers, WEB_COOKIE_NAME) {
        Some(tok) => match verify_web_session_token(&tok, &state.config.jwt_secret) {
            Some(claims) => get_web_account_by_id(&state.pool, &claims.sub)
                .await
                .ok()
                .flatten()
                .map(|acc| acc.id),
            None => None,
        },
        None => None,
    };
    let is_web_authed = web_account_id.is_some();

    let sse_guard = if let Some(ref acc_id) = web_account_id {
        let linked_uids = list_user_ids_for_web_account(&state.pool, acc_id)
            .await
            .unwrap_or_default();
        let conn_id = state.hub.alloc_web_sse_id();
        if state.hub.register_web_sse(acc_id, conn_id, linked_uids).await {
            state.emit_admin_event(AdminLiveEvent::PresenceChanged {
                user_id: String::new(),
                is_online: true,
            });
        }
        Some(WebSsePresenceGuard {
            state: state.clone(),
            account_id: acc_id.clone(),
            conn_id,
        })
    } else {
        None
    };

    let rx = state.admin_tx.subscribe();
    let sse_state = state.clone();
    let sse_acc_id = web_account_id.clone();
    let stream = futures_util::stream::unfold((rx, sse_guard), move |(mut rx, guard)| {
        let sse_state = sse_state.clone();
        let sse_acc_id = sse_acc_id.clone();
        async move {
            loop {
                match rx.recv().await {
                    Ok(evt) => {
                        let safe_evt: Option<AdminLiveEvent> = if is_web_authed {
                            match evt {
                                AdminLiveEvent::RoomsChanged
                                | AdminLiveEvent::PresenceChanged { .. } => {
                                    Some(AdminLiveEvent::RoomsChanged)
                                }
                                AdminLiveEvent::RoomAnnouncement { ref scoped_key, .. } => {
                                    let allowed = match scoped_key {
                                        Some(sk) => {
                                            is_web_sse_room_allowed(
                                                &sse_state,
                                                sse_acc_id.as_deref(),
                                                sk,
                                            )
                                            .await
                                        }
                                        None => true,
                                    };
                                    if allowed { Some(evt) } else { None }
                                }
                                AdminLiveEvent::AnnouncementRemoved { .. } => Some(evt),
                                AdminLiveEvent::RoomMessage { ref scoped_key, .. }
                                | AdminLiveEvent::RoomTyping { ref scoped_key, .. } => {
                                    if is_web_sse_room_allowed(
                                        &sse_state,
                                        sse_acc_id.as_deref(),
                                        scoped_key,
                                    )
                                    .await
                                    {
                                        Some(evt)
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            }
                        } else {
                            match evt {
                                AdminLiveEvent::RoomsChanged
                                | AdminLiveEvent::PresenceChanged { .. } => {
                                    Some(AdminLiveEvent::RoomsChanged)
                                }
                                _ => None,
                            }
                        };
                        if let Some(e) = safe_evt {
                            if let Ok(json) = serde_json::to_string(&e) {
                                return Some((
                                    Ok::<Event, Infallible>(
                                        Event::default().event("web_update").data(json),
                                    ),
                                    (rx, guard),
                                ));
                            }
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        if let Ok(json) = serde_json::to_string(&AdminLiveEvent::RoomsChanged) {
                            return Some((
                                Ok::<Event, Infallible>(
                                    Event::default().event("web_update").data(json),
                                ),
                                (rx, guard),
                            ));
                        }
                    }
                    Err(RecvError::Closed) => return None,
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_nopad_encodes_pkce_challenge() {
        let digest = Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(
            base64url_nopad(&digest),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn sanitize_next_path_blocks_open_redirects_and_allows_safe_paths() {
        assert_eq!(sanitize_next_path(Some("/sessions")), "/sessions");
        assert_eq!(sanitize_next_path(Some("/privacy")), "/privacy");
        assert_eq!(
            sanitize_next_path(Some("/cabinet?ticket=abc_123-XYZ")),
            "/cabinet?ticket=abc_123-XYZ"
        );
        assert_eq!(sanitize_next_path(Some("/cabinet?tab=1")), "/cabinet");
        assert_eq!(sanitize_next_path(Some("/cabinet?ticket=bad/path")), "/cabinet");
        assert_eq!(sanitize_next_path(Some("//evil.com")), "/cabinet");
        assert_eq!(sanitize_next_path(Some("/\\evil.com")), "/cabinet");
        assert_eq!(sanitize_next_path(Some("https://evil.com")), "/cabinet");
        assert_eq!(sanitize_next_path(Some("/admin")), "/cabinet");
        assert_eq!(sanitize_next_path(None), "/cabinet");
    }

    #[tokio::test]
    async fn not_found_fallback_returns_html_for_pages_and_json_for_api() {
        use axum::body::to_bytes;

        let page_resp = not_found_fallback("/does-not-exist".parse().unwrap()).await;
        assert_eq!(page_resp.status(), axum::http::StatusCode::NOT_FOUND);
        assert_eq!(
            page_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        let page_bytes = to_bytes(page_resp.into_body(), 1024 * 1024).await.unwrap();
        let page_html = String::from_utf8(page_bytes.to_vec()).unwrap();
        assert!(page_html.contains("404"));
        assert!(page_html.contains("/error.css"));

        let api_resp = not_found_fallback("/api/missing".parse().unwrap()).await;
        assert_eq!(api_resp.status(), axum::http::StatusCode::NOT_FOUND);
        assert_eq!(
            api_resp
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json")
        );

        let ws_resp = not_found_fallback("/ws/other".parse().unwrap()).await;
        assert_eq!(ws_resp.status(), axum::http::StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn web_session_send_and_messages_enforce_scope_and_ram_only_game_history() {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        let cfg = crate::config::AppConfig {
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
            discord_app_id: Some("123456789012345678".to_string()),
            nick_moderation_api_base: "https://ai.starimg.ru/v1".to_string(),
            nick_moderation_api_key: None,
            nick_moderation_model: "deepseek-chat".to_string(),
        };
        let state = AppState::new(pool.clone(), cfg.clone());

        let cab = crate::db::create_email_web_account(&pool, "sec-web@example.com", "pw", "SecCab")
            .await
            .unwrap();
        let (uid1, _) = crate::db::admin_create_or_link_roblox_account(
            &pool,
            "99887766",
            "SecRbx",
            "SecDisplay",
            Some(&cab.id),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let scoped_game = crate::state::scoped_room_key("ver1", "inst:123:evicted");
        let scoped_dm = crate::state::scoped_room_key("ver1", "dm:u1:u2");
        let author = crate::db::get_linked_profile_for_web_send(&pool, &cfg, &cab.id, &uid1)
            .await
            .unwrap()
            .unwrap();
        let game_msg = chatoverlay_shared::ChatMessage {
            id: "gm-1".into(),
            room_id: "inst:123:evicted".into(),
            author: author.clone(),
            text: "old server msg".into(),
            kind: chatoverlay_shared::MessageKind::Normal,
            created_at: chrono::Utc::now().timestamp_millis(),
            from_web: false,
        };
        let dm_msg = chatoverlay_shared::ChatMessage {
            id: "dm-1".into(),
            room_id: "dm:u1:u2".into(),
            author,
            text: "saved dm msg".into(),
            kind: chatoverlay_shared::MessageKind::Normal,
            created_at: chrono::Utc::now().timestamp_millis(),
            from_web: false,
        };
        crate::db::insert_chat_message(&pool, "ver1", &game_msg).await.unwrap();
        crate::db::insert_chat_message(&pool, "ver1", &dm_msg).await.unwrap();

        // Evicted game room must NOT reload messages from 7-day SQLite storage
        let game_hist = crate::routes::admin_routes::build_session_messages_response(&state, scoped_game.clone())
            .await
            .unwrap();
        assert!(game_hist.messages.is_empty());

        // DM room keeps 7-day SQLite history fallback
        let dm_hist = crate::routes::admin_routes::build_session_messages_response(&state, scoped_dm.clone())
            .await
            .unwrap();
        assert_eq!(dm_hist.messages.len(), 1);

        // Sending via web cabinet rejects DM / chan and inactive game rooms
        let web = WebUser {
            account_id: cab.id.clone(),
            csrf: "csrf".into(),
        };
        let dm_err = web_session_send_handler(
            State(state.clone()),
            web.clone(),
            Json(WebChatSendRequest {
                scoped_key: scoped_dm,
                text: "nope".into(),
                profile_user_id: Some(uid1.clone()),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(dm_err, AppError::Forbidden(_)));

        let chan_err = web_session_send_handler(
            State(state.clone()),
            web.clone(),
            Json(WebChatSendRequest {
                scoped_key: crate::state::scoped_room_key("ver1", "chan:staff"),
                text: "nope".into(),
                profile_user_id: Some(uid1.clone()),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(chan_err, AppError::Forbidden(_)));

        let inactive_err = web_session_send_handler(
            State(state.clone()),
            web,
            Json(WebChatSendRequest {
                scoped_key: scoped_game,
                text: "hello?".into(),
                profile_user_id: Some(uid1),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(inactive_err, AppError::NotFound(_)));

        // RPC config & place validation
        let rpc_cfg = rpc_config_handler(State(state.clone())).await;
        assert_eq!(rpc_cfg.0.discord_app_id.as_deref(), Some("123456789012345678"));
        let bad_place = rpc_place_info_handler(State(state.clone()), Path("bad/place".to_string()))
            .await
            .unwrap_err();
        assert!(matches!(bad_place, AppError::BadRequest(_)));

        // Fresh place_meta_cache entry is returned immediately without hitting Roblox API
        let now_ms = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "INSERT INTO place_meta_cache (place_id, game_name, icon_url, updated_at, name_updated_at, icon_updated_at) VALUES (?1, ?2, ?3, ?4, ?4, ?4)",
        )
        .bind("891852901")
        .bind("Greenville")
        .bind("https://tr.rbxcdn.com/fresh-icon.png")
        .bind(now_ms)
        .execute(&pool)
        .await
        .unwrap();
        let fresh_rpc = rpc_place_info_handler(State(state.clone()), Path("891852901".to_string()))
            .await
            .unwrap();
        assert_eq!(fresh_rpc.0.game_name.as_deref(), Some("Greenville"));
        assert_eq!(
            fresh_rpc.0.icon_url.as_deref(),
            Some("https://tr.rbxcdn.com/fresh-icon.png")
        );
        assert!(state.place_names_cache.read().await.contains_key("891852901"));
        assert!(state.place_icons_cache.read().await.contains_key("891852901"));

        // Split TTL: a fresh name must NOT mark an expired icon_url as fresh
        let expired_ts = now_ms - crate::state::PLACE_META_CACHE_TTL_MS - 5_000;
        sqlx::query(
            "INSERT INTO place_meta_cache (place_id, game_name, icon_url, updated_at, name_updated_at, icon_updated_at) VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
        )
        .bind("9990001")
        .bind("Fresh Title")
        .bind("https://tr.rbxcdn.com/stale-icon.png")
        .bind(now_ms)
        .bind(expired_ts)
        .execute(&pool)
        .await
        .unwrap();
        let split_info = state.resolve_place_rpc_info("9990001").await;
        assert_eq!(split_info.game_name.as_deref(), Some("Fresh Title"));
        // Even if Roblox API is unreachable or refreshed, name stays fresh in RAM cache while stale icon is not cached as fresh on failure
        assert!(state.place_names_cache.read().await.contains_key("9990001"));

        // /roblox-icon.png serves valid PNG bytes
        let icon_resp = crate::routes::admin_routes::roblox_rpc_icon().await;
        assert_eq!(icon_resp.status(), axum::http::StatusCode::OK);
        let icon_bytes = axum::body::to_bytes(icon_resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert!(icon_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn custom_nick_blocklist_catches_translit_and_leetspeak_profanity() {
        for bad in ["pisun", "p1sun", "MyPisun99", "pisyun", "chlen", "zalupka", "b1yat"] {
            assert!(
                check_custom_nick_blocklist(bad).is_err(),
                "expected blocklist rejection for {bad}"
            );
        }
        for good in ["Shadow Wolf", "Alex_99", "Drifter", "Kaipov"] {
            assert!(
                check_custom_nick_blocklist(good).is_ok(),
                "unexpected blocklist rejection for {good}"
            );
        }
    }

    #[tokio::test]
    async fn web_room_presence_and_typing_sync_with_ws_and_sessions() {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        let cfg = crate::config::AppConfig {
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
        };
        let state = AppState::new(pool.clone(), cfg);

        let (uid_game, _) = crate::db::admin_create_or_link_roblox_account(
            &pool, "111222", "InGameUser", "InGameDisplay", None, None, None, None, None, None,
        )
        .await
        .unwrap();
        let cab = crate::db::create_email_web_account(&pool, "web-pres@example.com", "pw", "WebCab")
            .await
            .unwrap();
        let (uid_web, _) = crate::db::admin_create_or_link_roblox_account(
            &pool, "333444", "WebUser", "WebDisplay", Some(&cab.id), None, None, None, None, None,
        )
        .await
        .unwrap();

        let scoped = crate::state::scoped_room_key("ver1", "inst:891852901:live-job");
        let (mut ws_rx, _, _, _, _, _, _, _) = state
            .hub
            .subscribe(&scoped, 1, &uid_game, Vec::new())
            .await;
        let mut sse_rx = state.admin_tx.subscribe();

        let web = WebUser {
            account_id: cab.id.clone(),
            csrf: "csrf".into(),
        };

        let _ = web_session_presence_handler(
            State(state.clone()),
            web.clone(),
            Json(WebSessionPresenceRequest {
                scoped_key: scoped.clone(),
                profile_user_id: Some(uid_web.clone()),
                active: true,
            }),
        )
        .await
        .unwrap();

        let detail = crate::routes::admin_routes::build_session_messages_response(&state, scoped.clone())
            .await
            .unwrap();
        assert_eq!(detail.online_members.len(), 2);
        let m_game = detail.online_members.iter().find(|m| m.id == uid_game).unwrap();
        let m_web = detail.online_members.iter().find(|m| m.id == uid_web).unwrap();
        assert!(!m_game.from_web);
        assert!(m_web.from_web);

        // Verify WS receives RoomOnlineCount(2) + RoomMemberJoinedInfo(from_web=true)
        let mut saw_joined_web = false;
        while let Ok(bytes) = ws_rx.try_recv() {
            if let Ok(ServerPacket::RoomMemberJoinedInfo { user, .. }) =
                chatoverlay_shared::decode_server_packet(&bytes)
            {
                if user.id == uid_web && user.from_web {
                    saw_joined_web = true;
                }
            }
        }
        assert!(saw_joined_web);

        let _ = web_session_typing_handler(
            State(state.clone()),
            web.clone(),
            Json(WebSessionTypingRequest {
                scoped_key: scoped.clone(),
                profile_user_id: uid_web.clone(),
                is_typing: true,
            }),
        )
        .await
        .unwrap();

        let mut saw_ws_typing = false;
        while let Ok(bytes) = ws_rx.try_recv() {
            if let Ok(ServerPacket::TypingState { user_id, is_typing, from_web, .. }) =
                chatoverlay_shared::decode_server_packet(&bytes)
            {
                if user_id == uid_web && is_typing && from_web {
                    saw_ws_typing = true;
                }
            }
        }
        assert!(saw_ws_typing);

        let mut saw_sse_typing = false;
        while let Ok(evt) = sse_rx.try_recv() {
            if let AdminLiveEvent::RoomTyping { user_id, from_web, is_typing, .. } = evt {
                if user_id == uid_web && from_web && is_typing {
                    saw_sse_typing = true;
                }
            }
        }
        assert!(saw_sse_typing);

        let _ = web_session_presence_handler(
            State(state.clone()),
            web.clone(),
            Json(WebSessionPresenceRequest {
                scoped_key: scoped.clone(),
                profile_user_id: Some(uid_web.clone()),
                active: false,
            }),
        )
        .await
        .unwrap();
        let detail_after = crate::routes::admin_routes::build_session_messages_response(&state, scoped.clone())
            .await
            .unwrap();
        assert_eq!(detail_after.online_members.len(), 1);
        assert_eq!(detail_after.online_members[0].id, uid_game);

        // Re-join via web, then hide the room -> evict_web_members_in_room must remove web member
        let _ = web_session_presence_handler(
            State(state.clone()),
            web,
            Json(WebSessionPresenceRequest {
                scoped_key: scoped.clone(),
                profile_user_id: Some(uid_web.clone()),
                active: true,
            }),
        )
        .await
        .unwrap();
        assert!(state.hub.set_room_site_visibility(&scoped, false).await);
        let deltas = state.hub.evict_web_members_in_room(&scoped).await;
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].left_user_ids, vec![uid_web]);
        assert_eq!(deltas[0].online_count, 1);
    }

    #[tokio::test]
    async fn hidden_server_is_visible_on_site_only_while_linked_profile_is_in_game() {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        let cfg = crate::config::AppConfig {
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
        };
        let state = AppState::new(pool.clone(), cfg);

        let cab_owner = crate::db::create_email_web_account(&pool, "owner-hid@example.com", "pw", "Owner")
            .await
            .unwrap();
        let (uid_owner, _) = crate::db::admin_create_or_link_roblox_account(
            &pool, "555111", "OwnerRbx", "OwnerRbx", Some(&cab_owner.id), None, None, None, None, None,
        )
        .await
        .unwrap();

        let cab_stranger = crate::db::create_email_web_account(&pool, "stranger-hid@example.com", "pw", "Stranger")
            .await
            .unwrap();
        let (uid_stranger, _) = crate::db::admin_create_or_link_roblox_account(
            &pool, "555222", "StrangerRbx", "StrangerRbx", Some(&cab_stranger.id), None, None, None, None, None,
        )
        .await
        .unwrap();

        let (uid_peer, _) = crate::db::admin_create_or_link_roblox_account(
            &pool, "555333", "PeerRbx", "PeerRbx", None, None, None, None, None, None,
        )
        .await
        .unwrap();

        let scoped = crate::state::scoped_room_key("ver1", "inst:891852901:hidden-self");
        let (_rx1, _, _, _, _, _, _, _) = state.hub.subscribe(&scoped, 10, &uid_owner, Vec::new()).await;
        let (_rx2, _, _, _, _, _, _, _) = state.hub.subscribe(&scoped, 20, &uid_peer, Vec::new()).await;
        assert!(state.hub.set_room_site_visibility(&scoped, false).await);

        let web_owner = WebUser {
            account_id: cab_owner.id.clone(),
            csrf: "csrf".into(),
        };
        let web_stranger = WebUser {
            account_id: cab_stranger.id.clone(),
            csrf: "csrf".into(),
        };

        // Stranger must NOT see the hidden room and must be blocked on messages/send/presence/SSE
        let Json(stranger_list) = web_sessions_handler(State(state.clone()), web_stranger.clone())
            .await
            .unwrap();
        assert_eq!(stranger_list["active_rooms"].as_array().unwrap().len(), 0);
        assert_eq!(stranger_list["hidden_servers_count"].as_u64(), Some(1));
        assert!(matches!(
            web_session_messages_handler(
                State(state.clone()),
                web_stranger.clone(),
                Query(SessionMessagesQuery { scoped_key: scoped.clone() }),
            )
            .await,
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            web_session_presence_handler(
                State(state.clone()),
                web_stranger.clone(),
                Json(WebSessionPresenceRequest {
                    scoped_key: scoped.clone(),
                    profile_user_id: Some(uid_stranger),
                    active: true,
                }),
            )
            .await
            .unwrap_err(),
            AppError::Forbidden(_)
        ));
        assert!(!is_web_sse_room_allowed(&state, Some(&cab_stranger.id), &scoped).await);

        // Owner whose Roblox profile IS in-game on the hidden server sees and can use it
        let Json(owner_list) = web_sessions_handler(State(state.clone()), web_owner.clone())
            .await
            .unwrap();
        let owner_rooms = owner_list["active_rooms"].as_array().unwrap();
        assert_eq!(owner_rooms.len(), 1);
        assert_eq!(owner_rooms[0]["hidden_on_site"].as_bool(), Some(true));
        assert_eq!(owner_list["hidden_servers_count"].as_u64(), Some(0));

        assert!(is_web_sse_room_allowed(&state, Some(&cab_owner.id), &scoped).await);
        let _ = web_session_presence_handler(
            State(state.clone()),
            web_owner.clone(),
            Json(WebSessionPresenceRequest {
                scoped_key: scoped.clone(),
                profile_user_id: Some(uid_owner.clone()),
                active: true,
            }),
        )
        .await
        .unwrap();
        let _ = web_session_send_handler(
            State(state.clone()),
            web_owner.clone(),
            Json(WebChatSendRequest {
                scoped_key: scoped.clone(),
                text: "msg from phone on hidden server".into(),
                profile_user_id: Some(uid_owner),
            }),
        )
        .await
        .unwrap();

        // Owner leaves the game while peer remains -> owner loses web access & is evicted immediately
        assert!(state.hub.unsubscribe(&scoped, 10).await.is_some());
        crate::ws::evict_unauthorized_web_members_in_hidden_room(&state, &scoped).await;

        let Json(owner_list_after) = web_sessions_handler(State(state.clone()), web_owner.clone())
            .await
            .unwrap();
        assert_eq!(owner_list_after["active_rooms"].as_array().unwrap().len(), 0);
        assert_eq!(owner_list_after["hidden_servers_count"].as_u64(), Some(1));
        assert!(matches!(
            web_session_messages_handler(
                State(state.clone()),
                web_owner,
                Query(SessionMessagesQuery { scoped_key: scoped.clone() }),
            )
            .await,
            Err(AppError::Forbidden(_))
        ));
        assert!(!is_web_sse_room_allowed(&state, Some(&cab_owner.id), &scoped).await);
    }

    #[tokio::test]
    async fn unified_link_requires_game_room_persists_hwid_and_flags_mismatches() {
        let pool = crate::db::init_pool("sqlite::memory:").await.unwrap();
        let cfg = crate::config::AppConfig {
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
        };
        let state = AppState::new(pool.clone(), cfg);

        let now_ms = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            r#"
            INSERT INTO users (id, username, display_name, password_hash, created_at, log_external_user_id, log_external_username, last_hwid_hash)
            VALUES ('u_link_1', 'LegitPlayer', 'LegitPlayer', 'hash', ?1, '777888999', 'LegitPlayer', 'hw_legit_1')
            "#,
        )
        .bind(now_ms)
        .execute(&pool)
        .await
        .unwrap();

        let peer: SocketAddr = "203.0.113.42:55555".parse().unwrap();
        let headers = HeaderMap::new();
        let auth = AuthUser { user_id: "u_link_1".to_string() };

        // 1. Not in an inst: room (lobby / desktop) -> rejected
        let lobby_err = client_create_link_ticket_handler(
            State(state.clone()),
            ConnectInfo(peer),
            headers.clone(),
            auth.clone(),
        )
        .await
        .unwrap_err();
        assert!(matches!(lobby_err, AppError::BadRequest(_)));

        // 2. Old code-in-overlay endpoints return BadRequest
        assert!(matches!(web_generate_link_code_handler().await, Err(AppError::BadRequest(_))));
        assert!(matches!(client_redeem_link_code_handler().await, Err(AppError::BadRequest(_))));

        // 3. Join an inst: room and register online -> ticket creation succeeds
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        state.hub.register_online_user("u_link_1", 1, "ver1".into(), tx).await;
        let scoped = crate::state::scoped_room_key("ver1", "inst:123456:job-abc");
        let _ = state.hub.subscribe(&scoped, 1, "u_link_1", Vec::new()).await;

        let Json(ticket_resp) = client_create_link_ticket_handler(
            State(state.clone()),
            ConnectInfo(peer),
            headers.clone(),
            auth.clone(),
        )
        .await
        .unwrap();
        let ticket = ticket_resp["ticket"].as_str().unwrap().to_string();
        let confirm_code = ticket_resp["confirm_code"].as_str().unwrap().to_string();

        // Confirm on web cabinet -> rejects wrong confirm_code, then persists HWID/IP on valid code
        let cab1 = crate::db::create_email_web_account(&pool, "cab1@example.com", "pw", "Cab1")
            .await
            .unwrap();
        let wrong_code_err = web_confirm_ticket_handler(
            State(state.clone()),
            ConnectInfo(peer),
            headers.clone(),
            WebUser {
                account_id: cab1.id.clone(),
                csrf: "csrf1".into(),
            },
            Json(ConfirmTicketRequest {
                ticket: ticket.clone(),
                confirm_code: "000-000".into(),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(wrong_code_err, AppError::BadRequest(_)));

        let _ = web_confirm_ticket_handler(
            State(state.clone()),
            ConnectInfo(peer),
            headers.clone(),
            WebUser {
                account_id: cab1.id.clone(),
                csrf: "csrf1".into(),
            },
            Json(ConfirmTicketRequest {
                ticket,
                confirm_code,
            }),
        )
        .await
        .unwrap();

        let presence = state.hub.online_presence_full().await;
        let detail = crate::db::fetch_web_account_detail(&pool, &cab1.id, &presence)
            .await
            .unwrap()
            .unwrap();
        let linked = detail.account.linked_profiles;
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].linked_hwid_hash.as_deref(), Some("hw_legit_1"));
        assert_eq!(linked[0].linked_ip_prefix.as_deref(), Some("203.0.113.0/24"));

        // 4. Another HWID spoofing the same Roblox profile -> rejected AND logs suspicious_link_attempt
        sqlx::query(
            r#"
            INSERT INTO users (id, username, display_name, password_hash, created_at, log_external_user_id, log_external_username, last_hwid_hash)
            VALUES ('u_spoof', 'Spoofer', 'Spoofer', 'hash', ?1, '777888999', 'LegitPlayer', 'hw_attacker_99')
            "#,
        )
        .bind(now_ms)
        .execute(&pool)
        .await
        .unwrap();
        let (tx2, _rx2) = tokio::sync::mpsc::channel(4);
        state.hub.register_online_user("u_spoof", 2, "ver1".into(), tx2).await;
        let _ = state.hub.subscribe(&scoped, 2, "u_spoof", Vec::new()).await;

        let spoof_err = client_create_link_ticket_handler(
            State(state.clone()),
            ConnectInfo(peer),
            headers,
            AuthUser { user_id: "u_spoof".to_string() },
        )
        .await
        .unwrap_err();
        assert!(matches!(spoof_err, AppError::BadRequest(_)));

        let alert_row = sqlx::query(
            "SELECT alert_type, new_hwid_hash, new_hint FROM security_alerts WHERE alert_type = 'suspicious_link_attempt' LIMIT 1",
        )
        .fetch_optional(&pool)
        .await
        .unwrap()
        .expect("suspicious_link_attempt alert must be logged");
        assert_eq!(alert_row.try_get::<Option<String>, _>("new_hwid_hash").unwrap().as_deref(), Some("hw_attacker_99"));
        assert_eq!(alert_row.try_get::<Option<String>, _>("new_hint").unwrap().as_deref(), Some("203.0.113.0/24"));
    }
}
