use super::admin_routes::{
    build_active_sessions_response, build_session_messages_response, dispatch_web_chat_message,
    parse_scoped_key, static_asset, SessionMessagesQuery,
};
use crate::auth::{
    constant_time_eq, extract_cookie, hash_client_ip, hash_password, issue_oauth_state_token,
    issue_web_session_token, verify_admin_session_token, verify_oauth_state_token,
    verify_password, verify_web_session_token, AuthUser, OAUTH_STATE_COOKIE_NAME,
    WEB_COOKIE_NAME, ADMIN_COOKIE_NAME, WebOrAdminViewer, WebUser,
};
use crate::db::{
    authenticate_email_web_account, bind_roblox_profile_to_web_account, check_global_ban,
    consume_overlay_to_web_ticket, create_bio_challenge, create_email_web_account,
    create_overlay_to_web_ticket, create_web_to_overlay_code, fetch_web_admin_sender,
    get_bio_challenge, get_linked_profile_for_web_send, get_web_account_by_id,
    list_web_account_profiles, mark_bio_challenge_consumed, peek_overlay_to_web_ticket,
    redeem_web_to_overlay_code, unlink_web_account_profile, upsert_google_web_account,
};
use crate::error::AppError;
use crate::state::{AdminLiveEvent, AppState};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::header::{CACHE_CONTROL, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chatoverlay_shared::sanitize_display_name;
use rand::rngs::OsRng;
use rand::Rng;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

const BIO_WORDS: &[&str] = &[
    "apple", "basket", "beach", "bench", "berry", "bird", "boat", "bread", "brick", "bridge",
    "brook", "cabin", "candle", "cedar", "chair", "chalk", "cloud", "clover", "comet", "coral",
    "creek", "crown", "dawn", "door", "feather", "field", "flame", "flute", "forest", "frost",
    "garden", "gate", "glass", "grass", "harbor", "hill", "honey", "island", "jade", "kettle",
    "lake", "lamp", "lantern", "leaf", "lemon", "maple", "meadow", "melon",
];

const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

fn generate_bio_phrase() -> String {
    let mut rng = OsRng;
    let mut chosen = Vec::with_capacity(6);
    for _ in 0..6 {
        let idx = rng.gen_range(0..BIO_WORDS.len());
        chosen.push(BIO_WORDS[idx]);
    }
    chosen.join(" ")
}

fn generate_link_code() -> String {
    let mut rng = OsRng;
    let mut raw = String::with_capacity(9);
    for i in 0..8 {
        if i == 4 {
            raw.push('-');
        }
        let idx = rng.gen_range(0..CODE_ALPHABET.len());
        raw.push(CODE_ALPHABET[idx] as char);
    }
    raw
}

fn generate_confirm_code() -> String {
    let mut rng = OsRng;
    let a: u16 = rng.gen_range(100..1000);
    let b: u16 = rng.gen_range(100..1000);
    format!("{a:03}-{b:03}")
}

fn normalize_link_code(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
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

fn normalize_email(raw: &str) -> Result<String, AppError> {
    let email = raw.trim().to_ascii_lowercase();
    if email.len() < 5 || email.len() > 120 || email.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::BadRequest("Введите корректный email".to_string()));
    }
    let Some((local, domain)) = email.split_once('@') else {
        return Err(AppError::BadRequest("Введите корректный email".to_string()));
    };
    if local.is_empty() || domain.len() < 3 || !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return Err(AppError::BadRequest("Введите корректный email".to_string()));
    }
    Ok(email)
}

fn sanitize_next_path(raw: Option<&str>) -> String {
    let s = raw.unwrap_or("/cabinet").trim();
    if s.starts_with('/') && !s.starts_with("//") && !s.contains('\r') && !s.contains('\n') {
        s.to_string()
    } else {
        "/cabinet".to_string()
    }
}

