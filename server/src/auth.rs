use crate::error::AppError;
use crate::state::AppState;
use argon2::password_hash::{rand_core::OsRng, SaltString};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::net::SocketAddr;

pub const ADMIN_COOKIE_NAME: &str = "co_admin_session";
pub const WEB_COOKIE_NAME: &str = "co_web_session";
pub const OAUTH_STATE_COOKIE_NAME: &str = "co_oauth_state";

#[derive(Debug, Serialize, Deserialize)]
pub struct AccessClaims {
    pub sub: String,
    pub exp: usize,
    pub iat: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AdminSessionClaims {
    pub sub: String,
    pub csrf: String,
    pub exp: usize,
    pub iat: usize,
}

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: String,
}

#[derive(Debug, Clone)]
pub struct AdminUser {
    pub username: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WebSessionClaims {
    pub sub: String,
    pub csrf: String,
    pub exp: usize,
    pub iat: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OAuthStateClaims {
    pub nonce: String,
    pub next: String,
    pub exp: usize,
    pub iat: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ManualPhraseClaims {
    pub sub: String,
    pub phrase: String,
    pub exp: usize,
    pub iat: usize,
}

#[derive(Debug, Clone)]
pub struct WebUser {
    pub account_id: String,
    #[allow(dead_code)]
    pub csrf: String,
}

pub fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    argon2
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::Internal(format!("Password hash failure: {e}")))
}

pub fn verify_password(password: &str, hash: &str) -> Result<bool, AppError> {
    let parsed =
        PasswordHash::new(hash).map_err(|e| AppError::Internal(format!("Bad password hash: {e}")))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

pub fn generate_refresh_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn extract_raw_client_ip(headers: &HeaderMap, peer: SocketAddr) -> String {
    if peer.ip().is_loopback() {
        // Caddy on 127.0.0.1 appends the true TCP client IP at the end of X-Forwarded-For.
        // Taking the rightmost valid IP entry prevents clients from spoofing X-Forwarded-For!
        headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| {
                s.split(',')
                    .rev()
                    .map(str::trim)
                    .find(|p| p.parse::<std::net::IpAddr>().is_ok())
            })
            .map(str::to_string)
            .or_else(|| {
                headers
                    .get("x-real-ip")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| s.parse::<std::net::IpAddr>().is_ok())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| peer.ip().to_string())
    } else {
        peer.ip().to_string()
    }
}

/// Returns a privacy-preserving subnet prefix (`/24` for IPv4, `/48` for IPv6)
/// so minor dynamic ISP IP changes in the same area can be recognized without storing raw IPs.
pub fn extract_ip_prefix(raw_ip: &str) -> String {
    if let Ok(ip) = raw_ip.trim().parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                let oct = v4.octets();
                format!("{}.{}.{}.0/24", oct[0], oct[1], oct[2])
            }
            std::net::IpAddr::V6(v6) => {
                let seg = v6.segments();
                format!("{:x}:{:x}:{:x}::/48", seg[0], seg[1], seg[2])
            }
        }
    } else {
        "unknown".to_string()
    }
}

/// Optional geo coordinates passed by trusted local reverse proxy headers (`X-Geo-Lat`, `X-Geo-Lon`).
/// Ignored unless the direct TCP peer is loopback to prevent client spoofing.
pub fn extract_geo_coords(headers: &HeaderMap, peer: SocketAddr) -> Option<(f64, f64)> {
    if !peer.ip().is_loopback() {
        return None;
    }
    let lat = headers
        .get("x-geo-lat")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())?;
    let lon = headers
        .get("x-geo-lon")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())?;
    if lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
    {
        Some((lat, lon))
    } else {
        None
    }
}

