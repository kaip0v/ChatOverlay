use crate::auth::{
    extract_geo_coords, extract_ip_prefix, extract_raw_client_ip, generate_refresh_token,
    hash_ip_str, hash_password, hash_token, issue_access_token, normalize_hwid_hash,
    verify_password, AuthUser,
};
use crate::db::{
    allocate_unique_username, check_global_ban, fetch_user_summary, fetch_user_summary_with_admin,
    insert_player_diagnostic, record_telemetry_and_check_anomalies,
    recover_unverified_auto_account, resolve_verified_external_claim,
    sanitize_unverified_display_name, update_auto_display_name, PlayerDiagnosticInput,
    TelemetryInput, VerifiedExtResolution,
};
use crate::error::AppError;
use crate::state::{AdminLiveEvent, AppState};
use crate::ws::validate_client_build_code;
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::Json;
use chatoverlay_shared::{
    sanitize_display_name, validate_username, AuthResponse, AutoAuthRequest, LoginRequest,
    RefreshRequest, RegisterRequest, UserSummary, MAX_PASSWORD_LEN, MIN_PASSWORD_LEN,
};
use sqlx::Row;
use std::net::SocketAddr;
use uuid::Uuid;

fn check_http_build_code(headers: &HeaderMap, state: &AppState) -> Result<(), AppError> {
    if state.config.allowed_build_codes.is_empty() {
        return Ok(());
    }
    let header_val = headers
        .get("x-chatoverlay-build")
        .and_then(|v| v.to_str().ok());
    if validate_client_build_code(
        header_val,
        &state.config.allowed_build_codes,
        state.config.allow_opensource_build,
    )
    .is_none()
    {
        return Err(AppError::Forbidden(
            "Неактуальная или неподтверждённая сборка клиента. Скачайте обновление".to_string(),
        ));
    }
    Ok(())
}

pub async fn register(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    check_http_build_code(&headers, &state)?;
    let raw_ip = extract_raw_client_ip(&headers, peer);
    let ip_hash = hash_ip_str(&raw_ip, &state.config.ip_hash_salt);
    let ip_prefix = extract_ip_prefix(&raw_ip);
    let geo = extract_geo_coords(&headers, peer);
    let hwid_hash = normalize_hwid_hash(req.hwid_hash.as_deref());

    if let Some(reason) =
        check_global_ban(&state.pool, None, None, Some(&ip_hash), hwid_hash.as_deref()).await?
    {
        return Err(AppError::Forbidden(format!("Access banned: {reason}")));
    }

    let username = req.username.trim();
    if !validate_username(username) {
        return Err(AppError::BadRequest(
            "Username must be 3-24 chars (letters, digits, _, -)".to_string(),
        ));
    }
    if state.config.is_admin_username(username) {
        return Err(AppError::Forbidden("Reserved username".to_string()));
    }
    if !(MIN_PASSWORD_LEN..=MAX_PASSWORD_LEN).contains(&req.password.len()) {
        return Err(AppError::BadRequest(format!(
            "Password must be {MIN_PASSWORD_LEN}-{MAX_PASSWORD_LEN} characters"
        )));
    }

    if state
        .auth_limiter
        .check(&format!("reg:{ip_hash}"))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Too many registration attempts".to_string(),
        ));
    }

    let existing = sqlx::query("SELECT 1 FROM users WHERE username = ?1")
        .bind(username)
        .fetch_optional(&state.pool)
        .await?;
    if existing.is_some() {
        return Err(AppError::Conflict("Username is already taken".to_string()));
    }

    let user_id = Uuid::new_v4().to_string();
    let requested_dn = req
        .display_name
        .as_deref()
        .and_then(sanitize_display_name);
    let safe_dn = sanitize_unverified_display_name(
        &state.pool,
        &state.config,
        &user_id,
        requested_dn.as_deref(),
    )
    .await?;
    let display_name = safe_dn.unwrap_or_else(|| username.to_string());

    let password_hash = hash_password(&req.password)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let is_admin: i64 = 0;

    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash, is_admin, last_ip_hash, last_hwid_hash, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(&user_id)
    .bind(username)
    .bind(&display_name)
    .bind(&password_hash)
    .bind(is_admin)
    .bind(&ip_hash)
    .bind(&hwid_hash)
    .bind(now_ms)
    .execute(&state.pool)
    .await?;

    if let Ok(outcome) = record_telemetry_and_check_anomalies(
        &state.pool,
        &user_id,
        TelemetryInput {
            ip_hash: Some(&ip_hash),
            ip_prefix: Some(&ip_prefix),
            geo,
            hwid_hash: hwid_hash.as_deref(),
            log_external_user_id: None,
            log_external_username: None,
        },
    )
    .await
    {
        if outcome.alerts_changed {
            state.emit_admin_event(AdminLiveEvent::AlertsChanged);
        }
    }
    state.emit_admin_event(AdminLiveEvent::UserChanged {
        user_id: Some(user_id.clone()),
    });

    let auth = create_session_and_tokens(&state, &user_id, None).await?;
    Ok(Json(auth))
}