pub async fn cabinet_page() -> Response {
    static_asset("text/html; charset=utf-8", include_str!("../profile.html"))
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

pub async fn legal_page() -> Response {
    static_asset("text/html; charset=utf-8", include_str!("../legal.html"))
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

pub async fn web_me_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let google_enabled =
        state.config.google_client_id.is_some() && state.config.google_client_secret.is_some();

    let mut admin_preview = false;
    let mut admin_csrf_token = None;
    let mut admin_web_sender = None;
    if let Some(admin_tok) = extract_cookie(&headers, ADMIN_COOKIE_NAME) {
        if let Some(claims) = verify_admin_session_token(&admin_tok, &state.config.jwt_secret) {
            admin_preview = true;
            admin_csrf_token = Some(claims.csrf);
            admin_web_sender = fetch_web_admin_sender(&state.pool, &state.config).await.ok();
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
                    "admin_web_sender": admin_web_sender,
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
        "admin_web_sender": admin_web_sender,
    }))
    .into_response();
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[derive(Deserialize)]
pub struct WebRegisterRequest {
    pub email: String,
    pub password: String,
    pub display_name: Option<String>,
}

pub async fn web_register_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<WebRegisterRequest>,
) -> Result<Response, AppError> {
    let ip_key = hash_client_ip(&headers, peer, &state.config.ip_hash_salt);
    if state.auth_limiter.check(&format!("web_reg:{ip_key}")).await.is_err() {
        return Err(AppError::TooManyRequests(
            "Слишком много попыток регистрации. Подождите несколько минут.".to_string(),
        ));
    }

    let email = normalize_email(&req.email)?;
    if req.password.len() < 8 || req.password.len() > 128 {
        return Err(AppError::BadRequest(
            "Пароль должен содержать от 8 до 128 символов".to_string(),
        ));
    }
    let default_name = email.split('@').next().unwrap_or("Player");
    let display_name = req
        .display_name
        .as_deref()
        .and_then(sanitize_display_name)
        .unwrap_or_else(|| {
            sanitize_display_name(default_name).unwrap_or_else(|| "Player".to_string())
        });

    let pw_hash = hash_password(&req.password)?;
    let account = create_email_web_account(&state.pool, &email, &pw_hash, &display_name).await?;
    let (jwt, csrf) = issue_web_session_token(&account.id, &state.config.jwt_secret)?;
    let cookie = build_web_session_cookie(&jwt, is_https_request(peer, &headers));

    let mut resp = Json(serde_json::json!({
        "ok": true,
        "csrf_token": csrf,
        "account": account,
    }))
    .into_response();
    resp.headers_mut()
        .insert(SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

#[derive(Deserialize)]
pub struct WebLoginRequest {
    pub email: String,
    pub password: String,
}

pub async fn web_login_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<WebLoginRequest>,
) -> Result<Response, AppError> {
    let ip_key = hash_client_ip(&headers, peer, &state.config.ip_hash_salt);
    if state.auth_limiter.check(&format!("web_login:{ip_key}")).await.is_err() {
        return Err(AppError::TooManyRequests(
            "Слишком много попыток входа. Попробуйте через 5 минут.".to_string(),
        ));
    }

    let email = normalize_email(&req.email)?;
    let (account, pw_hash) = authenticate_email_web_account(&state.pool, &email)
        .await?
        .ok_or_else(|| AppError::Unauthorized("Неверная почта или пароль".to_string()))?;

    if !verify_password(&req.password, &pw_hash)? {
        return Err(AppError::Unauthorized(
            "Неверная почта или пароль".to_string(),
        ));
    }

    let (jwt, csrf) = issue_web_session_token(&account.id, &state.config.jwt_secret)?;
    let cookie = build_web_session_cookie(&jwt, is_https_request(peer, &headers));
    let profiles = list_web_account_profiles(&state.pool, &state.config, &account.id).await?;

    let mut resp = Json(serde_json::json!({
        "ok": true,
        "csrf_token": csrf,
        "account": account,
        "profiles": profiles,
    }))
    .into_response();
    resp.headers_mut()
        .insert(SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

pub async fn web_logout_handler() -> Response {
    let cookie = format!("{WEB_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0");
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
    let Some(ref client_id) = state.config.google_client_id else {
        let dest = format!("{next}?auth_error=google_not_configured");
        return (StatusCode::FOUND, [(LOCATION, dest)]).into_response();
    };
    if state.config.google_client_secret.is_none() {
        let dest = format!("{next}?auth_error=google_not_configured");
        return (StatusCode::FOUND, [(LOCATION, dest)]).into_response();
    }

    let nonce = crate::auth::generate_refresh_token();
    let Ok(state_jwt) = issue_oauth_state_token(&nonce, &next, &state.config.jwt_secret) else {
        return (StatusCode::FOUND, [(LOCATION, "/cabinet?auth_error=oauth_state")]).into_response();
    };
    let redirect_uri = format!("{}/api/web/auth/google/callback", state.config.public_base_url);
    let auth_url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=openid%20email%20profile&state={}&prompt=select_account",
        url_encode(client_id),
        url_encode(&redirect_uri),
        url_encode(&state_jwt)
    );

    let https = is_https_request(peer, &headers);
    let state_cookie = if https {
        format!("{OAUTH_STATE_COOKIE_NAME}={nonce}; HttpOnly; Secure; SameSite=Lax; Path=/api/web/auth/google; Max-Age=600")
    } else {
        format!("{OAUTH_STATE_COOKIE_NAME}={nonce}; HttpOnly; SameSite=Lax; Path=/api/web/auth/google; Max-Age=600")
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
    let clear_oauth_cookie = format!("{OAUTH_STATE_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/api/web/auth/google; Max-Age=0");
    let redirect_err = |next: &str, code: &str, clr: &str| -> Response {
        let mut resp = (StatusCode::FOUND, [(LOCATION, format!("{next}?auth_error={code}"))]).into_response();
        resp.headers_mut()
            .insert(SET_COOKIE, HeaderValue::from_str(clr).unwrap());
        resp
    };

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
    let Some(cookie_nonce) = extract_cookie(&headers, OAUTH_STATE_COOKIE_NAME) else {
        return redirect_err(&next, "missing_nonce", &clear_oauth_cookie);
    };
    if !constant_time_eq(&cookie_nonce, &claims.nonce) {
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

#[derive(Deserialize)]
struct RobloxUserLookupResp {
    id: u64,
    name: String,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct RobloxUsernameSearchEntry {
    id: u64,
    name: String,
}

#[derive(Deserialize)]
struct RobloxUsernameSearchResp {
    data: Vec<RobloxUsernameSearchEntry>,
}

async fn fetch_roblox_profile_by_input(raw_input: &str) -> Result<RobloxUserLookupResp, AppError> {
    let trimmed = raw_input.trim().trim_start_matches('@');
    if trimmed.is_empty() || trimmed.len() > 36 {
        return Err(AppError::BadRequest(
            "Укажите корректный никнейм или User ID Roblox".to_string(),
        ));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("ChatOverlay/0.1 (+https://chatoverlay.online)")
        .build()
        .map_err(|e| AppError::Internal(format!("HTTP client init failed: {e}")))?;

    let target_id: u64 = if trimmed.chars().all(|c| c.is_ascii_digit()) {
        trimmed
            .parse::<u64>()
            .map_err(|_| AppError::BadRequest("Некорректный Roblox User ID".to_string()))?
    } else {
        if !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(AppError::BadRequest(
                "Ник Roblox может содержать только латинские буквы, цифры и '_'".to_string(),
            ));
        }
        let resp = client
            .post("https://users.roblox.com/v1/usernames/users")
            .json(&serde_json::json!({
                "usernames": [trimmed],
                "excludeBannedUsers": false,
            }))
            .send()
            .await
            .map_err(|_| {
                AppError::Internal("Не удалось связаться с Roblox API".to_string())
            })?;
        if !resp.status().is_success() {
            return Err(AppError::Internal(
                "Roblox API временно недоступен, попробуйте позже".to_string(),
            ));
        }
        let parsed: RobloxUsernameSearchResp = resp.json().await.map_err(|_| {
            AppError::Internal("Не удалось разобрать ответ Roblox API".to_string())
        })?;
        let first = parsed
            .data
            .into_iter()
            .find(|u| u.name.eq_ignore_ascii_case(trimmed))
            .ok_or_else(|| AppError::NotFound("Пользователь с таким ником в Roblox не найден".to_string()))?;
        first.id
    };

    let detail_url = format!("https://users.roblox.com/v1/users/{target_id}");
    let detail_resp = client.get(&detail_url).send().await.map_err(|_| {
        AppError::Internal("Не удалось получить профиль Roblox".to_string())
    })?;
    if detail_resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(AppError::NotFound("Профиль Roblox не найден".to_string()));
    }
    if !detail_resp.status().is_success() {
        return Err(AppError::Internal(
            "Roblox API временно ограничил запросы — попробуйте через пару секунд".to_string(),
        ));
    }
    let profile: RobloxUserLookupResp = detail_resp.json().await.map_err(|_| {
        AppError::Internal("Некорректный ответ профиля Roblox".to_string())
    })?;
    Ok(profile)
}

#[derive(Deserialize)]
pub struct BioStartRequest {
    pub roblox_input: String,
}

pub async fn bio_link_start_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<BioStartRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    if state
        .auth_limiter
        .check(&format!("bio_start:{}", web.account_id))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много запросов проверки. Подождите пару минут.".to_string(),
        ));
    }

    let profile = fetch_roblox_profile_by_input(&req.roblox_input).await?;
    let rbx_id = profile.id.to_string();
    let phrase = generate_bio_phrase();
    let challenge = create_bio_challenge(
        &state.pool,
        &web.account_id,
        &rbx_id,
        &profile.name,
        &phrase,
        15 * 60 * 1000,
    )
    .await?;

    Ok(Json(serde_json::json!({
        "challenge_id": challenge.id,
        "roblox_user_id": rbx_id,
        "roblox_username": profile.name,
        "roblox_display_name": profile.display_name.unwrap_or(challenge.roblox_username),
        "phrase": challenge.phrase,
        "expires_at": challenge.expires_at,
    })))
}

#[derive(Deserialize)]
pub struct BioVerifyRequest {
    pub challenge_id: String,
}

fn description_contains_phrase(description: &str, phrase: &str) -> bool {
    let norm_desc: String = description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let norm_phrase: String = phrase
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    !norm_phrase.is_empty() && norm_desc.contains(&norm_phrase)
}

pub async fn bio_link_verify_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<BioVerifyRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    if state
        .auth_limiter
        .check(&format!("bio_verify:{}", web.account_id))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много попыток проверки описания. Подождите минуту.".to_string(),
        ));
    }

    let challenge = get_bio_challenge(&state.pool, &web.account_id, req.challenge_id.trim())
        .await?
        .ok_or_else(|| AppError::NotFound("Запрос проверки не найден".to_string()))?;
    if challenge.consumed || challenge.expires_at < chrono::Utc::now().timestamp_millis() {
        return Err(AppError::BadRequest(
            "Срок действия фразы истёк — сгенерируйте новую".to_string(),
        ));
    }

    let profile = fetch_roblox_profile_by_input(&challenge.roblox_user_id).await?;
    let desc = profile.description.as_deref().unwrap_or("");
    if !description_contains_phrase(desc, &challenge.phrase) {
        return Err(AppError::BadRequest(
            "Фраза ещё не найдена в описании (About) вашего профиля Roblox. Сохраните изменения на roblox.com и повторите через 5–10 секунд.".to_string(),
        ));
    }

    if let Some(reason) =
        check_global_ban(&state.pool, None, Some(&challenge.roblox_user_id), None, None).await?
    {
        return Err(AppError::Forbidden(format!(
            "Этот Roblox-аккаунт заблокирован: {reason}"
        )));
    }

    let display_name = profile
        .display_name
        .unwrap_or_else(|| profile.name.clone());
    bind_roblox_profile_to_web_account(
        &state.pool,
        &web.account_id,
        &challenge.roblox_user_id,
        &profile.name,
        &display_name,
        "bio",
        None,
    )
    .await?;

    let _ = mark_bio_challenge_consumed(&state.pool, &challenge.id).await;
    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;

    Ok(Json(serde_json::json!({
        "ok": true,
        "profiles": profiles,
    })))
}