/// Haversine distance in kilometers between two `(lat, lon)` points.
#[allow(dead_code)]
pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const R: f64 = 6371.0;
    let d_lat = (lat2 - lat1).to_radians();
    let d_lon = (lon2 - lon1).to_radians();
    let a = (d_lat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (d_lon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    R * c
}

pub fn hash_ip_str(raw_ip: &str, salt: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(b":");
    hasher.update(raw_ip.as_bytes());
    format!("ip:{}", hex::encode(hasher.finalize()))
}

pub fn hash_client_ip(headers: &HeaderMap, peer: SocketAddr, salt: &str) -> String {
    let raw_ip = extract_raw_client_ip(headers, peer);
    hash_ip_str(&raw_ip, salt)
}

pub fn normalize_hwid_hash(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.len() < 16 || s.len() > 128 {
        return None;
    }
    if !s.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '-') {
        return None;
    }
    Some(s.to_ascii_lowercase())
}

pub fn issue_access_token(
    user_id: &str,
    secret: &str,
    ttl_secs: u64,
) -> Result<String, AppError> {
    let now = chrono::Utc::now().timestamp() as usize;
    let claims = AccessClaims {
        sub: user_id.to_string(),
        iat: now,
        exp: now + ttl_secs as usize,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| AppError::Internal(format!("JWT encode failed: {e}")))
}

pub fn verify_access_token(token: &str, secret: &str) -> Result<String, AppError> {
    let validation = Validation::default();
    let data = decode::<AccessClaims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map_err(|_| AppError::Unauthorized("Invalid or expired access token".to_string()))?;
    Ok(data.claims.sub)
}

pub fn issue_admin_session_token(secret: &str) -> Result<(String, String), AppError> {
    let csrf = generate_refresh_token();
    let now = chrono::Utc::now().timestamp() as usize;
    let claims = AdminSessionClaims {
        sub: "admin-web".to_string(),
        csrf: csrf.clone(),
        iat: now,
        exp: now + 2 * 3600,
    };
    let jwt = encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(format!("admin-cookie:{secret}").as_bytes()),
    )
    .map_err(|e| AppError::Internal(format!("Admin session encode failed: {e}")))?;
    Ok((jwt, csrf))
}

pub fn verify_admin_session_token(token: &str, secret: &str) -> Option<AdminSessionClaims> {
    let validation = Validation::default();
    decode::<AdminSessionClaims>(
        token,
        &DecodingKey::from_secret(format!("admin-cookie:{secret}").as_bytes()),
        &validation,
    )
    .ok()
    .map(|d| d.claims)
}

pub fn issue_web_session_token(account_id: &str, secret: &str) -> Result<(String, String), AppError> {
    let csrf = generate_refresh_token();
    let now = chrono::Utc::now().timestamp() as usize;
    let claims = WebSessionClaims {
        sub: account_id.to_string(),
        csrf: csrf.clone(),
        iat: now,
        exp: now + 7 * 24 * 3600,
    };
    let jwt = encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(format!("web-cookie:{secret}").as_bytes()),
    )
    .map_err(|e| AppError::Internal(format!("Web session encode failed: {e}")))?;
    Ok((jwt, csrf))
}

pub fn verify_web_session_token(token: &str, secret: &str) -> Option<WebSessionClaims> {
    let validation = Validation::default();
    decode::<WebSessionClaims>(
        token,
        &DecodingKey::from_secret(format!("web-cookie:{secret}").as_bytes()),
        &validation,
    )
    .ok()
    .map(|d| d.claims)
}

pub fn issue_oauth_state_token(nonce: &str, next: &str, secret: &str) -> Result<String, AppError> {
    let now = chrono::Utc::now().timestamp() as usize;
    let claims = OAuthStateClaims {
        nonce: nonce.to_string(),
        next: next.to_string(),
        iat: now,
        exp: now + 600,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(format!("oauth-state:{secret}").as_bytes()),
    )
    .map_err(|e| AppError::Internal(format!("OAuth state encode failed: {e}")))
}

pub fn verify_oauth_state_token(token: &str, secret: &str) -> Option<OAuthStateClaims> {
    let validation = Validation::default();
    decode::<OAuthStateClaims>(
        token,
        &DecodingKey::from_secret(format!("oauth-state:{secret}").as_bytes()),
        &validation,
    )
    .ok()
    .map(|d| d.claims)
}