/// Passwordless automatic authentication bound to a local device key and detected game profile.
pub async fn auto_auth(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AutoAuthRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    check_http_build_code(&headers, &state)?;
    let device_key = req.device_key.trim();
    if device_key.len() < 32 || device_key.len() > 128 {
        return Err(AppError::BadRequest("Invalid device key".to_string()));
    }

    let raw_ip = extract_raw_client_ip(&headers, peer);
    let ip_hash = hash_ip_str(&raw_ip, &state.config.ip_hash_salt);
    if state
        .auth_limiter
        .check(&format!("auto_ip:{ip_hash}"))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Too many auth requests, please wait".to_string(),
        ));
    }
    let ip_prefix = extract_ip_prefix(&raw_ip);
    let geo = extract_geo_coords(&headers, peer);
    let hwid_hash = normalize_hwid_hash(req.hwid_hash.as_deref());
    let device_key_hash = hash_token(device_key);

    let clean_ext_id = req
        .game_user_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string);
    let clean_ext_name = req
        .game_username
        .as_deref()
        .and_then(sanitize_display_name);
    let clean_display_name = req
        .display_name
        .as_deref()
        .and_then(sanitize_display_name)
        .or_else(|| clean_ext_name.clone());

    let existing = if let Some(ref ext_id) = clean_ext_id {
        let matched = sqlx::query(
            r#"
            SELECT u.id, COALESCE(el.external_user_id, u.log_external_user_id) AS bound_ext_id
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE u.device_key_hash = ?1
              AND (
                  el.external_user_id = ?2
                  OR (el.external_user_id IS NULL AND u.log_external_user_id = ?2)
              )
            ORDER BY u.created_at DESC
            LIMIT 1
            "#,
        )
        .bind(&device_key_hash)
        .bind(ext_id)
        .fetch_optional(&state.pool)
        .await?;

        if matched.is_some() {
            matched
        } else {
            // If this Roblox ID is already verified on an `!auto` account from an approved HWID
            // (e.g. second app folder / fresh device.key on the owner's PC), recover cleanly instead
            // of spawning duplicate `player_*` / `Guest_*` rows.
            let recovered_uid = match resolve_verified_external_claim(
                &state.pool,
                ext_id,
                hwid_hash.as_deref(),
                Some(&ip_hash),
                Some(&ip_prefix),
                geo,
            )
            .await?
            {
                VerifiedExtResolution::RecoveredOwner(uid) => Some(uid),
                VerifiedExtResolution::Blocked { alerts_changed } => {
                    if alerts_changed {
                        state.emit_admin_event(AdminLiveEvent::AlertsChanged);
                    }
                    return Err(AppError::Forbidden(
                        "Этот Roblox ID уже подтверждён. Войдите по логину/паролю или с привязанного устройства.".to_string(),
                    ));
                }
                VerifiedExtResolution::NotVerified => None,
            };

            let recovered_owner = if let Some(ref owner_uid) = recovered_uid {
                Some(owner_uid.clone())
            } else {
                recover_unverified_auto_account(
                    &state.pool,
                    ext_id,
                    hwid_hash.as_deref(),
                    Some(&ip_hash),
                )
                .await?
            };

            if let Some(ref owner_uid) = recovered_owner {
                sqlx::query(
                    "SELECT id, ?2 AS bound_ext_id FROM users WHERE id = ?1 LIMIT 1",
                )
                .bind(owner_uid)
                .bind(ext_id)
                .fetch_optional(&state.pool)
                .await?
            } else {
                // Legacy unbound !auto row on this device with no Roblox ID recorded yet
                sqlx::query(
                    r#"
                    SELECT u.id, u.log_external_user_id AS bound_ext_id
                    FROM users u
                    LEFT JOIN external_links el ON el.user_id = u.id
                    WHERE u.device_key_hash = ?1
                      AND u.password_hash = '!auto'
                      AND el.external_user_id IS NULL
                      AND u.log_external_user_id IS NULL
                    ORDER BY u.created_at DESC
                    LIMIT 1
                    "#,
                )
                .bind(&device_key_hash)
                .fetch_optional(&state.pool)
                .await?
            }
        }
    } else {
        sqlx::query(
            r#"
            SELECT u.id, COALESCE(el.external_user_id, u.log_external_user_id) AS bound_ext_id
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE u.device_key_hash = ?1
            ORDER BY u.created_at DESC
            LIMIT 1
            "#,
        )
        .bind(&device_key_hash)
        .fetch_optional(&state.pool)
        .await?
    };

    let user_id = if let Some(row) = existing {
        let uid: String = row.try_get("id")?;
        let stored_ext_id: Option<String> = row.try_get("bound_ext_id")?;
        let check_ext_id = clean_ext_id.as_deref().or(stored_ext_id.as_deref());

        if let Some(reason) = check_global_ban(
            &state.pool,
            Some(&uid),
            check_ext_id,
            Some(&ip_hash),
            hwid_hash.as_deref(),
        )
        .await?
        {
            return Err(AppError::Forbidden(format!("Доступ заблокирован: {reason}")));
        }

        let _ = sqlx::query(
            "UPDATE users SET device_key_hash = ?2 WHERE id = ?1 AND password_hash = '!auto' AND (device_key_hash IS NULL OR device_key_hash != ?2)",
        )
        .bind(&uid)
        .bind(&device_key_hash)
        .execute(&state.pool)
        .await;

        let outcome = record_telemetry_and_check_anomalies(
            &state.pool,
            &uid,
            TelemetryInput {
                ip_hash: Some(&ip_hash),
                ip_prefix: Some(&ip_prefix),
                geo,
                hwid_hash: hwid_hash.as_deref(),
                log_external_user_id: clean_ext_id.as_deref(),
                log_external_username: clean_ext_name.as_deref(),
            },
        )
        .await?;
        if outcome.alerts_changed {
            state.emit_admin_event(AdminLiveEvent::AlertsChanged);
        }
        if !outcome.spoof_blocked {
            let safe_dn = sanitize_unverified_display_name(
                &state.pool,
                &state.config,
                &uid,
                clean_display_name.as_deref(),
            )
            .await?;
            update_auto_display_name(&state.pool, &uid, safe_dn.as_deref()).await?;
        }
        state.emit_admin_event(AdminLiveEvent::UserChanged {
            user_id: Some(uid.clone()),
        });
        uid
    } else {
        if clean_ext_id.is_none() {
            return Err(AppError::BadRequest(
                "Запустите игру для входа в ChatOverlay".to_string(),
            ));
        }
        if let Some(reason) = check_global_ban(
            &state.pool,
            None,
            clean_ext_id.as_deref(),
            Some(&ip_hash),
            hwid_hash.as_deref(),
        )
        .await?
        {
            return Err(AppError::Forbidden(format!("Доступ заблокирован: {reason}")));
        }

        if state
            .auth_limiter
            .check(&format!("auto:{ip_hash}"))
            .await
            .is_err()
        {
            return Err(AppError::TooManyRequests(
                "Too many registration attempts".to_string(),
            ));
        }

        let uid = Uuid::new_v4().to_string();
        let short_id = uid.replace('-', "");
        let display_slug: Option<String> = clean_display_name.as_deref().and_then(|dn| {
            let filtered: String = dn
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(19)
                .collect();
            if filtered.len() >= 3
                && validate_username(&filtered)
                && !state.config.is_admin_username(&filtered)
            {
                Some(filtered)
            } else {
                None
            }
        });
        let base_username = clean_ext_name
            .as_deref()
            .filter(|s| validate_username(s) && !state.config.is_admin_username(s))
            .map(str::to_string)
            .or(display_slug);
        let mut diag_reason: Option<&'static str> = None;
        let username = if let Some(ref uname) = base_username {
            let chosen = allocate_unique_username(&state.pool, uname, &short_id, None).await?;
            if chosen != *uname {
                diag_reason = Some("username_taken_suffixed");
            }
            chosen
        } else {
            diag_reason = Some("missing_or_invalid_game_username");
            format!("player_{}", &short_id[..10])
        };

        let safe_dn = sanitize_unverified_display_name(
            &state.pool,
            &state.config,
            &uid,
            clean_display_name.as_deref(),
        )
        .await?;
        let display_name = safe_dn
            .or_else(|| clean_ext_name.clone())
            .unwrap_or_else(|| {
                if diag_reason.is_none() {
                    diag_reason = Some("missing_display_name");
                }
                "Player".to_string()
            });
        let now_ms = chrono::Utc::now().timestamp_millis();

        if diag_reason.is_some()
            || username.to_ascii_lowercase().starts_with("player_")
            || username.eq_ignore_ascii_case("player")
            || display_name.eq_ignore_ascii_case("player")
        {
            let reason = diag_reason.unwrap_or("player_literal_detected");
            tracing::warn!(
                user_id = %uid,
                reason,
                username = %username,
                display_name = %display_name,
                game_user_id = ?clean_ext_id,
                game_username = ?clean_ext_name,
                raw_display_name = ?req.display_name,
                "AutoAuth created account with fallback/collision diagnostics"
            );
            insert_player_diagnostic(
                &state.pool,
                PlayerDiagnosticInput {
                    user_id: Some(&uid),
                    reason,
                    username: Some(&username),
                    display_name: Some(&display_name),
                    game_user_id: clean_ext_id.as_deref(),
                    game_username: clean_ext_name.as_deref(),
                    client_version: None,
                    log_excerpt: Some(&format!(
                        "auto_auth: req.game_user_id={:?}, req.game_username={:?}, req.display_name={:?}",
                        req.game_user_id, req.game_username, req.display_name
                    )),
                },
            )
            .await;
        }

        sqlx::query(
            r#"
            INSERT INTO users (
                id, username, display_name, password_hash, is_admin,
                last_ip_hash, last_hwid_hash, last_ip_prefix, device_key_hash, created_at
            ) VALUES (?1, ?2, ?3, '!auto', 0, ?4, ?5, ?6, ?7, ?8)
            "#,
        )
        .bind(&uid)
        .bind(&username)
        .bind(&display_name)
        .bind(&ip_hash)
        .bind(&hwid_hash)
        .bind(&ip_prefix)
        .bind(&device_key_hash)
        .bind(now_ms)
        .execute(&state.pool)
        .await?;

        let outcome = record_telemetry_and_check_anomalies(
            &state.pool,
            &uid,
            TelemetryInput {
                ip_hash: Some(&ip_hash),
                ip_prefix: Some(&ip_prefix),
                geo,
                hwid_hash: hwid_hash.as_deref(),
                log_external_user_id: clean_ext_id.as_deref(),
                log_external_username: clean_ext_name.as_deref(),
            },
        )
        .await?;
        if outcome.alerts_changed {
            state.emit_admin_event(AdminLiveEvent::AlertsChanged);
        }
        state.emit_admin_event(AdminLiveEvent::UserChanged {
            user_id: Some(uid.clone()),
        });
        uid
    };

    let auth = create_session_and_tokens(&state, &user_id, None).await?;
    Ok(Json(auth))
}

pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    check_http_build_code(&headers, &state)?;
    let raw_ip = extract_raw_client_ip(&headers, peer);
    let ip_hash = hash_ip_str(&raw_ip, &state.config.ip_hash_salt);
    let ip_prefix = extract_ip_prefix(&raw_ip);
    let geo = extract_geo_coords(&headers, peer);
    let hwid_hash = normalize_hwid_hash(req.hwid_hash.as_deref());

    let username = req.username.trim();
    if state
        .auth_limiter
        .check(&format!("login_ip:{ip_hash}"))
        .await
        .is_err()
        || state
            .auth_limiter
            .check(&format!("login:{ip_hash}:{}", username.to_lowercase()))
            .await
            .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Too many login attempts, please wait".to_string(),
        ));
    }

    let row = sqlx::query("SELECT id, password_hash, log_external_user_id FROM users WHERE username = ?1")
        .bind(username)
        .fetch_optional(&state.pool)
        .await?;

    let Some(row) = row else {
        return Err(AppError::Unauthorized(
            "Invalid username or password".to_string(),
        ));
    };

    let user_id: String = row.try_get("id")?;
    let password_hash: String = row.try_get("password_hash")?;
    let log_ext_id: Option<String> = row.try_get("log_external_user_id")?;

    if password_hash == "!auto" || !password_hash.starts_with("$argon2") {
        return Err(AppError::Unauthorized(
            "Invalid username or password".to_string(),
        ));
    }
    if !verify_password(&req.password, &password_hash)? {
        return Err(AppError::Unauthorized(
            "Invalid username or password".to_string(),
        ));
    }

    if let Some(reason) = check_global_ban(
        &state.pool,
        Some(&user_id),
        log_ext_id.as_deref(),
        Some(&ip_hash),
        hwid_hash.as_deref(),
    )
    .await?
    {
        return Err(AppError::Forbidden(format!("Account banned: {reason}")));
    }

    let outcome = record_telemetry_and_check_anomalies(
        &state.pool,
        &user_id,
        TelemetryInput {
            ip_hash: Some(&ip_hash),
            ip_prefix: Some(&ip_prefix),
            geo,
            hwid_hash: hwid_hash.as_deref(),
            log_external_user_id: None,
            log_external_username: None,
        },
    )
    .await?;
    if outcome.alerts_changed {
        state.emit_admin_event(AdminLiveEvent::AlertsChanged);
    }

    let auth = create_session_and_tokens(&state, &user_id, None).await?;
    Ok(Json(auth))
}