pub async fn client_create_link_ticket_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT
            u.username,
            u.display_name,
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

    let ext_name: Option<String> = row.try_get("ext_name")?;
    let username: String = row.try_get("username")?;
    let display_name: String = row.try_get("display_name")?;
    let rbx_name = ext_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(username);

    let ticket = crate::auth::generate_refresh_token();
    let confirm_code = generate_confirm_code();
    let secret_hash = sha256_hex(&ticket);
    let expires_at = create_overlay_to_web_ticket(
        &state.pool,
        &auth.user_id,
        &rbx_id,
        &rbx_name,
        &display_name,
        &secret_hash,
        &confirm_code,
        5 * 60 * 1000,
    )
    .await?;

    let open_url = format!("{}/cabinet?ticket={ticket}", state.config.public_base_url);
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
    _web: WebUser,
    Query(query): Query<TicketQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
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
}

pub async fn web_confirm_ticket_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<ConfirmTicketRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let hash = sha256_hex(req.ticket.trim());
    consume_overlay_to_web_ticket(&state.pool, &hash, &web.account_id).await?;
    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "profiles": profiles,
    })))
}

pub async fn web_generate_link_code_handler(
    State(state): State<AppState>,
    web: WebUser,
) -> Result<Json<serde_json::Value>, AppError> {
    if state
        .auth_limiter
        .check(&format!("gen_code:{}", web.account_id))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много кодов за короткое время".to_string(),
        ));
    }
    let code = generate_link_code();
    let norm = normalize_link_code(&code);
    let hash = sha256_hex(&format!("code:{norm}"));
    let expires_at = create_web_to_overlay_code(&state.pool, &web.account_id, &hash, 5 * 60 * 1000).await?;
    Ok(Json(serde_json::json!({
        "code": code,
        "expires_at": expires_at,
    })))
}