pub fn issue_manual_phrase_token(
    account_id: &str,
    phrase: &str,
    secret: &str,
) -> Result<String, AppError> {
    let now = chrono::Utc::now().timestamp() as usize;
    let claims = ManualPhraseClaims {
        sub: account_id.to_string(),
        phrase: phrase.to_string(),
        iat: now,
        exp: now + 3600,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(format!("manual-phrase:{secret}").as_bytes()),
    )
    .map_err(|e| AppError::Internal(format!("Manual phrase encode failed: {e}")))
}

pub fn verify_manual_phrase_token(token: &str, account_id: &str, secret: &str) -> Option<String> {
    let validation = Validation::default();
    let claims = decode::<ManualPhraseClaims>(
        token,
        &DecodingKey::from_secret(format!("manual-phrase:{secret}").as_bytes()),
        &validation,
    )
    .ok()
    .map(|d| d.claims)?;
    if claims.sub == account_id && !claims.phrase.trim().is_empty() {
        Some(claims.phrase)
    } else {
        None
    }
}

pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookie_hdr = headers.get(COOKIE)?.to_str().ok()?;
    for part in cookie_hdr.split(';') {
        let mut kv = part.trim().splitn(2, '=');
        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn is_admin_ip_allowed(headers: &HeaderMap, peer: Option<SocketAddr>, allowed: &[String]) -> bool {
    if allowed.is_empty() {
        return true;
    }
    let Some(addr) = peer else {
        return false;
    };
    let raw_ip = extract_raw_client_ip(headers, addr);
    allowed.iter().any(|ip| ip == &raw_ip)
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| AppError::Unauthorized("Missing Authorization header".to_string()))?;

        let token = header
            .strip_prefix("Bearer ")
            .ok_or_else(|| AppError::Unauthorized("Invalid Authorization scheme".to_string()))?;

        let user_id = verify_access_token(token, &state.config.jwt_secret)?;
        Ok(Self { user_id })
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0);

        if !is_admin_ip_allowed(&parts.headers, peer, &state.config.admin_allowed_ips) {
            return Err(AppError::Forbidden("IP not in admin allowlist".to_string()));
        }

        let ip_key = peer
            .map(|p| hash_client_ip(&parts.headers, p, &state.config.ip_hash_salt))
            .unwrap_or_else(|| "unknown".to_string());

        if state.admin_lockout.is_blocked(&ip_key).await {
            return Err(AppError::TooManyRequests(
                "Доступ заблокирован на 1 час".to_string(),
            ));
        }

        // 1) X-Admin-Key header (CLI / automation)
        if let Some(provided) = parts
            .headers
            .get("x-admin-key")
            .and_then(|v| v.to_str().ok())
        {
            if state.config.admin_api_key.len() < 32 {
                return Err(AppError::Forbidden("Access denied".to_string()));
            }
            if constant_time_eq(provided, &state.config.admin_api_key) {
                return Ok(Self {
                    username: "admin-key".to_string(),
                });
            }
            state.admin_lockout.block(&ip_key).await;
            tracing::warn!(ip_hash = %ip_key, "Invalid X-Admin-Key attempt; locked for 1 hour");
            return Err(AppError::TooManyRequests(
                "Неверный ключ — IP заблокирован на 1 час".to_string(),
            ));
        }

        // 2) Signed HttpOnly cookie + CSRF double-submit header (Web Admin UI)
        if let Some(cookie_tok) = extract_cookie(&parts.headers, ADMIN_COOKIE_NAME) {
            if let Some(claims) = verify_admin_session_token(&cookie_tok, &state.config.jwt_secret)
            {
                let is_mutating = !matches!(parts.method, Method::GET | Method::HEAD);
                if is_mutating {
                    let csrf_hdr = parts
                        .headers
                        .get("x-csrf-token")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if !constant_time_eq(csrf_hdr, &claims.csrf) {
                        return Err(AppError::Forbidden("Invalid CSRF token".to_string()));
                    }
                }
                return Ok(Self {
                    username: "admin-web".to_string(),
                });
            }
            return Err(AppError::Unauthorized("Admin session expired".to_string()));
        }

        // 3) Fallback: Admin JWT Bearer token (in-overlay Admin tab)
        let auth = AuthUser::from_request_parts(parts, state).await?;
        let row = sqlx::query("SELECT username, is_admin, password_hash FROM users WHERE id = ?1")
            .bind(&auth.user_id)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(|| AppError::Unauthorized("User not found".to_string()))?;

        let username: String = row.try_get("username")?;
        let is_admin_flag: i64 = row.try_get("is_admin")?;
        let password_hash: String = row.try_get("password_hash")?;

        let is_env_admin = password_hash != "!auto" && state.config.is_admin_username(&username);
        if is_admin_flag == 0 && !is_env_admin {
            return Err(AppError::Forbidden("Admin privileges required".to_string()));
        }

        Ok(Self { username })
    }
}