pub async fn refresh(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<RefreshRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    check_http_build_code(&headers, &state)?;
    let raw_ip = extract_raw_client_ip(&headers, peer);
    let ip_hash = hash_ip_str(&raw_ip, &state.config.ip_hash_salt);
    if state
        .auth_limiter
        .check(&format!("refresh_ip:{ip_hash}"))
        .await
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "Too many refresh requests, please wait".to_string(),
        ));
    }
    let ip_prefix = extract_ip_prefix(&raw_ip);
    let geo = extract_geo_coords(&headers, peer);
    let hwid_hash = normalize_hwid_hash(req.hwid_hash.as_deref());
    let token_hash = hash_token(req.refresh_token.trim());
    let now_ms = chrono::Utc::now().timestamp_millis();

    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        r#"
        SELECT s.id, s.user_id, s.family_id, s.revoked_at, s.expires_at,
               COALESCE(el.external_user_id, u.log_external_user_id) AS ext_id
        FROM sessions s
        JOIN users u ON u.id = s.user_id
        LEFT JOIN external_links el ON el.user_id = s.user_id
        WHERE s.refresh_token_hash = ?1
        LIMIT 1
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = row else {
        return Err(AppError::Unauthorized("Invalid refresh token".to_string()));
    };

    let session_id: String = row.try_get("id")?;
    let user_id: String = row.try_get("user_id")?;
    let family_id: String = row.try_get("family_id")?;
    let revoked_at: Option<i64> = row.try_get("revoked_at")?;
    let expires_at: i64 = row.try_get("expires_at")?;
    let stored_ext_id: Option<String> = row.try_get("ext_id")?;

    if revoked_at.is_some() {
        tracing::warn!(user_id = %user_id, family_id = %family_id, "Refresh token reuse detected; revoking all sessions");
        sqlx::query("UPDATE sessions SET revoked_at = ?2 WHERE user_id = ?1 AND revoked_at IS NULL")
            .bind(&user_id)
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Err(AppError::Unauthorized(
            "Session compromised; all sessions revoked".to_string(),
        ));
    }

    if expires_at <= now_ms {
        return Err(AppError::Unauthorized("Refresh token expired".to_string()));
    }

    let revoke_upd = sqlx::query(
        "UPDATE sessions SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL",
    )
    .bind(&session_id)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    if revoke_upd.rows_affected() == 0 {
        tracing::warn!(user_id = %user_id, family_id = %family_id, "Concurrent refresh race detected; revoking all sessions");
        sqlx::query("UPDATE sessions SET revoked_at = ?2 WHERE user_id = ?1 AND revoked_at IS NULL")
            .bind(&user_id)
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Err(AppError::Unauthorized(
            "Session compromised; all sessions revoked".to_string(),
        ));
    }
    tx.commit().await?;

    if let Some(reason) = check_global_ban(
        &state.pool,
        Some(&user_id),
        stored_ext_id.as_deref(),
        Some(&ip_hash),
        hwid_hash.as_deref(),
    )
    .await?
    {
        return Err(AppError::Forbidden(format!("Account banned: {reason}")));
    }

    let outcome = record_telemetry_and_check_anomalies(
        &state.pool,
        &user_id,
        TelemetryInput {
            ip_hash: Some(&ip_hash),
            ip_prefix: Some(&ip_prefix),
            geo,
            hwid_hash: hwid_hash.as_deref(),
            log_external_user_id: None,
            log_external_username: None,
        },
    )
    .await?;
    if outcome.alerts_changed {
        state.emit_admin_event(AdminLiveEvent::AlertsChanged);
    }

    let auth = create_session_and_tokens(&state, &user_id, Some(family_id)).await?;
    Ok(Json(auth))
}