#[derive(Deserialize)]
pub struct ClientRedeemCodeRequest {
    pub code: String,
}

pub async fn client_redeem_link_code_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    auth: AuthUser,
    Json(req): Json<ClientRedeemCodeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let ip_key = hash_client_ip(&headers, peer, &state.config.ip_hash_salt);
    if state
        .auth_limiter
        .check(&format!("redeem_code:{ip_key}"))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Слишком много попыток ввода кода. Подождите 5 минут.".to_string(),
        ));
    }

    let norm = normalize_link_code(&req.code);
    if norm.len() < 6 || norm.len() > 16 {
        return Err(AppError::BadRequest(
            "Введите 8-значный код из личного кабинета".to_string(),
        ));
    }

    let row = sqlx::query(
        r#"
        SELECT
            u.username,
            u.display_name,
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
                "Сначала зайдите в Roblox, чтобы определить профиль для привязки".to_string(),
            )
        })?
        .to_string();
    let ext_name: Option<String> = row.try_get("ext_name")?;
    let username: String = row.try_get("username")?;
    let display_name: String = row.try_get("display_name")?;
    let rbx_name = ext_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(username);

    let hash = sha256_hex(&format!("code:{norm}"));
    redeem_web_to_overlay_code(
        &state.pool,
        &hash,
        &auth.user_id,
        &rbx_id,
        &rbx_name,
        &display_name,
    )
    .await?;

    Ok(Json(serde_json::json!({
        "ok": true,
        "roblox_username": rbx_name,
        "roblox_user_id": rbx_id,
    })))
}