impl FromRequestParts<AppState> for WebUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let cookie_tok = extract_cookie(&parts.headers, WEB_COOKIE_NAME)
            .ok_or_else(|| AppError::Unauthorized("Требуется вход в личный кабинет".to_string()))?;
        let claims = verify_web_session_token(&cookie_tok, &state.config.jwt_secret)
            .ok_or_else(|| AppError::Unauthorized("Сессия кабинета истекла".to_string()))?;

        let is_mutating = !matches!(parts.method, Method::GET | Method::HEAD);
        if is_mutating {
            let csrf_hdr = parts
                .headers
                .get("x-csrf-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !constant_time_eq(csrf_hdr, &claims.csrf) {
                return Err(AppError::Forbidden("Неверный CSRF-токен".to_string()));
            }
        }

        let exists: Option<String> = sqlx::query_scalar("SELECT id FROM web_accounts WHERE id = ?1")
            .bind(&claims.sub)
            .fetch_optional(&state.pool)
            .await?;
        let account_id =
            exists.ok_or_else(|| AppError::Unauthorized("Учётная запись не найдена".to_string()))?;

        Ok(Self {
            account_id,
            csrf: claims.csrf,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_and_jwt_roundtrip() {
        let hash = hash_password("s3cr3t-password!").unwrap();
        assert!(verify_password("s3cr3t-password!", &hash).unwrap());
        assert!(!verify_password("wrong-password", &hash).unwrap());

        let secret = "super-secret-signing-key-32bytes!";
        let token = issue_access_token("user-123", secret, 600).unwrap();
        let uid = verify_access_token(&token, secret).unwrap();
        assert_eq!(uid, "user-123");
        assert!(verify_access_token(&token, "wrong-secret-signing-key-32bytes!").is_err());
    }

    #[test]
    fn admin_cookie_token_roundtrip() {
        let secret = "super-secret-signing-key-32bytes!";
        let (jwt, csrf) = issue_admin_session_token(secret).unwrap();
        let claims = verify_admin_session_token(&jwt, secret).unwrap();
        assert_eq!(claims.csrf, csrf);
        assert!(verify_admin_session_token(&jwt, "other-secret-key-32-bytes-long!").is_none());
    }

    #[test]
    fn constant_time_compare() {
        assert!(constant_time_eq("abc123", "abc123"));
        assert!(!constant_time_eq("abc123", "abc124"));
        assert!(!constant_time_eq("abc", "abcd"));
    }

    #[test]
    fn hwid_validation() {
        assert!(normalize_hwid_hash(Some("0123456789abcdef0123456789abcdef")).is_some());
        assert!(normalize_hwid_hash(Some("too-short")).is_none());
        assert!(normalize_hwid_hash(Some("invalid!char$here1234")).is_none());
    }

    #[test]
    fn geo_headers_require_loopback_proxy_and_finite_bounds() {
        let mut hdrs = HeaderMap::new();
        hdrs.insert("x-geo-lat", "55.7558".parse().unwrap());
        hdrs.insert("x-geo-lon", "37.6173".parse().unwrap());

        let loopback: SocketAddr = "127.0.0.1:12345".parse().unwrap();
        let remote: SocketAddr = "203.0.113.10:12345".parse().unwrap();
        assert_eq!(extract_geo_coords(&hdrs, loopback), Some((55.7558, 37.6173)));
        assert_eq!(extract_geo_coords(&hdrs, remote), None);

        hdrs.insert("x-geo-lat", "NaN".parse().unwrap());
        assert_eq!(extract_geo_coords(&hdrs, loopback), None);
    }
}