pub async fn logout_all(
    State(state): State<AppState>,
    auth_user: AuthUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    sqlx::query("UPDATE sessions SET revoked_at = ?2 WHERE user_id = ?1 AND revoked_at IS NULL")
        .bind(&auth_user.user_id)
        .bind(now_ms)
        .execute(&state.pool)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn me(
    State(state): State<AppState>,
    auth_user: AuthUser,
) -> Result<Json<UserSummary>, AppError> {
    let summary = fetch_user_summary(&state.pool, &state.config, &auth_user.user_id, None)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;
    Ok(Json(summary))
}

async fn create_session_and_tokens(
    state: &AppState,
    user_id: &str,
    existing_family: Option<String>,
) -> Result<AuthResponse, AppError> {
    let session_id = Uuid::new_v4().to_string();
    let family_id = existing_family.unwrap_or_else(|| Uuid::new_v4().to_string());
    let refresh_token = generate_refresh_token();
    let refresh_hash = hash_token(&refresh_token);

    let now_ms = chrono::Utc::now().timestamp_millis();
    let expires_at = now_ms + (state.config.refresh_token_ttl_days * 24 * 60 * 60 * 1000);

    sqlx::query(
        "INSERT INTO sessions (id, user_id, family_id, refresh_token_hash, expires_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(&session_id)
    .bind(user_id)
    .bind(&family_id)
    .bind(&refresh_hash)
    .bind(expires_at)
    .bind(now_ms)
    .execute(&state.pool)
    .await?;

    let access_token = issue_access_token(
        user_id,
        &state.config.jwt_secret,
        state.config.access_token_ttl_secs,
    )?;

    let (user, is_admin) = fetch_user_summary_with_admin(&state.pool, &state.config, user_id, None)
        .await?
        .ok_or_else(|| AppError::Internal("User disappeared after auth".to_string()))?;

    Ok(AuthResponse {
        access_token,
        refresh_token,
        expires_in_secs: state.config.access_token_ttl_secs,
        user,
        is_admin,
    })
}