#[derive(Deserialize)]
pub struct UnlinkProfileRequest {
    pub roblox_user_id: String,
}

pub async fn web_unlink_profile_handler(
    State(state): State<AppState>,
    web: WebUser,
    Json(req): Json<UnlinkProfileRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    unlink_web_account_profile(&state.pool, &web.account_id, req.roblox_user_id.trim()).await?;
    let profiles = list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "profiles": profiles,
    })))
}

pub async fn web_overview_handler(
    State(state): State<AppState>,
    _viewer: WebOrAdminViewer,
) -> Result<Json<super::admin_routes::AdminOverviewResponse>, AppError> {
    let (total_online, in_game_online, active_rooms) = state.hub.presence_counts().await;
    let latest_release = state.latest_manifest.read().await.clone();
    Ok(Json(super::admin_routes::AdminOverviewResponse {
        in_game_online,
        total_online,
        active_rooms,
        latest_release,
        github_releases_url: "https://github.com/kaip0v/ChatOverlay/releases/latest",
    }))
}

pub async fn web_sessions_handler(
    State(state): State<AppState>,
    viewer: WebOrAdminViewer,
) -> Result<Json<serde_json::Value>, AppError> {
    let base = build_active_sessions_response(&state).await?;
    let profiles = match viewer {
        WebOrAdminViewer::Web(web) => {
            list_web_account_profiles(&state.pool, &state.config, &web.account_id).await?
        }
        WebOrAdminViewer::Admin(_) => Vec::new(),
    };
    Ok(Json(serde_json::json!({
        "active_rooms": base.active_rooms,
        "recent_rooms": [],
        "web_sender": base.web_sender,
        "profiles": profiles,
    })))
}

pub async fn web_session_messages_handler(
    State(state): State<AppState>,
    viewer: WebOrAdminViewer,
    Query(query): Query<SessionMessagesQuery>,
) -> Result<Json<super::admin_routes::AdminSessionMessagesResponse>, AppError> {
    let (_, room_id) = parse_scoped_key(&query.scoped_key)?;
    if room_id.starts_with("dm:") && !matches!(viewer, WebOrAdminViewer::Admin(_)) {
        return Err(AppError::Forbidden(
            "Личные переписки недоступны через общий список комнат".to_string(),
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
    viewer: WebOrAdminViewer,
    Json(req): Json<WebChatSendRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (_, room_id) = parse_scoped_key(&req.scoped_key)?;
    if room_id.starts_with("dm:") && !matches!(viewer, WebOrAdminViewer::Admin(_)) {
        return Err(AppError::Forbidden(
            "Отправка в чужие личные сообщения запрещена".to_string(),
        ));
    }

    let author = match viewer {
        WebOrAdminViewer::Web(web) => {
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
            let summary =
                get_linked_profile_for_web_send(&state.pool, &state.config, &web.account_id, pid)
                    .await?
                    .ok_or_else(|| {
                        AppError::Forbidden("Выбранный профиль не привязан к вашему кабинету".to_string())
                    })?;
            if let Some(reason) = check_global_ban(
                &state.pool,
                Some(&summary.id),
                summary.external_user_id.as_deref(),
                None,
                None,
            )
            .await?
            {
                return Err(AppError::Forbidden(format!(
                    "Выбранный профиль заблокирован: {reason}"
                )));
            }
            summary
        }
        WebOrAdminViewer::Admin(_) => {
            fetch_web_admin_sender(&state.pool, &state.config).await?
        }
    };

    let chat_msg = dispatch_web_chat_message(&state, &req.scoped_key, &req.text, author).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "message": chat_msg,
    })))
}

pub async fn web_events_sse(
    State(state): State<AppState>,
    _viewer: WebOrAdminViewer,
) -> Response {
    let rx = state.admin_tx.subscribe();
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(evt) => {
                    let safe_evt = match &evt {
                        AdminLiveEvent::RoomsChanged
                        | AdminLiveEvent::PresenceChanged { .. }
                        | AdminLiveEvent::UserChanged { .. }
                        | AdminLiveEvent::RoomAnnouncement { .. } => Some(&evt),
                        AdminLiveEvent::RoomMessage { scoped_key, .. } => {
                            if scoped_key.contains("|dm:") {
                                None
                            } else {
                                Some(&evt)
                            }
                        }
                        _ => None,
                    };
                    if let Some(e) = safe_evt {
                        if let Ok(json) = serde_json::to_string(e) {
                            return Some((
                                Ok::<Event, Infallible>(
                                    Event::default().event("web_update").data(json),
                                ),
                                rx,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bio_phrase_uses_six_safe_english_words_and_matches_case_insensitively() {
        let phrase = generate_bio_phrase();
        let words: Vec<&str> = phrase.split_whitespace().collect();
        assert_eq!(words.len(), 6);
        for w in &words {
            assert!(BIO_WORDS.contains(w));
            assert!(w.chars().all(|c| c.is_ascii_lowercase()));
        }
        assert!(description_contains_phrase(
            &format!("Hello!\n  {}  \nRoblox fan", phrase.to_ascii_uppercase()),
            &phrase
        ));
        assert!(!description_contains_phrase("only one word apple", &phrase));
    }
}
