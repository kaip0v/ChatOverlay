use crate::config::AppConfig;
use crate::error::AppError;
use crate::state::OnlinePresenceSets;
use chatoverlay_shared::{
    sanitize_custom_tag, sanitize_display_name, sanitize_group_title, validate_badge_id,
    validate_nick_color, validate_username, AdminAnnouncementRequest, AdminAnnouncementView,
    AdminCustomTagsRequest, AdminDeviceRecord, AdminPlayerDiagnosticView, AdminReportView,
    AdminSecurityAlertView, AdminUserDetailView, AdminUserLookupItem, AdminUsersPage,
    AdminWebAccountDetail, AdminWebAccountItem, AdminWebAccountLinkedProfile,
    AdminWebAccountManualRequest, AdminWebAccountsPage, AdminWebCabinetInfo,
    AdminWebCabinetProfile, AnnouncementKind, ChatMessage, DmThreadSummary, GroupInviteInfo,
    GroupMemberInfo, GroupSummary, MessageKind, ReportContextLine, UserSummary,
    MAX_GROUP_MEMBERS, MAX_GROUPS_PER_USER,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;
use uuid::Uuid;

pub async fn init_pool(database_url: &str) -> Result<SqlitePool, sqlx::Error> {
    if let Some(file_path) = database_url.strip_prefix("sqlite://") {
        if let Some(parent) = Path::new(file_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
    }

    let options = SqliteConnectOptions::from_str(database_url)?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_secs(15))
        .pragma("wal_autocheckpoint", "1000")
        .pragma("cache_size", "-4000");

    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

fn normalize_verified_note(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty()
        || s.eq_ignore_ascii_case("admin-panel")
        || s.eq_ignore_ascii_case("mod-console")
    {
        return None;
    }
    let clean: String = s
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .take(96)
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub async fn fetch_user_badges_by_ext_id(
    pool: &SqlitePool,
    external_user_id: Option<&str>,
) -> Result<Vec<String>, AppError> {
    let mut badges = Vec::new();
    if let Some(ext_id) = external_user_id.map(str::trim).filter(|s| !s.is_empty()) {
        let rows = sqlx::query(
            "SELECT badge_id FROM user_badges WHERE external_user_id = ?1 ORDER BY created_at ASC",
        )
        .bind(ext_id)
        .fetch_all(pool)
        .await?;
        for r in rows {
            let b: String = r.try_get("badge_id")?;
            if b != "verified" && !badges.iter().any(|existing| existing == &b) {
                badges.push(b);
            }
        }
    }
    Ok(badges)
}

pub async fn fetch_user_summary_with_admin(
    pool: &SqlitePool,
    config: &AppConfig,
    user_id: &str,
    channel_server_id: Option<&str>,
) -> Result<Option<(UserSummary, bool)>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT
            u.id,
            u.username,
            u.display_name,
            u.password_hash,
            u.is_admin,
            u.hide_verification,
            u.active_badge,
            u.role_name AS global_role_name,
            u.role_color AS global_role_color,
            u.log_external_user_id,
            u.log_external_username,
            u.custom_prefix,
            u.custom_prefix_color,
            u.custom_nick,
            u.custom_suffix,
            u.custom_suffix_color,
            el.external_user_id AS verified_external_user_id,
            el.external_username AS verified_external_username,
            m.role_name AS server_role_name,
            m.role_color AS server_role_color
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        LEFT JOIN memberships m ON m.user_id = u.id AND m.server_id = ?2
        WHERE u.id = ?1
        "#,
    )
    .bind(user_id)
    .bind(channel_server_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let username: String = row.try_get("username")?;
    let password_hash: String = row.try_get("password_hash")?;
    let is_admin_flag: i64 = row.try_get("is_admin")?;
    let is_admin = is_admin_flag != 0 || (password_hash != "!auto" && config.is_admin_username(&username));
    let hide_verification_flag: i64 = row.try_get("hide_verification")?;
    let hide_verification = hide_verification_flag != 0;

    let verified_ext_id: Option<String> = row.try_get("verified_external_user_id")?;
    let verified_ext_name: Option<String> = row.try_get("verified_external_username")?;
    let log_ext_id: Option<String> = row.try_get("log_external_user_id")?;
    let log_ext_name: Option<String> = row.try_get("log_external_username")?;
    let raw_active_badge: Option<String> = row.try_get("active_badge")?;

    let server_role_name: Option<String> = row.try_get("server_role_name")?;
    let global_role_name: Option<String> = row.try_get("global_role_name")?;
    let server_role_color: Option<String> = row.try_get("server_role_color")?;
    let global_role_color: Option<String> = row.try_get("global_role_color")?;

    let uid: String = row.try_get("id")?;
    let effective_ext_id = verified_ext_id.clone().or(log_ext_id);
    let web_row = sqlx::query(
        r#"
        SELECT COALESCE(MAX(wa.can_hide_server), 0) AS can_hide, COUNT(*) AS cnt
        FROM web_account_links wal
        JOIN web_accounts wa ON wa.id = wal.web_account_id
        WHERE wal.user_id = ?1 OR (?2 IS NOT NULL AND wal.roblox_user_id = ?2)
        "#,
    )
    .bind(&uid)
    .bind(verified_ext_id.as_deref())
    .fetch_one(pool)
    .await?;
    let web_linked = web_row.try_get::<i64, _>("cnt").unwrap_or(0) > 0;
    let can_hide_server = web_row.try_get::<i64, _>("can_hide").unwrap_or(0) != 0;

    let trusted_for_perks = verified_ext_id.is_some() || web_linked;
    let verif_row = if trusted_for_perks {
        if let Some(ref ext) = effective_ext_id {
            sqlx::query("SELECT note FROM verified_external_ids WHERE external_user_id = ?1 LIMIT 1")
                .bind(ext)
                .fetch_optional(pool)
                .await?
        } else {
            None
        }
    } else {
        None
    };
    let admin_verified = verif_row.is_some();
    let verified = verified_ext_name.is_some() || admin_verified;
    let verified_note = if verified {
        verif_row
            .and_then(|r| r.try_get::<Option<String>, _>("note").ok().flatten())
            .and_then(|n| normalize_verified_note(Some(&n)))
    } else {
        None
    };
    let badges = if trusted_for_perks {
        fetch_user_badges_by_ext_id(pool, effective_ext_id.as_deref()).await?
    } else {
        Vec::new()
    };

    let active_badge = match raw_active_badge.as_deref() {
        Some("") => None,
        Some(chosen) if badges.iter().any(|b| b == chosen) => Some(chosen.to_string()),
        _ => badges.first().cloned(),
    };

    Ok(Some((
        UserSummary {
            id: uid,
            username,
            display_name: row.try_get("display_name")?,
            verified,
            hide_verification,
            active_badge,
            badges,
            role_color: server_role_color.or(global_role_color),
            role_name: server_role_name.or(global_role_name),
            external_user_id: effective_ext_id,
            external_username: verified_ext_name.or(log_ext_name),
            custom_prefix: row.try_get("custom_prefix")?,
            custom_prefix_color: row.try_get("custom_prefix_color")?,
            custom_nick: row.try_get("custom_nick")?,
            custom_suffix: row.try_get("custom_suffix")?,
            custom_suffix_color: row.try_get("custom_suffix_color")?,
            verified_note,
            web_linked,
            can_hide_server,
            from_web: false,
        },
        is_admin,
    )))
}

pub async fn fetch_user_summary(
    pool: &SqlitePool,
    config: &AppConfig,
    user_id: &str,
    channel_server_id: Option<&str>,
) -> Result<Option<UserSummary>, AppError> {
    Ok(
        fetch_user_summary_with_admin(pool, config, user_id, channel_server_id)
            .await?
            .map(|(u, _)| u),
    )
}

/// Fetches public `UserSummary` records (full badge inventory stripped) for a room's online members.
pub async fn fetch_public_user_summaries(
    pool: &SqlitePool,
    config: &AppConfig,
    user_ids: &[String],
    channel_server_id: Option<&str>,
) -> Result<Vec<UserSummary>, AppError> {
    let mut seen = std::collections::HashSet::with_capacity(user_ids.len());
    let mut out = Vec::with_capacity(user_ids.len());
    for uid in user_ids {
        if !seen.insert(uid.clone()) {
            continue;
        }
        if let Some(mut summary) = fetch_user_summary(pool, config, uid, channel_server_id).await? {
            summary.badges.clear();
            summary.can_hide_server = false;
            out.push(summary);
        }
    }
    Ok(out)
}

fn announcement_kind_to_str(kind: AnnouncementKind) -> &'static str {
    match kind {
        AnnouncementKind::Ad => "ad",
        AnnouncementKind::AdminNotice => "admin_notice",
    }
}

fn str_to_announcement_kind(raw: &str) -> AnnouncementKind {
    match raw {
        "admin_notice" => AnnouncementKind::AdminNotice,
        _ => AnnouncementKind::Ad,
    }
}

pub async fn create_chat_announcement(
    pool: &SqlitePool,
    req: &AdminAnnouncementRequest,
    created_by: &str,
) -> Result<AdminAnnouncementView, AppError> {
    let title: String = req.title.trim().chars().take(120).collect();
    if title.is_empty() {
        return Err(AppError::BadRequest("Заголовок не может быть пустым".to_string()));
    }
    let subtitle: String = req.subtitle.trim().chars().take(240).collect();
    let url = req
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| -> Result<String, AppError> {
            if !(s.starts_with("https://") || s.starts_with("http://")) || s.len() > 256 {
                return Err(AppError::BadRequest(
                    "Ссылка должна начинаться с https:// или http://".to_string(),
                ));
            }
            Ok(s.to_string())
        })
        .transpose()?;
    let every_n = req.every_n_messages.unwrap_or(45).clamp(0, 5000);
    let id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();

    sqlx::query(
        r#"
        INSERT INTO chat_announcements (
            id, kind, title, subtitle, url, every_n_messages, enabled, created_at, created_by
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)
        "#,
    )
    .bind(&id)
    .bind(announcement_kind_to_str(req.kind))
    .bind(&title)
    .bind(&subtitle)
    .bind(url.as_deref())
    .bind(every_n)
    .bind(now_ms)
    .bind(created_by)
    .execute(pool)
    .await?;

    Ok(AdminAnnouncementView {
        id,
        kind: req.kind,
        title,
        subtitle,
        url,
        every_n_messages: every_n,
        enabled: true,
        created_at: now_ms,
        created_by: created_by.to_string(),
    })
}

pub async fn list_chat_announcements(
    pool: &SqlitePool,
) -> Result<Vec<AdminAnnouncementView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT id, kind, title, subtitle, url, every_n_messages, enabled, created_at, created_by
        FROM chat_announcements
        ORDER BY created_at DESC
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let kind_str: String = r.try_get("kind")?;
        let enabled_i: i64 = r.try_get("enabled")?;
        out.push(AdminAnnouncementView {
            id: r.try_get("id")?,
            kind: str_to_announcement_kind(&kind_str),
            title: r.try_get("title")?,
            subtitle: r.try_get("subtitle")?,
            url: r.try_get("url")?,
            every_n_messages: r.try_get("every_n_messages")?,
            enabled: enabled_i != 0,
            created_at: r.try_get("created_at")?,
            created_by: r.try_get("created_by")?,
        });
    }
    Ok(out)
}

pub async fn get_chat_announcement_by_id(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<AdminAnnouncementView>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT id, kind, title, subtitle, url, every_n_messages, enabled, created_at, created_by
        FROM chat_announcements
        WHERE id = ?1
        LIMIT 1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };
    let kind_str: String = r.try_get("kind")?;
    let enabled_i: i64 = r.try_get("enabled")?;
    Ok(Some(AdminAnnouncementView {
        id: r.try_get("id")?,
        kind: str_to_announcement_kind(&kind_str),
        title: r.try_get("title")?,
        subtitle: r.try_get("subtitle")?,
        url: r.try_get("url")?,
        every_n_messages: r.try_get("every_n_messages")?,
        enabled: enabled_i != 0,
        created_at: r.try_get("created_at")?,
        created_by: r.try_get("created_by")?,
    }))
}

pub async fn toggle_chat_announcement(
    pool: &SqlitePool,
    id: &str,
) -> Result<bool, AppError> {
    let row = sqlx::query("SELECT enabled FROM chat_announcements WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Объявление не найдено".to_string()))?;
    let prev: i64 = row.try_get("enabled")?;
    let next = if prev == 0 { 1_i64 } else { 0_i64 };
    sqlx::query("UPDATE chat_announcements SET enabled = ?2 WHERE id = ?1")
        .bind(id)
        .bind(next)
        .execute(pool)
        .await?;
    Ok(next != 0)
}

pub async fn delete_chat_announcement(pool: &SqlitePool, id: &str) -> Result<(), AppError> {
    let res = sqlx::query("DELETE FROM chat_announcements WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("Объявление не найдено".to_string()));
    }
    Ok(())
}

pub struct TelemetryInput<'a> {
    pub ip_hash: Option<&'a str>,
    pub ip_prefix: Option<&'a str>,
    pub geo: Option<(f64, f64)>,
    pub hwid_hash: Option<&'a str>,
    pub log_external_user_id: Option<&'a str>,
    pub log_external_username: Option<&'a str>,
}

pub struct TelemetryOutcome {
    pub allowed_ext_id: Option<String>,
    pub spoof_blocked: bool,
    pub alerts_changed: bool,
}

fn short_hash(s: &str) -> String {
    let clean = s.strip_prefix("ip:").unwrap_or(s);
    clean.chars().take(12).collect()
}

#[cfg(test)]
pub async fn record_user_telemetry(
    pool: &SqlitePool,
    user_id: &str,
    ip_hash: Option<&str>,
    hwid_hash: Option<&str>,
    log_external_user_id: Option<&str>,
    log_external_username: Option<&str>,
) -> Result<(), AppError> {
    let _ = record_telemetry_and_check_anomalies(
        pool,
        user_id,
        TelemetryInput {
            ip_hash,
            ip_prefix: None,
            geo: None,
            hwid_hash,
            log_external_user_id,
            log_external_username,
        },
    )
    .await?;
    Ok(())
}

/// Checks whether an external Roblox ID is already verified to a *different* account,
/// records IP/HWID telemetry, and creates deduplicated security alerts (without auto-banning)
/// when HWID, distant IP (>50 km / new subnet), or multi-account collisions are detected.
pub async fn record_telemetry_and_check_anomalies(
    pool: &SqlitePool,
    user_id: &str,
    input: TelemetryInput<'_>,
) -> Result<TelemetryOutcome, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();

    let user_row = sqlx::query(
        r#"
        SELECT u.username, u.display_name, u.last_ip_hash, u.last_hwid_hash,
               u.log_external_user_id, el.external_user_id AS verified_ext_id
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id = ?1
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    let Some(u_row) = user_row else {
        return Ok(TelemetryOutcome {
            allowed_ext_id: None,
            spoof_blocked: false,
            alerts_changed: false,
        });
    };

    let username: String = u_row.try_get("username")?;
    let display_name: String = u_row.try_get("display_name")?;
    let _prev_ip: Option<String> = u_row.try_get("last_ip_hash")?;
    let prev_hwid: Option<String> = u_row.try_get("last_hwid_hash")?;
    let existing_log_ext: Option<String> = u_row.try_get("log_external_user_id")?;
    let verified_ext_id: Option<String> = u_row.try_get("verified_ext_id")?;

    // Anti-spoof guard: never allow claiming an external_user_id verified to another user,
    // and never overwrite a verified user's or bound auto-account's external_user_id with a different account!
    let mut spoof_blocked = false;
    let mut alerts_changed = false;
    let mut allowed_ext_id = input.log_external_user_id.map(str::to_string);
    let mut allowed_ext_name = input.log_external_username.map(str::to_string);

    if let Some(ext_id) = allowed_ext_id.clone() {
        let foreign_owner = sqlx::query_scalar::<_, String>(
            r#"
            SELECT owner_uid FROM (
                SELECT user_id AS owner_uid FROM external_links WHERE external_user_id = ?1 AND user_id != ?2
                UNION ALL
                SELECT user_id AS owner_uid FROM web_account_links WHERE roblox_user_id = ?1 AND user_id != ?2
            ) LIMIT 1
            "#,
        )
        .bind(&ext_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await?;

        let preverified_only = if foreign_owner.is_none() && verified_ext_id.as_deref() != Some(ext_id.as_str()) {
            sqlx::query("SELECT 1 FROM verified_external_ids WHERE external_user_id = ?1 LIMIT 1")
                .bind(&ext_id)
                .fetch_optional(pool)
                .await?
                .is_some()
        } else {
            false
        };

        if foreign_owner.is_some() || preverified_only {
            let related = foreign_owner.clone().into_iter().collect::<Vec<_>>();
            spoof_blocked = true;
            allowed_ext_id = None;
            allowed_ext_name = None;
            alerts_changed |= insert_security_alert_dedup(
                pool,
                user_id,
                &username,
                &display_name,
                Some(&ext_id),
                "verified_claim_attempt",
                foreign_owner.as_deref(),
                Some(&ext_id),
                input.hwid_hash,
                input.ip_hash,
                input.ip_prefix,
                input.geo,
                None,
                &format!("Попытка подмены защищённого Roblox ID {ext_id}"),
                &related,
                now_ms,
            )
            .await?;
        } else {
            let bound_id = verified_ext_id.as_deref().or(existing_log_ext.as_deref());
            if let Some(existing_id) = bound_id {
                if existing_id != ext_id.as_str() {
                    // Account already bound to a different Roblox ID; do not pollute its log_external_* fields.
                    allowed_ext_id = None;
                    allowed_ext_name = None;
                }
            }
        }
    }

    let effective_ext_id = verified_ext_id.or(allowed_ext_id.clone()).or(existing_log_ext);

    sqlx::query(
        r#"
        UPDATE users SET
            last_ip_hash = COALESCE(?2, last_ip_hash),
            last_hwid_hash = COALESCE(?3, last_hwid_hash),
            log_external_user_id = COALESCE(?4, log_external_user_id),
            log_external_username = COALESCE(?5, log_external_username),
            last_ip_prefix = COALESCE(?6, last_ip_prefix),
            last_lat = COALESCE(?7, last_lat),
            last_lon = COALESCE(?8, last_lon),
            last_seen_at = ?9
        WHERE id = ?1
        "#,
    )
    .bind(user_id)
    .bind(input.ip_hash)
    .bind(input.hwid_hash)
    .bind(allowed_ext_id.as_deref())
    .bind(allowed_ext_name.as_deref())
    .bind(input.ip_prefix)
    .bind(input.geo.map(|g| g.0))
    .bind(input.geo.map(|g| g.1))
    .bind(now_ms)
    .execute(pool)
    .await?;

    // Upgrade placeholder `player_*` usernames once the real Roblox Username is known
    if username.starts_with("player_") {
        if let Some(ref ext_name) = allowed_ext_name {
            if validate_username(ext_name) {
                let _ = upgrade_player_username(pool, user_id, ext_name).await;
            }
        }
    }

    // Check HWID against approved_devices
    if let Some(hwid) = input.hwid_hash {
        let approved_hwids = sqlx::query(
            "SELECT id, value_hash FROM approved_devices WHERE user_id = ?1 AND kind = 'hwid'",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await?;

        if approved_hwids.is_empty() {
            upsert_approved_device(pool, user_id, "hwid", hwid, None, None, "initial", now_ms)
                .await?;
        } else if approved_hwids
            .iter()
            .any(|r| r.try_get::<String, _>("value_hash").ok().as_deref() == Some(hwid))
        {
            let _ = sqlx::query(
                "UPDATE approved_devices SET last_seen_at = ?3 WHERE user_id = ?1 AND kind = 'hwid' AND value_hash = ?2",
            )
            .bind(user_id)
            .bind(hwid)
            .bind(now_ms)
            .execute(pool)
            .await;
        } else {
            let related = find_related_accounts(pool, user_id, Some(hwid), None).await?;
            let old_short = prev_hwid.as_deref().map(short_hash);
            let new_short = short_hash(hwid);
            alerts_changed |= insert_security_alert_dedup(
                pool,
                user_id,
                &username,
                &display_name,
                effective_ext_id.as_deref(),
                "hwid_change",
                old_short.as_deref(),
                Some(&new_short),
                Some(hwid),
                input.ip_hash,
                input.ip_prefix,
                input.geo,
                None,
                &format!(
                    "Смена диска/HWID: {} -> {}",
                    old_short.as_deref().unwrap_or("—"),
                    new_short
                ),
                &related,
                now_ms,
            )
            .await?;
        }
    }

    // Record IP quietly without raising IP-change approval alerts (dynamic ISP IPs caused false positives).
    if let Some(ip_h) = input.ip_hash {
        let _ = upsert_approved_device(
            pool,
            user_id,
            "ip",
            ip_h,
            input.ip_prefix,
            input.geo,
            "auto",
            now_ms,
        )
        .await;
    }

    // Multi-account detection: other accounts sharing the same hardware/disk HWID
    let related = find_related_accounts(pool, user_id, input.hwid_hash, None).await?;
    if !related.is_empty() {
        alerts_changed |= insert_security_alert_dedup(
            pool,
            user_id,
            &username,
            &display_name,
            effective_ext_id.as_deref(),
            "multi_account",
            None,
            None,
            input.hwid_hash,
            input.ip_hash,
            input.ip_prefix,
            input.geo,
            None,
            &format!("Общее железо/IP с другими профилями ({})", related.len()),
            &related,
            now_ms,
        )
        .await?;
    }

    Ok(TelemetryOutcome {
        allowed_ext_id,
        spoof_blocked,
        alerts_changed,
    })
}

pub async fn touch_user_last_seen(pool: &SqlitePool, user_id: &str) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let _ = sqlx::query("UPDATE users SET last_seen_at = ?2 WHERE id = ?1")
        .bind(user_id)
        .bind(now_ms)
        .execute(pool)
        .await;
}

async fn upsert_approved_device(
    pool: &SqlitePool,
    user_id: &str,
    kind: &str,
    value_hash: &str,
    hint: Option<&str>,
    geo: Option<(f64, f64)>,
    approved_by: &str,
    now_ms: i64,
) -> Result<(), AppError> {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        r#"
        INSERT INTO approved_devices (id, user_id, kind, value_hash, hint, lat, lon, approved_by, first_seen_at, last_seen_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
        ON CONFLICT(user_id, kind, value_hash) DO UPDATE SET
            last_seen_at = excluded.last_seen_at,
            hint = COALESCE(excluded.hint, approved_devices.hint),
            lat = COALESCE(excluded.lat, approved_devices.lat),
            lon = COALESCE(excluded.lon, approved_devices.lon)
        "#,
    )
    .bind(&id)
    .bind(user_id)
    .bind(kind)
    .bind(value_hash)
    .bind(hint)
    .bind(geo.map(|g| g.0))
    .bind(geo.map(|g| g.1))
    .bind(approved_by)
    .bind(now_ms)
    .execute(pool)
    .await?;
    Ok(())
}

async fn find_related_accounts(
    pool: &SqlitePool,
    self_user_id: &str,
    hwid_hash: Option<&str>,
    ip_hash: Option<&str>,
) -> Result<Vec<String>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT DISTINCT u.username, u.display_name, COALESCE(el.external_user_id, u.log_external_user_id) AS ext_id
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id != ?1
          AND (
              (?2 IS NOT NULL AND (u.last_hwid_hash = ?2 OR EXISTS (
                  SELECT 1 FROM approved_devices ad WHERE ad.user_id = u.id AND ad.kind = 'hwid' AND ad.value_hash = ?2
              )))
              OR (?3 IS NOT NULL AND (u.last_ip_hash = ?3 OR EXISTS (
                  SELECT 1 FROM approved_devices ad WHERE ad.user_id = u.id AND ad.kind = 'ip' AND ad.value_hash = ?3
              )))
          )
          AND NOT EXISTS (
              SELECT 1 FROM approved_account_links al
              WHERE al.user_a = CASE WHEN ?1 < u.id THEN ?1 ELSE u.id END
                AND al.user_b = CASE WHEN ?1 < u.id THEN u.id ELSE ?1 END
                AND (?2 IS NULL OR al.hwid_hash = ?2 OR al.hwid_hash = '*')
          )
        LIMIT 10
        "#,
    )
    .bind(self_user_id)
    .bind(hwid_hash)
    .bind(ip_hash)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let uname: String = r.try_get("username")?;
        let dname: String = r.try_get("display_name")?;
        let ext: Option<String> = r.try_get("ext_id")?;
        out.push(format!(
            "{} (@{}, ID:{})",
            dname,
            uname,
            ext.as_deref().unwrap_or("—")
        ));
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn insert_security_alert_dedup(
    pool: &SqlitePool,
    user_id: &str,
    username: &str,
    display_name: &str,
    external_user_id: Option<&str>,
    alert_type: &str,
    old_value: Option<&str>,
    new_value: Option<&str>,
    new_hwid_hash: Option<&str>,
    new_ip_hash: Option<&str>,
    new_hint: Option<&str>,
    geo: Option<(f64, f64)>,
    distance_km: Option<f64>,
    details: &str,
    related_accounts: &[String],
    now_ms: i64,
) -> Result<bool, AppError> {
    let related_json =
        serde_json::to_string(related_accounts).unwrap_or_else(|_| "[]".to_string());

    if alert_type == "multi_account" {
        if let Some(row) = sqlx::query(
            r#"
            SELECT id FROM security_alerts
            WHERE user_id = ?1
              AND alert_type = 'multi_account'
              AND status = 'open'
            LIMIT 1
            "#,
        )
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        {
            let existing_id: String = row.try_get("id")?;
            sqlx::query(
                r#"
                UPDATE security_alerts
                SET details = ?2, related_accounts_json = ?3, created_at = ?4
                WHERE id = ?1
                "#,
            )
            .bind(&existing_id)
            .bind(details)
            .bind(&related_json)
            .bind(now_ms)
            .execute(pool)
            .await?;
            return Ok(true);
        }
    }

    let existing = sqlx::query(
        r#"
        SELECT id FROM security_alerts
        WHERE user_id = ?1
          AND alert_type = ?2
          AND status = 'open'
          AND COALESCE(new_value, '') = COALESCE(?3, '')
        LIMIT 1
        "#,
    )
    .bind(user_id)
    .bind(alert_type)
    .bind(new_value)
    .fetch_optional(pool)
    .await?;

    if existing.is_some() {
        return Ok(false);
    }

    let id = Uuid::new_v4().to_string();

    sqlx::query(
        r#"
        INSERT INTO security_alerts (
            id, user_id, username, display_name, external_user_id,
            alert_type, old_value, new_value, new_hwid_hash, new_ip_hash,
            new_hint, new_lat, new_lon, distance_km, details, related_accounts_json,
            status, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 'open', ?17)
        "#,
    )
    .bind(&id)
    .bind(user_id)
    .bind(username)
    .bind(display_name)
    .bind(external_user_id)
    .bind(alert_type)
    .bind(old_value)
    .bind(new_value)
    .bind(new_hwid_hash)
    .bind(new_ip_hash)
    .bind(new_hint)
    .bind(geo.map(|g| g.0))
    .bind(geo.map(|g| g.1))
    .bind(distance_km)
    .bind(details)
    .bind(&related_json)
    .bind(now_ms)
    .execute(pool)
    .await?;

    Ok(true)
}

/// Picks a unique valid username derived from `base`, appending a short suffix on collision.
pub async fn allocate_unique_username(
    pool: &SqlitePool,
    base: &str,
    short_id: &str,
    exclude_user_id: Option<&str>,
) -> Result<String, AppError> {
    let taken = sqlx::query(
        "SELECT 1 FROM users WHERE (?2 IS NULL OR id != ?2) AND LOWER(username) = LOWER(?1)",
    )
    .bind(base)
    .bind(exclude_user_id)
    .fetch_optional(pool)
    .await?
    .is_some();
    if !taken {
        return Ok(base.to_string());
    }

    let prefix19: String = base.chars().take(19).collect();
    let suffix4: String = short_id.chars().take(4).collect();
    let alt1 = format!("{prefix19}_{suffix4}");
    let alt1_taken = sqlx::query(
        "SELECT 1 FROM users WHERE (?2 IS NULL OR id != ?2) AND LOWER(username) = LOWER(?1)",
    )
    .bind(&alt1)
    .bind(exclude_user_id)
    .fetch_optional(pool)
    .await?
    .is_some();
    if !alt1_taken {
        return Ok(alt1);
    }

    let prefix14: String = base.chars().take(14).collect();
    let suffix8: String = short_id.chars().take(8).collect();
    Ok(format!("{prefix14}_{suffix8}"))
}

async fn upgrade_player_username(
    pool: &SqlitePool,
    user_id: &str,
    candidate: &str,
) -> Result<(), AppError> {
    let short_id = user_id.replace('-', "");
    let chosen = allocate_unique_username(pool, candidate, &short_id, Some(user_id)).await?;
    sqlx::query(
        r#"
        UPDATE users SET username = ?2
        WHERE id = ?1
          AND password_hash = '!auto'
          AND username LIKE 'player\_%' ESCAPE '\'
          AND NOT EXISTS (
              SELECT 1 FROM users u2 WHERE u2.id != ?1 AND LOWER(u2.username) = LOWER(?2)
          )
        "#,
    )
    .bind(user_id)
    .bind(&chosen)
    .execute(pool)
    .await?;
    Ok(())
}

pub enum VerifiedExtResolution {
    NotVerified,
    RecoveredOwner(String),
    Blocked { alerts_changed: bool },
}

/// Checks whether a verified Roblox ID already belongs to another user; recovers `!auto` accounts
/// on the owner's already-approved HWID and rejects unapproved claims without creating Guest rows.
pub async fn resolve_verified_external_claim(
    pool: &SqlitePool,
    ext_id: &str,
    hwid_hash: Option<&str>,
    ip_hash: Option<&str>,
    ip_prefix: Option<&str>,
    geo: Option<(f64, f64)>,
) -> Result<VerifiedExtResolution, AppError> {
    let owner_row = sqlx::query(
        r#"
        SELECT u.id, u.username, u.display_name, u.password_hash
        FROM external_links el
        JOIN users u ON u.id = el.user_id
        WHERE el.external_user_id = ?1
        LIMIT 1
        "#,
    )
    .bind(ext_id)
    .fetch_optional(pool)
    .await?;

    let owner_row = if owner_row.is_some() {
        owner_row
    } else {
        sqlx::query(
            r#"
            SELECT u.id, u.username, u.display_name, u.password_hash
            FROM web_account_links wal
            JOIN users u ON u.id = wal.user_id
            WHERE wal.roblox_user_id = ?1
            LIMIT 1
            "#,
        )
        .bind(ext_id)
        .fetch_optional(pool)
        .await?
    };

    let Some(row) = owner_row else {
        let preverified = sqlx::query(
            "SELECT 1 FROM verified_external_ids WHERE external_user_id = ?1 LIMIT 1",
        )
        .bind(ext_id)
        .fetch_optional(pool)
        .await?
        .is_some();
        if preverified {
            return Ok(VerifiedExtResolution::Blocked { alerts_changed: false });
        }
        return Ok(VerifiedExtResolution::NotVerified);
    };

    let owner_uid: String = row.try_get("id")?;
    let owner_uname: String = row.try_get("username")?;
    let owner_dname: String = row.try_get("display_name")?;
    let password_hash: String = row.try_get("password_hash")?;

    if password_hash == "!auto" {
        if let Some(hw) = hwid_hash {
            let hwid_approved = sqlx::query(
                "SELECT 1 FROM approved_devices WHERE user_id = ?1 AND kind = 'hwid' AND value_hash = ?2 LIMIT 1",
            )
            .bind(&owner_uid)
            .bind(hw)
            .fetch_optional(pool)
            .await?
            .is_some();
            if hwid_approved {
                return Ok(VerifiedExtResolution::RecoveredOwner(owner_uid));
            }
        }
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    let alerts_changed = insert_security_alert_dedup(
        pool,
        &owner_uid,
        &owner_uname,
        &owner_dname,
        Some(ext_id),
        "verified_claim_attempt",
        Some(&owner_uid),
        Some(ext_id),
        hwid_hash,
        ip_hash,
        ip_prefix,
        geo,
        None,
        &format!("Отклонён автовход под чужим подтверждённым Roblox ID {ext_id}"),
        &[owner_uid.clone()],
        now_ms,
    )
    .await?;
    Ok(VerifiedExtResolution::Blocked { alerts_changed })
}

/// Recovers an existing unverified `!auto` account bound to `ext_id` when the user
/// returns from the same hardware (`hwid_hash`) after losing `device.key` or reinstalling Windows.
/// Never matches purely by IP to prevent account takeover across shared VPN/CGNAT networks.
pub async fn recover_unverified_auto_account(
    pool: &SqlitePool,
    ext_id: &str,
    hwid_hash: Option<&str>,
    _ip_hash: Option<&str>,
) -> Result<Option<String>, AppError> {
    if let Some(hw) = hwid_hash {
        if let Some(row) = sqlx::query(
            r#"
            SELECT u.id
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE u.password_hash = '!auto'
              AND el.external_user_id IS NULL
              AND u.log_external_user_id = ?1
              AND (
                  u.last_hwid_hash = ?2
                  OR EXISTS (
                      SELECT 1 FROM approved_devices ad
                      WHERE ad.user_id = u.id AND ad.kind = 'hwid' AND ad.value_hash = ?2
                  )
              )
            ORDER BY u.created_at ASC
            LIMIT 1
            "#,
        )
        .bind(ext_id)
        .bind(hw)
        .fetch_optional(pool)
        .await?
        {
            return Ok(Some(row.try_get("id")?));
        }
    }

    Ok(None)
}

/// Prevents unverified auto-accounts from impersonating admins or verified Roblox accounts.
pub async fn sanitize_unverified_display_name(
    pool: &SqlitePool,
    config: &AppConfig,
    user_id: &str,
    raw_desired: Option<&str>,
) -> Result<Option<String>, AppError> {
    let Some(clean) = raw_desired.and_then(sanitize_display_name) else {
        return Ok(None);
    };

    if config.is_admin_username(&clean) {
        let short = &user_id[..user_id.len().min(6)];
        return Ok(Some(format!("Player_{short}")));
    }

    let collision = sqlx::query(
        r#"
        SELECT u.id
        FROM external_links el
        JOIN users u ON u.id = el.user_id
        WHERE u.id != ?1
          AND (LOWER(el.external_username) = LOWER(?2) OR LOWER(u.display_name) = LOWER(?2))
        LIMIT 1
        "#,
    )
    .bind(user_id)
    .bind(&clean)
    .fetch_optional(pool)
    .await?;

    if collision.is_some() {
        let short = &user_id[..user_id.len().min(6)];
        return Ok(Some(format!("Guest_{short}")));
    }

    Ok(Some(clean))
}

/// Updates detected Roblox game identity and refreshes `display_name` for unverified auto-accounts.
pub async fn update_auto_display_name(
    pool: &SqlitePool,
    user_id: &str,
    display_name: Option<&str>,
) -> Result<(), AppError> {
    let Some(clean_dn) = display_name.and_then(sanitize_display_name) else {
        return Ok(());
    };
    sqlx::query(
        r#"
        UPDATE users
        SET display_name = ?2
        WHERE id = ?1
          AND password_hash = '!auto'
          AND NOT EXISTS (SELECT 1 FROM external_links el WHERE el.user_id = users.id)
        "#,
    )
    .bind(user_id)
    .bind(&clean_dn)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn check_global_ban(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
    ip_hash: Option<&str>,
    hwid_hash: Option<&str>,
) -> Result<Option<String>, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let row = sqlx::query(
        r#"
        SELECT reason
        FROM global_bans
        WHERE (expires_at IS NULL OR expires_at > ?1)
          AND (
              (?2 IS NOT NULL AND user_id = ?2)
              OR (?3 IS NOT NULL AND external_user_id = ?3)
              OR (?4 IS NOT NULL AND ip_hash = ?4)
              OR (?5 IS NOT NULL AND hwid_hash = ?5)
          )
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(now_ms)
    .bind(user_id)
    .bind(external_user_id)
    .bind(ip_hash)
    .bind(hwid_hash)
    .fetch_optional(pool)
    .await?;

    Ok(row.and_then(|r| r.try_get::<String, _>("reason").ok()))
}

pub async fn resolve_channel_server_id(
    pool: &SqlitePool,
    room_id: &str,
) -> Result<Option<String>, AppError> {
    let Some(channel_id) = room_id.strip_prefix("chan:") else {
        return Ok(None);
    };
    let row = sqlx::query("SELECT server_id FROM channels WHERE id = ?1")
        .bind(channel_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.and_then(|r| r.try_get::<String, _>("server_id").ok()))
}

pub async fn authorize_room_access(
    pool: &SqlitePool,
    user_id: &str,
    room_id: &str,
) -> Result<Option<String>, AppError> {
    if room_id.starts_with("inst:") || room_id.starts_with("world:") {
        return Ok(None);
    }

    if let Some(rest) = room_id.strip_prefix("dm:") {
        let mut parts = rest.split(':');
        let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(AppError::BadRequest("Invalid DM room id".to_string()));
        };
        if a == b {
            return Err(AppError::BadRequest("Cannot DM yourself".to_string()));
        }
        if user_id != a && user_id != b {
            return Err(AppError::Forbidden(
                "Not a participant of this DM".to_string(),
            ));
        }
        return Ok(None);
    }

    if let Some(group_id) = room_id.strip_prefix("group:") {
        let member = sqlx::query(
            "SELECT 1 FROM group_members WHERE group_id = ?1 AND user_id = ?2 AND status = 'accepted'",
        )
        .bind(group_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
        if member.is_none() {
            return Err(AppError::Forbidden(
                "Вы не являетесь участником этой группы".to_string(),
            ));
        }
        return Ok(None);
    }

    if let Some(server_id) = resolve_channel_server_id(pool, room_id).await? {
        let member = sqlx::query("SELECT 1 FROM memberships WHERE server_id = ?1 AND user_id = ?2")
            .bind(&server_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
        if member.is_none() {
            return Err(AppError::Forbidden(
                "You are not a member of this server".to_string(),
            ));
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        let banned = sqlx::query(
            "SELECT 1 FROM bans WHERE server_id = ?1 AND user_id = ?2 AND (expires_at IS NULL OR expires_at > ?3)",
        )
        .bind(&server_id)
        .bind(user_id)
        .bind(now_ms)
        .fetch_optional(pool)
        .await?;
        if banned.is_some() {
            return Err(AppError::Forbidden(
                "You are banned on this server".to_string(),
            ));
        }

        return Ok(Some(server_id));
    }

    Err(AppError::NotFound("Unknown room or channel".to_string()))
}

pub async fn create_report(
    pool: &SqlitePool,
    room_id: &str,
    target_msg: &ChatMessage,
    context: &[ChatMessage],
    reporter_user_id: &str,
    reporter_username: &str,
    reason: &str,
) -> Result<String, AppError> {
    let target_row = sqlx::query(
        r#"
        SELECT u.last_ip_hash, u.last_hwid_hash, u.log_external_user_id, u.log_external_username,
               el.external_user_id, el.external_username
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id = ?1
        "#,
    )
    .bind(&target_msg.author.id)
    .fetch_optional(pool)
    .await?;

    let (ip_hash, hwid_hash, ext_id, ext_name): (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = if let Some(r) = target_row {
        let v_id: Option<String> = r.try_get("external_user_id")?;
        let l_id: Option<String> = r.try_get("log_external_user_id")?;
        let v_name: Option<String> = r.try_get("external_username")?;
        let l_name: Option<String> = r.try_get("log_external_username")?;
        (
            r.try_get("last_ip_hash")?,
            r.try_get("last_hwid_hash")?,
            v_id.or(l_id),
            v_name.or(l_name),
        )
    } else {
        (
            None,
            None,
            target_msg.author.external_user_id.clone(),
            target_msg.author.external_username.clone(),
        )
    };

    let ctx_lines: Vec<ReportContextLine> = context
        .iter()
        .map(|m| ReportContextLine {
            id: m.id.clone(),
            author_username: m.author.username.clone(),
            author_display_name: m.author.display_name.clone(),
            external_user_id: m.author.external_user_id.clone(),
            text: m.text.clone(),
            created_at: m.created_at,
        })
        .collect();
    let context_json =
        serde_json::to_string(&ctx_lines).map_err(|e| AppError::Internal(e.to_string()))?;

    let report_id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();

    sqlx::query(
        r#"
        INSERT INTO reports (
            id, room_id, message_id,
            target_user_id, target_username, target_external_user_id, target_external_username,
            target_ip_hash, target_hwid_hash,
            reporter_user_id, reporter_username,
            reason, message_text, context_json, status, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'open', ?15)
        "#,
    )
    .bind(&report_id)
    .bind(room_id)
    .bind(&target_msg.id)
    .bind(&target_msg.author.id)
    .bind(&target_msg.author.username)
    .bind(&ext_id)
    .bind(&ext_name)
    .bind(&ip_hash)
    .bind(&hwid_hash)
    .bind(reporter_user_id)
    .bind(reporter_username)
    .bind(reason)
    .bind(&target_msg.text)
    .bind(&context_json)
    .bind(now_ms)
    .execute(pool)
    .await?;

    Ok(report_id)
}

pub async fn list_open_reports(pool: &SqlitePool) -> Result<Vec<AdminReportView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT id, room_id, message_id, target_user_id, target_username,
               target_external_user_id, target_external_username,
               reporter_username, reason, message_text, context_json, status, created_at
        FROM reports
        WHERE status = 'open'
        ORDER BY created_at DESC
        LIMIT 50
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let context_json: String = r.try_get("context_json")?;
        let context: Vec<ReportContextLine> =
            serde_json::from_str(&context_json).unwrap_or_default();
        out.push(AdminReportView {
            id: r.try_get("id")?,
            room_id: r.try_get("room_id")?,
            message_id: r.try_get("message_id")?,
            target_user_id: r.try_get("target_user_id")?,
            target_username: r.try_get("target_username")?,
            target_external_user_id: r.try_get("target_external_user_id")?,
            target_external_username: r.try_get("target_external_username")?,
            reporter_username: r.try_get("reporter_username")?,
            reason: r.try_get("reason")?,
            message_text: r.try_get("message_text")?,
            context,
            status: r.try_get("status")?,
            created_at: r.try_get("created_at")?,
        });
    }
    Ok(out)
}

fn message_kind_to_str(kind: MessageKind) -> &'static str {
    match kind {
        MessageKind::Normal => "normal",
        MessageKind::RpAction => "rp_action",
        MessageKind::Ooc => "ooc",
        MessageKind::System => "system",
    }
}

fn str_to_message_kind(raw: &str) -> MessageKind {
    match raw {
        "rp_action" => MessageKind::RpAction,
        "ooc" => MessageKind::Ooc,
        "system" => MessageKind::System,
        _ => MessageKind::Normal,
    }
}

fn fallback_user_summary(user_id: &str, username: &str, display_name: &str, ext_id: Option<String>) -> UserSummary {
    UserSummary {
        id: user_id.to_string(),
        username: username.to_string(),
        display_name: display_name.to_string(),
        verified: false,
        hide_verification: false,
        active_badge: None,
        badges: Vec::new(),
        role_color: None,
        role_name: None,
        external_user_id: ext_id,
        external_username: None,
        custom_prefix: None,
        custom_prefix_color: None,
        custom_nick: None,
        custom_suffix: None,
        custom_suffix_color: None,
        verified_note: None,
        web_linked: false,
        can_hide_server: false,
        from_web: false,
    }
}

async fn hydrate_message_rows(
    pool: &SqlitePool,
    config: &AppConfig,
    rows: Vec<sqlx::sqlite::SqliteRow>,
    channel_server_id: Option<&str>,
) -> Result<Vec<ChatMessage>, AppError> {
    let mut user_ids = Vec::new();
    let mut seen_uids = HashSet::new();
    for r in &rows {
        let uid: String = r.try_get("user_id")?;
        if seen_uids.insert(uid.clone()) {
            user_ids.push(uid);
        }
    }
    let summaries = fetch_public_user_summaries(pool, config, &user_ids, channel_server_id).await?;
    let summary_map: HashMap<String, UserSummary> =
        summaries.into_iter().map(|u| (u.id.clone(), u)).collect();

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let id: String = r.try_get("id")?;
        let room_id: String = r.try_get("room_id")?;
        let user_id: String = r.try_get("user_id")?;
        let kind_str: String = r.try_get("kind")?;
        let text: String = r.try_get("text")?;
        let created_at: i64 = r.try_get("created_at")?;
        let author_json: String = r.try_get("author_json").unwrap_or_default();
        let from_web_flag: i64 = r.try_get("from_web").unwrap_or(0);

        let author = if let Some(u) = summary_map.get(&user_id) {
            u.clone()
        } else if let Ok(parsed) = serde_json::from_str::<UserSummary>(&author_json) {
            parsed
        } else {
            fallback_user_summary(&user_id, "unknown", "Unknown", None)
        };

        out.push(ChatMessage {
            id,
            room_id,
            author,
            text,
            kind: str_to_message_kind(&kind_str),
            created_at,
            from_web: from_web_flag != 0,
        });
    }
    Ok(out)
}

pub async fn insert_chat_message(
    pool: &SqlitePool,
    version_tag: &str,
    msg: &ChatMessage,
) -> Result<(), AppError> {
    let author_json =
        serde_json::to_string(&msg.author).map_err(|e| AppError::Internal(e.to_string()))?;
    sqlx::query(
        r#"
        INSERT OR IGNORE INTO messages (id, room_id, user_id, kind, text, created_at, version_tag, author_json, from_web)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )
    .bind(&msg.id)
    .bind(&msg.room_id)
    .bind(&msg.author.id)
    .bind(message_kind_to_str(msg.kind))
    .bind(&msg.text)
    .bind(msg.created_at)
    .bind(version_tag)
    .bind(&author_json)
    .bind(if msg.from_web { 1_i64 } else { 0_i64 })
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn insert_chat_messages_batch(
    pool: &SqlitePool,
    batch: &[(String, ChatMessage)],
) -> Result<(), AppError> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for (version_tag, msg) in batch {
        let author_json =
            serde_json::to_string(&msg.author).map_err(|e| AppError::Internal(e.to_string()))?;
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO messages (id, room_id, user_id, kind, text, created_at, version_tag, author_json, from_web)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            "#,
        )
        .bind(&msg.id)
        .bind(&msg.room_id)
        .bind(&msg.author.id)
        .bind(message_kind_to_str(msg.kind))
        .bind(&msg.text)
        .bind(msg.created_at)
        .bind(version_tag)
        .bind(&author_json)
        .bind(if msg.from_web { 1_i64 } else { 0_i64 })
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LoggedRoomSummary {
    pub version_tag: String,
    pub room_id: String,
    pub last_message_at: i64,
    pub message_count: i64,
}

#[allow(dead_code)]
pub async fn list_recent_logged_rooms(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<LoggedRoomSummary>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT version_tag, room_id, MAX(created_at) AS last_at, COUNT(*) AS cnt
        FROM messages
        GROUP BY version_tag, room_id
        ORDER BY last_at DESC
        LIMIT ?1
        "#,
    )
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(LoggedRoomSummary {
            version_tag: r.try_get("version_tag")?,
            room_id: r.try_get("room_id")?,
            last_message_at: r.try_get("last_at")?,
            message_count: r.try_get("cnt")?,
        });
    }
    Ok(out)
}

pub async fn fetch_web_admin_sender(
    pool: &SqlitePool,
    config: &AppConfig,
) -> Result<UserSummary, AppError> {
    let row = sqlx::query(
        r#"
        SELECT u.id
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE LOWER(u.username) = 'kaip0v'
           OR LOWER(el.external_username) = 'kaip0v'
           OR LOWER(u.log_external_username) = 'kaip0v'
           OR LOWER(u.display_name) = 'kaip0v'
        ORDER BY u.is_admin DESC, u.last_seen_at DESC
        LIMIT 1
        "#,
    )
    .fetch_optional(pool)
    .await?;

    if let Some(r) = row {
        let uid: String = r.try_get("id")?;
        if let Some((mut summary, _)) = fetch_user_summary_with_admin(pool, config, &uid, None).await? {
            summary.badges.clear();
            return Ok(summary);
        }
    }

    if let Some(admin_row) = sqlx::query(
        "SELECT id FROM users WHERE is_admin != 0 ORDER BY last_seen_at DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await?
    {
        let uid: String = admin_row.try_get("id")?;
        if let Some((mut summary, _)) = fetch_user_summary_with_admin(pool, config, &uid, None).await? {
            summary.badges.clear();
            return Ok(summary);
        }
    }

    Ok(UserSummary {
        id: "web-kaip0v".to_string(),
        username: "kaip0v".to_string(),
        display_name: "kaip0v".to_string(),
        verified: true,
        hide_verification: false,
        active_badge: Some("developer".to_string()),
        badges: Vec::new(),
        role_color: None,
        role_name: Some("Admin".to_string()),
        external_user_id: None,
        external_username: Some("kaip0v".to_string()),
        custom_prefix: None,
        custom_prefix_color: None,
        custom_nick: None,
        custom_suffix: None,
        custom_suffix_color: None,
        verified_note: None,
        web_linked: false,
        can_hide_server: false,
        from_web: false,
    })
}

pub async fn load_recent_room_messages(
    pool: &SqlitePool,
    config: &AppConfig,
    version_tag: &str,
    room_id: &str,
    limit: usize,
) -> Result<Vec<ChatMessage>, AppError> {
    let mut rows = sqlx::query(
        r#"
        SELECT id, room_id, user_id, kind, text, created_at, author_json, from_web
        FROM messages
        WHERE version_tag = ?1 AND room_id = ?2
        ORDER BY created_at DESC, rowid DESC
        LIMIT ?3
        "#,
    )
    .bind(version_tag)
    .bind(room_id)
    .bind(limit.max(1) as i64)
    .fetch_all(pool)
    .await?;

    rows.reverse();
    hydrate_message_rows(pool, config, rows, None).await
}

pub async fn snapshot_report_context_from_db(
    pool: &SqlitePool,
    config: &AppConfig,
    version_tag: &str,
    room_id: &str,
    message_id: &str,
) -> Result<Option<(ChatMessage, Vec<ChatMessage>)>, AppError> {
    let Some(target_row) = sqlx::query(
        r#"
        SELECT rowid AS rid, created_at
        FROM messages
        WHERE id = ?1 AND room_id = ?2 AND version_tag = ?3
        "#,
    )
    .bind(message_id)
    .bind(room_id)
    .bind(version_tag)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let target_created: i64 = target_row.try_get("created_at")?;
    let target_rid: i64 = target_row.try_get("rid")?;

    let mut before_rows = sqlx::query(
        r#"
        SELECT id, room_id, user_id, kind, text, created_at, author_json, from_web
        FROM messages
        WHERE version_tag = ?1 AND room_id = ?2
          AND (created_at < ?3 OR (created_at = ?3 AND rowid <= ?4))
        ORDER BY created_at DESC, rowid DESC
        LIMIT 6
        "#,
    )
    .bind(version_tag)
    .bind(room_id)
    .bind(target_created)
    .bind(target_rid)
    .fetch_all(pool)
    .await?;
    before_rows.reverse();

    let after_rows = sqlx::query(
        r#"
        SELECT id, room_id, user_id, kind, text, created_at, author_json, from_web
        FROM messages
        WHERE version_tag = ?1 AND room_id = ?2
          AND (created_at > ?3 OR (created_at = ?3 AND rowid > ?4))
        ORDER BY created_at ASC, rowid ASC
        LIMIT 5
        "#,
    )
    .bind(version_tag)
    .bind(room_id)
    .bind(target_created)
    .bind(target_rid)
    .fetch_all(pool)
    .await?;

    before_rows.extend(after_rows);
    let hydrated = hydrate_message_rows(pool, config, before_rows, None).await?;
    let Some(target) = hydrated.iter().find(|m| m.id == message_id).cloned() else {
        return Ok(None);
    };
    Ok(Some((target, hydrated)))
}

pub async fn cleanup_expired_messages(
    pool: &SqlitePool,
    retention_ms: i64,
) -> Result<u64, AppError> {
    let cutoff = chrono::Utc::now().timestamp_millis().saturating_sub(retention_ms);
    let mut total_deleted = 0_u64;
    loop {
        let res = sqlx::query(
            r#"
            DELETE FROM messages
            WHERE rowid IN (
                SELECT rowid FROM messages
                WHERE created_at < ?1
                  AND room_id NOT IN (
                      SELECT DISTINCT room_id FROM reports WHERE status = 'open'
                  )
                LIMIT 1000
            )
            "#,
        )
        .bind(cutoff)
        .execute(pool)
        .await?;
        let affected = res.rows_affected();
        total_deleted += affected;
        if affected < 1000 {
            break;
        }
        tokio::task::yield_now().await;
    }
    Ok(total_deleted)
}

pub async fn purge_user_messages_from_db(
    pool: &SqlitePool,
    user_ids: &[String],
    external_user_id: Option<&str>,
) -> Result<u64, AppError> {
    let mut target_ids: HashSet<String> = user_ids.iter().cloned().collect();
    if let Some(ext) = external_user_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(extra) = list_user_ids_for_target(pool, None, Some(ext)).await {
            target_ids.extend(extra);
        }
    }
    let mut deleted = 0u64;
    for uid in target_ids {
        let res = sqlx::query(
            r#"
            DELETE FROM messages
            WHERE user_id = ?1
              AND room_id NOT IN (
                  SELECT DISTINCT room_id FROM reports WHERE status = 'open'
              )
            "#,
        )
        .bind(&uid)
        .execute(pool)
        .await?;
        deleted = deleted.saturating_add(res.rows_affected());
    }
    Ok(deleted)
}

pub struct ReportChatTranscript {
    pub room_id: String,
    pub message_id: String,
    pub target_user_id: String,
    pub target_username: String,
    pub target_external_user_id: Option<String>,
    pub reporter_username: String,
    pub reason: String,
    pub status: String,
    pub created_at: i64,
    pub messages: Vec<ChatMessage>,
}

pub async fn load_report_chat_transcript(
    pool: &SqlitePool,
    config: &AppConfig,
    report_id: &str,
) -> Result<Option<ReportChatTranscript>, AppError> {
    let Some(r) = sqlx::query(
        r#"
        SELECT id, room_id, message_id, target_user_id, target_username,
               target_external_user_id, target_external_username,
               reporter_username, reason, message_text, context_json, status, created_at
        FROM reports
        WHERE id = ?1
        "#,
    )
    .bind(report_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let room_id: String = r.try_get("room_id")?;
    let message_id: String = r.try_get("message_id")?;
    let target_user_id: String = r.try_get("target_user_id")?;
    let target_username: String = r.try_get("target_username")?;
    let target_external_user_id: Option<String> = r.try_get("target_external_user_id")?;
    let reporter_username: String = r.try_get("reporter_username")?;
    let reason: String = r.try_get("reason")?;
    let status: String = r.try_get("status")?;
    let created_at: i64 = r.try_get("created_at")?;
    let context_json: String = r.try_get("context_json")?;

    let rows = sqlx::query(
        r#"
        SELECT id, room_id, user_id, kind, text, created_at, author_json, from_web
        FROM messages
        WHERE room_id = ?1
        ORDER BY created_at ASC, rowid ASC
        LIMIT 5000
        "#,
    )
    .bind(&room_id)
    .fetch_all(pool)
    .await?;

    let mut messages = hydrate_message_rows(pool, config, rows, None).await?;
    if messages.is_empty() {
        let context: Vec<ReportContextLine> =
            serde_json::from_str(&context_json).unwrap_or_default();
        for c in context {
            messages.push(ChatMessage {
                id: c.id,
                room_id: room_id.clone(),
                author: fallback_user_summary(
                    &c.author_username,
                    &c.author_username,
                    &c.author_display_name,
                    c.external_user_id,
                ),
                text: c.text,
                kind: MessageKind::Normal,
                created_at: c.created_at,
                from_web: false,
            });
        }
    }

    Ok(Some(ReportChatTranscript {
        room_id,
        message_id,
        target_user_id,
        target_username,
        target_external_user_id,
        reporter_username,
        reason,
        status,
        created_at,
        messages,
    }))
}

pub struct AppliedBanInfo {
    pub ban_id: String,
    pub user_id: Option<String>,
    pub external_user_id: Option<String>,
    pub ip_hash: Option<String>,
    pub hwid_hash: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ActiveBanRow {
    pub id: String,
    pub user_id: Option<String>,
    pub external_user_id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub external_username: Option<String>,
    pub has_ip: bool,
    pub has_hwid: bool,
    pub reason: String,
    pub banned_by: String,
    pub expires_at: Option<i64>,
    pub created_at: i64,
}

#[allow(clippy::too_many_arguments)]
pub async fn apply_global_ban(
    pool: &SqlitePool,
    target_user_id: Option<&str>,
    external_user_id: Option<&str>,
    report_id: Option<&str>,
    reason: &str,
    banned_by: &str,
    duration_hours: Option<i64>,
    ban_ip: bool,
    ban_hwid: bool,
    ban_external_id: bool,
) -> Result<AppliedBanInfo, AppError> {
    let clean_uid = target_user_id.map(str::trim).filter(|s| !s.is_empty());
    let clean_ext = external_user_id.map(str::trim).filter(|s| !s.is_empty());

    if clean_uid.is_none() && clean_ext.is_none() {
        return Err(AppError::BadRequest(
            "Provide target_user_id or external_user_id".to_string(),
        ));
    }

    let row = if let Some(uid) = clean_uid {
        sqlx::query(
            r#"
            SELECT u.id, u.last_ip_hash, u.last_hwid_hash, u.log_external_user_id, el.external_user_id
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE u.id = ?1
            "#,
        )
        .bind(uid)
        .fetch_optional(pool)
        .await?
    } else if let Some(ext) = clean_ext {
        sqlx::query(
            r#"
            SELECT u.id, u.last_ip_hash, u.last_hwid_hash, u.log_external_user_id, el.external_user_id
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE el.external_user_id = ?1 OR u.log_external_user_id = ?1
            ORDER BY u.created_at DESC
            LIMIT 1
            "#,
        )
        .bind(ext)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };

    let (resolved_uid, ip_hash, hwid_hash, resolved_ext_id) = if let Some(r) = row {
        let uid: String = r.try_get("id")?;
        let ip = if ban_ip {
            r.try_get::<Option<String>, _>("last_ip_hash")?
        } else {
            None
        };
        let hwid = if ban_hwid {
            r.try_get::<Option<String>, _>("last_hwid_hash")?
        } else {
            None
        };
        let ext = if ban_external_id {
            let verified: Option<String> = r.try_get("external_user_id")?;
            let logged: Option<String> = r.try_get("log_external_user_id")?;
            verified.or(logged).or_else(|| clean_ext.map(str::to_string))
        } else {
            None
        };
        (Some(uid), ip, hwid, ext)
    } else {
        // Pre-ban purely by external game ID (e.g. Roblox UserId before they even log in)
        let ext = clean_ext.map(str::to_string);
        if ext.is_none() {
            return Err(AppError::NotFound("Target user not found".to_string()));
        }
        (None, None, None, ext)
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    let expires_at = duration_hours.map(|h| now_ms + h.max(1) * 3_600_000);
    let ban_id = Uuid::new_v4().to_string();

    sqlx::query(
        r#"
        INSERT INTO global_bans (id, user_id, external_user_id, ip_hash, hwid_hash, reason, banned_by, expires_at, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )
    .bind(&ban_id)
    .bind(&resolved_uid)
    .bind(&resolved_ext_id)
    .bind(&ip_hash)
    .bind(&hwid_hash)
    .bind(reason)
    .bind(banned_by)
    .bind(expires_at)
    .bind(now_ms)
    .execute(pool)
    .await?;

    let mut revoke_uids: Vec<String> = Vec::new();
    if let Some(ref uid) = resolved_uid {
        revoke_uids.push(uid.clone());
    }
    if let Some(ref ext) = resolved_ext_id {
        let extra_uids: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT u.id FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE el.external_user_id = ?1 OR u.log_external_user_id = ?1
            "#,
        )
        .bind(ext)
        .fetch_all(pool)
        .await?;
        for u in extra_uids {
            if !revoke_uids.contains(&u) {
                revoke_uids.push(u);
            }
        }
    }
    for uid in &revoke_uids {
        sqlx::query("UPDATE sessions SET revoked_at = ?2 WHERE user_id = ?1 AND revoked_at IS NULL")
            .bind(uid)
            .bind(now_ms)
            .execute(pool)
            .await?;
    }

    if let Some(rid) = report_id {
        sqlx::query("UPDATE reports SET status = 'actioned' WHERE id = ?1")
            .bind(rid)
            .execute(pool)
            .await?;
    }

    Ok(AppliedBanInfo {
        ban_id,
        user_id: resolved_uid,
        external_user_id: resolved_ext_id,
        ip_hash,
        hwid_hash,
    })
}

pub async fn list_active_bans(pool: &SqlitePool) -> Result<Vec<ActiveBanRow>, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let rows = sqlx::query(
        r#"
        SELECT
            gb.id,
            gb.user_id,
            gb.external_user_id,
            gb.ip_hash,
            gb.hwid_hash,
            gb.reason,
            gb.banned_by,
            gb.expires_at,
            gb.created_at,
            COALESCE(
                NULLIF(u_direct.username, ''),
                (
                    SELECT NULLIF(u2.username, '')
                    FROM users u2
                    LEFT JOIN external_links el2 ON el2.user_id = u2.id
                    WHERE gb.external_user_id IS NOT NULL
                      AND (u2.log_external_user_id = gb.external_user_id OR el2.external_user_id = gb.external_user_id)
                    ORDER BY COALESCE(u2.last_seen_at, u2.created_at) DESC
                    LIMIT 1
                )
            ) AS username,
            COALESCE(
                NULLIF(u_direct.custom_nick, ''),
                NULLIF(u_direct.display_name, ''),
                NULLIF(u_direct.username, ''),
                (
                    SELECT COALESCE(NULLIF(u2.custom_nick, ''), NULLIF(u2.display_name, ''), NULLIF(u2.username, ''))
                    FROM users u2
                    LEFT JOIN external_links el2 ON el2.user_id = u2.id
                    WHERE gb.external_user_id IS NOT NULL
                      AND (u2.log_external_user_id = gb.external_user_id OR el2.external_user_id = gb.external_user_id)
                    ORDER BY COALESCE(u2.last_seen_at, u2.created_at) DESC
                    LIMIT 1
                )
            ) AS display_name,
            COALESCE(
                NULLIF(el_direct.external_username, ''),
                NULLIF(u_direct.log_external_username, ''),
                (
                    SELECT COALESCE(NULLIF(el2.external_username, ''), NULLIF(u2.log_external_username, ''), NULLIF(wal.roblox_username, ''))
                    FROM users u2
                    LEFT JOIN external_links el2 ON el2.user_id = u2.id
                    LEFT JOIN web_account_links wal ON wal.roblox_user_id = gb.external_user_id
                    WHERE gb.external_user_id IS NOT NULL
                      AND (u2.log_external_user_id = gb.external_user_id OR el2.external_user_id = gb.external_user_id)
                    ORDER BY COALESCE(u2.last_seen_at, u2.created_at) DESC
                    LIMIT 1
                ),
                (
                    SELECT NULLIF(wal.roblox_username, '')
                    FROM web_account_links wal
                    WHERE gb.external_user_id IS NOT NULL AND wal.roblox_user_id = gb.external_user_id
                    LIMIT 1
                )
            ) AS external_username
        FROM global_bans gb
        LEFT JOIN users u_direct ON u_direct.id = gb.user_id
        LEFT JOIN external_links el_direct ON el_direct.user_id = u_direct.id
        WHERE gb.expires_at IS NULL OR gb.expires_at > ?1
        ORDER BY gb.created_at DESC
        LIMIT 100
        "#,
    )
    .bind(now_ms)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let ip: Option<String> = r.try_get("ip_hash")?;
        let hwid: Option<String> = r.try_get("hwid_hash")?;
        out.push(ActiveBanRow {
            id: r.try_get("id")?,
            user_id: r.try_get("user_id")?,
            external_user_id: r.try_get("external_user_id")?,
            username: r.try_get("username")?,
            display_name: r.try_get("display_name")?,
            external_username: r.try_get("external_username")?,
            has_ip: ip.is_some(),
            has_hwid: hwid.is_some(),
            reason: r.try_get("reason")?,
            banned_by: r.try_get("banned_by")?,
            expires_at: r.try_get("expires_at")?,
            created_at: r.try_get("created_at")?,
        });
    }
    Ok(out)
}

pub async fn revoke_global_ban(pool: &SqlitePool, ban_id: &str) -> Result<(), AppError> {
    let res = sqlx::query("DELETE FROM global_bans WHERE id = ?1")
        .bind(ban_id)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("Ban not found".to_string()));
    }
    Ok(())
}

#[cfg(test)]
pub async fn lookup_users(
    pool: &SqlitePool,
    query: &str,
) -> Result<Vec<AdminUserLookupItem>, AppError> {
    let empty = OnlinePresenceSets::default();
    let page = list_users_paginated(pool, query, "last_seen", 1, 25, &empty).await?;
    Ok(page.items)
}

fn pipe_joined_ids(ids: &HashSet<String>) -> String {
    if ids.is_empty() {
        return String::new();
    }
    let mut out = String::from("|");
    for id in ids {
        if !id.is_empty() && !id.contains('|') {
            out.push_str(id);
            out.push('|');
        }
    }
    out
}

pub async fn list_users_paginated(
    pool: &SqlitePool,
    query: &str,
    sort: &str,
    page: i64,
    page_size: i64,
    presence: &OnlinePresenceSets,
) -> Result<AdminUsersPage, AppError> {
    let q = query.trim();
    let pattern = format!("%{q}%");
    let page = page.max(1);
    let page_size = page_size.clamp(1, 100);
    let offset = (page - 1) * page_size;
    let now_ms = chrono::Utc::now().timestamp_millis();

    let total: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE (u.last_seen_at IS NOT NULL OR EXISTS (SELECT 1 FROM web_account_links wal WHERE wal.user_id = u.id))
          AND (?1 = ''
               OR u.id = ?1
               OR u.username LIKE ?2
               OR u.display_name LIKE ?2
               OR COALESCE(u.custom_nick, '') LIKE ?2
               OR COALESCE(u.log_external_username, '') LIKE ?2
               OR COALESCE(el.external_username, '') LIKE ?2
               OR u.log_external_user_id = ?1
               OR el.external_user_id = ?1)
        "#,
    )
    .bind(q)
    .bind(&pattern)
    .fetch_one(pool)
    .await?;

    let in_game_pipe = pipe_joined_ids(&presence.in_game_ids);
    let online_pipe = pipe_joined_ids(&presence.online_ids);
    let web_pipe = pipe_joined_ids(&presence.web_online_user_ids);

    let order_clause = match sort.trim() {
        "online" => "CASE WHEN INSTR(?5, '|' || u.id || '|') > 0 THEN 3 WHEN INSTR(?6, '|' || u.id || '|') > 0 THEN 2 WHEN INSTR(?7, '|' || u.id || '|') > 0 THEN 1 ELSE 0 END DESC, CASE WHEN u.last_seen_at IS NULL THEN 1 ELSE 0 END ASC, COALESCE(u.last_seen_at, 0) DESC, u.created_at DESC",
        "verified" => "is_verif DESC, badge_count DESC, CASE WHEN u.username NOT LIKE 'player\\_%' ESCAPE '\\' THEN 0 ELSE 1 END ASC, CASE WHEN u.last_seen_at IS NULL THEN 1 ELSE 0 END ASC, COALESCE(u.last_seen_at, 0) DESC",
        "newest" => "u.created_at DESC",
        "oldest" => "u.created_at ASC",
        "badges" => "badge_count DESC, is_verif DESC, CASE WHEN u.last_seen_at IS NULL THEN 1 ELSE 0 END ASC, COALESCE(u.last_seen_at, 0) DESC",
        "name" => "LOWER(COALESCE(NULLIF(u.custom_nick, ''), NULLIF(u.display_name, ''), u.username)) ASC, COALESCE(u.last_seen_at, 0) DESC",
        "roblox_id" => "CAST(COALESCE(NULLIF(el.external_user_id, ''), NULLIF(u.log_external_user_id, ''), '0') AS INTEGER) DESC, COALESCE(u.last_seen_at, 0) DESC",
        _ => "CASE WHEN u.last_seen_at IS NULL THEN 1 ELSE 0 END ASC, COALESCE(u.last_seen_at, 0) DESC, u.created_at DESC",
    };

    let sql = format!(
        r#"
        SELECT
            u.id,
            u.username,
            u.display_name,
            u.active_badge,
            u.role_color,
            u.log_external_user_id,
            u.log_external_username,
            u.custom_prefix,
            u.custom_prefix_color,
            u.custom_nick,
            u.custom_suffix,
            u.custom_suffix_color,
            u.last_ip_hash,
            u.last_hwid_hash,
            u.created_at,
            COALESCE(u.last_seen_at, 0) AS last_seen_at,
            el.external_user_id AS verified_ext_id,
            el.external_username AS verified_ext_name,
            CASE
                WHEN el.external_user_id IS NOT NULL THEN 1
                WHEN EXISTS (
                    SELECT 1 FROM verified_external_ids v
                    WHERE v.external_user_id = COALESCE(el.external_user_id, u.log_external_user_id)
                ) THEN 1
                ELSE 0
            END AS is_verif,
            (
                SELECT COUNT(*) FROM user_badges ub
                WHERE ub.external_user_id = COALESCE(el.external_user_id, u.log_external_user_id)
                  AND ub.badge_id != 'verified'
            ) AS badge_count
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE (u.last_seen_at IS NOT NULL OR EXISTS (SELECT 1 FROM web_account_links wal WHERE wal.user_id = u.id))
          AND (?1 = ''
               OR u.id = ?1
               OR u.username LIKE ?2
               OR u.display_name LIKE ?2
               OR COALESCE(u.custom_nick, '') LIKE ?2
               OR COALESCE(u.log_external_username, '') LIKE ?2
               OR COALESCE(el.external_username, '') LIKE ?2
               OR u.log_external_user_id = ?1
               OR el.external_user_id = ?1)
        ORDER BY {order_clause}
        LIMIT ?3 OFFSET ?4
        "#
    );

    let rows = sqlx::query(&sql)
        .bind(q)
        .bind(&pattern)
        .bind(page_size)
        .bind(offset)
        .bind(&in_game_pipe)
        .bind(&online_pipe)
        .bind(&web_pipe)
        .fetch_all(pool)
        .await?;

    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let uid: String = r.try_get("id")?;
        let v_id: Option<String> = r.try_get("verified_ext_id")?;
        let v_name: Option<String> = r.try_get("verified_ext_name")?;
        let l_id: Option<String> = r.try_get("log_external_user_id")?;
        let l_name: Option<String> = r.try_get("log_external_username")?;
        let raw_active: Option<String> = r.try_get("active_badge")?;
        let last_ip: Option<String> = r.try_get("last_ip_hash")?;
        let last_hwid: Option<String> = r.try_get("last_hwid_hash")?;
        let ext_id = v_id.clone().or(l_id);
        let is_verif: i64 = r.try_get("is_verif")?;
        let verified = is_verif != 0;
        let badges = fetch_user_badges_by_ext_id(pool, ext_id.as_deref()).await?;
        let active_badge = match raw_active.as_deref() {
            Some("") => None,
            Some(b) if badges.iter().any(|x| x == b) => Some(b.to_string()),
            _ => badges.first().cloned(),
        };
        let is_banned = sqlx::query(
            r#"
            SELECT 1 FROM global_bans
            WHERE (expires_at IS NULL OR expires_at > ?1)
              AND (
                  user_id = ?2
                  OR (?3 IS NOT NULL AND external_user_id = ?3)
                  OR (?4 IS NOT NULL AND ip_hash = ?4)
                  OR (?5 IS NOT NULL AND hwid_hash = ?5)
              )
            LIMIT 1
            "#,
        )
        .bind(now_ms)
        .bind(&uid)
        .bind(ext_id.as_deref())
        .bind(last_ip.as_deref())
        .bind(last_hwid.as_deref())
        .fetch_optional(pool)
        .await?
        .is_some();

        let is_online = presence.online_ids.contains(&uid);
        let in_game = presence.in_game_ids.contains(&uid);
        let web_online = !is_online && presence.web_online_user_ids.contains(&uid);
        items.push(AdminUserLookupItem {
            id: uid,
            username: r.try_get("username")?,
            display_name: r.try_get("display_name")?,
            verified,
            active_badge,
            badges,
            role_color: r.try_get("role_color")?,
            external_user_id: ext_id,
            external_username: v_name.or(l_name),
            custom_prefix: r.try_get("custom_prefix")?,
            custom_prefix_color: r.try_get("custom_prefix_color")?,
            custom_nick: r.try_get("custom_nick")?,
            custom_suffix: r.try_get("custom_suffix")?,
            custom_suffix_color: r.try_get("custom_suffix_color")?,
            is_banned,
            created_at: r.try_get("created_at")?,
            last_seen_at: r.try_get("last_seen_at")?,
            is_online,
            in_game,
            web_online,
        });
    }

    Ok(AdminUsersPage {
        items,
        total,
        page,
        page_size,
    })
}

pub async fn grant_verification(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
    note: Option<&str>,
    granted_by: &str,
) -> Result<(), AppError> {
    let clean_uid = user_id.map(str::trim).filter(|s| !s.is_empty());
    let clean_ext = external_user_id.map(str::trim).filter(|s| !s.is_empty());
    if clean_uid.is_none() && clean_ext.is_none() {
        return Err(AppError::BadRequest(
            "Provide user_id or external_user_id".to_string(),
        ));
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    let clean_note = normalize_verified_note(note);

    if let Some(ext) = clean_ext {
        sqlx::query(
            r#"
            INSERT INTO verified_external_ids (external_user_id, note, granted_by, created_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(external_user_id) DO UPDATE SET
                note = excluded.note,
                granted_by = excluded.granted_by
            "#,
        )
        .bind(ext)
        .bind(clean_note.as_deref())
        .bind(granted_by)
        .bind(now_ms)
        .execute(pool)
        .await?;
    }

    // Resolve target user row (prefer explicitly passed user_id, else primary/non-player account for ext_id)
    let resolved_user = if let Some(uid) = clean_uid {
        sqlx::query(
            "SELECT id, username, display_name, log_external_user_id, log_external_username FROM users WHERE id = ?1",
        )
        .bind(uid)
        .fetch_optional(pool)
        .await?
    } else if let Some(ext) = clean_ext {
        sqlx::query(
            r#"
            SELECT u.id, u.username, u.display_name, u.log_external_user_id, u.log_external_username
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE el.external_user_id = ?1 OR u.log_external_user_id = ?1
            ORDER BY
                CASE
                    WHEN el.external_user_id = ?1 THEN 0
                    WHEN u.username NOT LIKE 'player\_%' ESCAPE '\' THEN 1
                    ELSE 2
                END,
                u.created_at ASC
            LIMIT 1
            "#,
        )
        .bind(ext)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };

    if let Some(row) = resolved_user {
        let uid: String = row.try_get("id")?;
        let username: String = row.try_get("username")?;
        let display_name: String = row.try_get("display_name")?;
        let log_ext_id: Option<String> = row.try_get("log_external_user_id")?;
        let log_ext_name: Option<String> = row.try_get("log_external_username")?;

        let ext_id = clean_ext
            .map(str::to_string)
            .or(log_ext_id)
            .unwrap_or_else(|| format!("admin:{uid}"));
        let ext_name = log_ext_name.unwrap_or(display_name.clone());
        let link_id = Uuid::new_v4().to_string();

        // Check if external_user_id is already linked to a different user
        if let Some(conflict) = sqlx::query(
            "SELECT user_id, verified_via FROM external_links WHERE external_user_id = ?1 AND user_id != ?2",
        )
        .bind(&ext_id)
        .bind(&uid)
        .fetch_optional(pool)
        .await?
        {
            let other: String = conflict.try_get("user_id")?;
            let via: String = conflict.try_get("verified_via")?;
            if via == "admin" {
                sqlx::query("DELETE FROM external_links WHERE external_user_id = ?1 AND user_id = ?2")
                    .bind(&ext_id)
                    .bind(&other)
                    .execute(pool)
                    .await?;
            } else {
                return Err(AppError::Conflict(format!(
                    "External ID already linked to user {other}"
                )));
            }
        }

        sqlx::query(
            r#"
            INSERT INTO external_links (id, user_id, external_user_id, external_username, external_display_name, account_created_at, verified_via, verified_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'admin', ?6)
            ON CONFLICT(user_id) DO UPDATE SET
                external_user_id = excluded.external_user_id,
                external_username = excluded.external_username,
                external_display_name = excluded.external_display_name,
                verified_via = 'admin',
                verified_at = excluded.verified_at
            "#,
        )
        .bind(&link_id)
        .bind(&uid)
        .bind(&ext_id)
        .bind(&ext_name)
        .bind(&username)
        .bind(now_ms)
        .execute(pool)
        .await?;
    }

    Ok(())
}

pub async fn revoke_verification(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
) -> Result<(), AppError> {
    let clean_uid = user_id.map(str::trim).filter(|s| !s.is_empty());
    let clean_ext = external_user_id.map(str::trim).filter(|s| !s.is_empty());
    if clean_uid.is_none() && clean_ext.is_none() {
        return Err(AppError::BadRequest(
            "Provide user_id or external_user_id".to_string(),
        ));
    }

    if let Some(uid) = clean_uid {
        sqlx::query("DELETE FROM external_links WHERE user_id = ?1")
            .bind(uid)
            .execute(pool)
            .await?;
    }
    if let Some(ext) = clean_ext {
        sqlx::query("DELETE FROM external_links WHERE external_user_id = ?1")
            .bind(ext)
            .execute(pool)
            .await?;
        sqlx::query("DELETE FROM verified_external_ids WHERE external_user_id = ?1")
            .bind(ext)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn dismiss_report(pool: &SqlitePool, report_id: &str) -> Result<(), AppError> {
    let res = sqlx::query("UPDATE reports SET status = 'dismissed' WHERE id = ?1")
        .bind(report_id)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("Report not found".to_string()));
    }
    Ok(())
}

pub async fn set_user_active_badge(
    pool: &SqlitePool,
    config: &AppConfig,
    user_id: &str,
    badge_id: Option<&str>,
) -> Result<(UserSummary, bool), AppError> {
    let (summary, _) = fetch_user_summary_with_admin(pool, config, user_id, None)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    let db_val = match badge_id.map(str::trim).filter(|s| !s.is_empty()) {
        None => "".to_string(),
        Some(raw) => {
            let clean = validate_badge_id(raw)
                .ok_or_else(|| AppError::BadRequest("Invalid badge id".to_string()))?;
            if !summary.badges.iter().any(|b| b == &clean) {
                return Err(AppError::Forbidden(
                    "Badge is not assigned to this Roblox ID".to_string(),
                ));
            }
            clean
        }
    };

    sqlx::query("UPDATE users SET active_badge = ?2 WHERE id = ?1")
        .bind(user_id)
        .bind(&db_val)
        .execute(pool)
        .await?;

    fetch_user_summary_with_admin(pool, config, user_id, None)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))
}

pub async fn set_user_hide_verification(
    pool: &SqlitePool,
    config: &AppConfig,
    user_id: &str,
    hide: bool,
) -> Result<(UserSummary, bool), AppError> {
    let res = sqlx::query("UPDATE users SET hide_verification = ?2 WHERE id = ?1")
        .bind(user_id)
        .bind(if hide { 1i64 } else { 0i64 })
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("User not found".to_string()));
    }

    fetch_user_summary_with_admin(pool, config, user_id, None)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".to_string()))
}

async fn resolve_target_ext_id(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
) -> Result<String, AppError> {
    if let Some(ext) = external_user_id.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(ext.to_string());
    }
    let Some(uid) = user_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(AppError::BadRequest(
            "Provide user_id or external_user_id".to_string(),
        ));
    };
    let row = sqlx::query(
        r#"
        SELECT COALESCE(el.external_user_id, u.log_external_user_id) AS ext_id
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id = ?1
        "#,
    )
    .bind(uid)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    let ext: Option<String> = row.try_get("ext_id")?;
    ext.ok_or_else(|| {
        AppError::BadRequest("User does not have an associated Roblox User ID yet".to_string())
    })
}

pub async fn grant_badge(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
    badge_id: &str,
    note: Option<&str>,
    granted_by: &str,
) -> Result<(), AppError> {
    let clean_badge = validate_badge_id(badge_id)
        .ok_or_else(|| AppError::BadRequest("Invalid badge id (use a-z, 0-9, _, -)".to_string()))?;

    if clean_badge == "verified" {
        return grant_verification(pool, user_id, external_user_id, note, granted_by).await;
    }

    let ext_id = resolve_target_ext_id(pool, user_id, external_user_id).await?;
    let now_ms = chrono::Utc::now().timestamp_millis();

    sqlx::query(
        r#"
        INSERT INTO user_badges (external_user_id, badge_id, note, granted_by, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5)
        ON CONFLICT(external_user_id, badge_id) DO UPDATE SET
            note = COALESCE(excluded.note, user_badges.note),
            granted_by = excluded.granted_by
        "#,
    )
    .bind(&ext_id)
    .bind(&clean_badge)
    .bind(note)
    .bind(granted_by)
    .bind(now_ms)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn revoke_badge(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
    badge_id: &str,
) -> Result<(), AppError> {
    let clean_badge = validate_badge_id(badge_id)
        .ok_or_else(|| AppError::BadRequest("Invalid badge id".to_string()))?;

    if clean_badge == "verified" {
        return revoke_verification(pool, user_id, external_user_id).await;
    }

    let ext_id = resolve_target_ext_id(pool, user_id, external_user_id).await?;
    sqlx::query("DELETE FROM user_badges WHERE external_user_id = ?1 AND badge_id = ?2")
        .bind(&ext_id)
        .bind(&clean_badge)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_user_role_color(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
    color: Option<&str>,
) -> Result<(), AppError> {
    let clean_color = match color.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => Some(validate_nick_color(raw).ok_or_else(|| {
            AppError::BadRequest(
                "Color must be #RRGGBB, grad:#RRGGBB,#RRGGBB[,...], or shimmer:#RRGGBB,#RRGGBB[,...]"
                    .to_string(),
            )
        })?),
    };

    let clean_uid = user_id.map(str::trim).filter(|s| !s.is_empty());
    let mut clean_ext = external_user_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(uid) = clean_uid {
        let res = sqlx::query("UPDATE users SET role_color = ?2 WHERE id = ?1")
            .bind(uid)
            .bind(&clean_color)
            .execute(pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("User not found".to_string()));
        }
        if clean_ext.is_none() {
            if let Ok(Some(row)) = sqlx::query(
                "SELECT COALESCE(el.external_user_id, u.log_external_user_id) AS ext_id FROM users u LEFT JOIN external_links el ON el.user_id = u.id WHERE u.id = ?1",
            )
            .bind(uid)
            .fetch_optional(pool)
            .await
            {
                clean_ext = row.try_get::<Option<String>, _>("ext_id").ok().flatten();
            }
        }
        if let Some(ref ext) = clean_ext {
            let _ = sqlx::query(
                r#"
                UPDATE users SET role_color = ?2
                WHERE log_external_user_id = ?1
                   OR EXISTS (SELECT 1 FROM external_links el WHERE el.user_id = users.id AND el.external_user_id = ?1)
                "#,
            )
            .bind(ext)
            .bind(&clean_color)
            .execute(pool)
            .await;
        }
        return Ok(());
    }

    if let Some(ref ext) = clean_ext {
        let res = sqlx::query(
            r#"
            UPDATE users SET role_color = ?2
            WHERE log_external_user_id = ?1
               OR EXISTS (SELECT 1 FROM external_links el WHERE el.user_id = users.id AND el.external_user_id = ?1)
            "#,
        )
        .bind(ext)
        .bind(&clean_color)
        .execute(pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("User not found".to_string()));
        }
        return Ok(());
    }

    Err(AppError::BadRequest(
        "Provide user_id or external_user_id".to_string(),
    ))
}

pub async fn set_user_custom_tags(
    pool: &SqlitePool,
    req: &AdminCustomTagsRequest,
) -> Result<(), AppError> {
    let prefix = req
        .custom_prefix
        .as_deref()
        .and_then(|s| sanitize_custom_tag(s, 36));
    let prefix_color = if prefix.is_some() {
        match req
            .custom_prefix_color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some(raw) => Some(validate_nick_color(raw).ok_or_else(|| {
                AppError::BadRequest("Invalid prefix color (#RRGGBB, grad:..., shimmer:...)".to_string())
            })?),
        }
    } else {
        None
    };

    let custom_nick = req
        .custom_nick
        .as_deref()
        .and_then(|s| sanitize_custom_tag(s, 40));

    let suffix = req
        .custom_suffix
        .as_deref()
        .and_then(|s| sanitize_custom_tag(s, 36));
    let suffix_color = if suffix.is_some() {
        match req
            .custom_suffix_color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some(raw) => Some(validate_nick_color(raw).ok_or_else(|| {
                AppError::BadRequest("Invalid suffix color (#RRGGBB, grad:..., shimmer:...)".to_string())
            })?),
        }
    } else {
        None
    };

    let clean_uid = req.user_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let mut clean_ext = req
        .external_user_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(uid) = clean_uid {
        let res = sqlx::query(
            r#"
            UPDATE users SET
                custom_prefix = ?2,
                custom_prefix_color = ?3,
                custom_nick = ?4,
                custom_suffix = ?5,
                custom_suffix_color = ?6
            WHERE id = ?1
            "#,
        )
        .bind(uid)
        .bind(&prefix)
        .bind(&prefix_color)
        .bind(&custom_nick)
        .bind(&suffix)
        .bind(&suffix_color)
        .execute(pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("User not found".to_string()));
        }
        if clean_ext.is_none() {
            if let Ok(Some(row)) = sqlx::query(
                "SELECT COALESCE(el.external_user_id, u.log_external_user_id) AS ext_id FROM users u LEFT JOIN external_links el ON el.user_id = u.id WHERE u.id = ?1",
            )
            .bind(uid)
            .fetch_optional(pool)
            .await
            {
                clean_ext = row.try_get::<Option<String>, _>("ext_id").ok().flatten();
            }
        }
        if let Some(ref ext) = clean_ext {
            let _ = sqlx::query(
                r#"
                UPDATE users SET
                    custom_prefix = ?2,
                    custom_prefix_color = ?3,
                    custom_nick = ?4,
                    custom_suffix = ?5,
                    custom_suffix_color = ?6
                WHERE log_external_user_id = ?1
                   OR EXISTS (SELECT 1 FROM external_links el WHERE el.user_id = users.id AND el.external_user_id = ?1)
                "#,
            )
            .bind(ext)
            .bind(&prefix)
            .bind(&prefix_color)
            .bind(&custom_nick)
            .bind(&suffix)
            .bind(&suffix_color)
            .execute(pool)
            .await;
        }
        return Ok(());
    }

    if let Some(ref ext) = clean_ext {
        let res = sqlx::query(
            r#"
            UPDATE users SET
                custom_prefix = ?2,
                custom_prefix_color = ?3,
                custom_nick = ?4,
                custom_suffix = ?5,
                custom_suffix_color = ?6
            WHERE log_external_user_id = ?1
               OR EXISTS (SELECT 1 FROM external_links el WHERE el.user_id = users.id AND el.external_user_id = ?1)
            "#,
        )
        .bind(ext)
        .bind(&prefix)
        .bind(&prefix_color)
        .bind(&custom_nick)
        .bind(&suffix)
        .bind(&suffix_color)
        .execute(pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(AppError::NotFound("User not found".to_string()));
        }
        return Ok(());
    }

    Err(AppError::BadRequest(
        "Provide user_id or external_user_id".to_string(),
    ))
}

pub async fn list_user_ids_for_target(
    pool: &SqlitePool,
    user_id: Option<&str>,
    external_user_id: Option<&str>,
) -> Result<Vec<String>, AppError> {
    let clean_uid = user_id.map(str::trim).filter(|s| !s.is_empty());
    let mut clean_ext = external_user_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut ids: Vec<String> = Vec::new();
    if let Some(uid) = clean_uid {
        ids.push(uid.to_string());
        if clean_ext.is_none() {
            if let Ok(Some(row)) = sqlx::query(
                "SELECT COALESCE(el.external_user_id, u.log_external_user_id) AS ext_id FROM users u LEFT JOIN external_links el ON el.user_id = u.id WHERE u.id = ?1",
            )
            .bind(uid)
            .fetch_optional(pool)
            .await
            {
                clean_ext = row.try_get::<Option<String>, _>("ext_id").ok().flatten();
            }
        }
    }

    if let Some(ref ext) = clean_ext {
        let rows = sqlx::query(
            r#"
            SELECT DISTINCT u.id
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE u.log_external_user_id = ?1 OR el.external_user_id = ?1
            LIMIT 50
            "#,
        )
        .bind(ext)
        .fetch_all(pool)
        .await?;
        for r in rows {
            let id: String = r.try_get("id")?;
            if !ids.iter().any(|x| x == &id) {
                ids.push(id);
            }
        }
    }
    Ok(ids)
}

fn row_to_security_alert(r: &sqlx::sqlite::SqliteRow) -> Result<AdminSecurityAlertView, AppError> {
    let related_json: String = r.try_get("related_accounts_json")?;
    let related_accounts: Vec<String> = serde_json::from_str(&related_json).unwrap_or_default();
    Ok(AdminSecurityAlertView {
        id: r.try_get("id")?,
        user_id: r.try_get("user_id")?,
        username: r.try_get("username")?,
        display_name: r.try_get("display_name")?,
        external_user_id: r.try_get("external_user_id")?,
        alert_type: r.try_get("alert_type")?,
        old_value: r.try_get("old_value")?,
        new_value: r.try_get("new_value")?,
        new_hwid_hash: r.try_get("new_hwid_hash")?,
        new_ip_hash: r.try_get("new_ip_hash")?,
        new_hint: r.try_get("new_hint")?,
        distance_km: r.try_get("distance_km")?,
        details: r.try_get("details")?,
        related_accounts,
        status: r.try_get("status")?,
        created_at: r.try_get("created_at")?,
    })
}

pub async fn list_open_security_alerts(
    pool: &SqlitePool,
) -> Result<Vec<AdminSecurityAlertView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT id, user_id, username, display_name, external_user_id,
               alert_type, old_value, new_value, new_hwid_hash, new_ip_hash,
               new_hint, distance_km, details, related_accounts_json, status, created_at
        FROM security_alerts
        WHERE status = 'open'
        ORDER BY created_at DESC
        LIMIT 60
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(row_to_security_alert(&r)?);
    }
    Ok(out)
}

pub async fn approve_security_alert(
    pool: &SqlitePool,
    alert_id: &str,
    approved_by: &str,
) -> Result<(), AppError> {
    let row = sqlx::query(
        r#"
        SELECT sa.user_id, sa.alert_type, sa.new_hwid_hash, sa.new_ip_hash, sa.new_hint, sa.new_lat, sa.new_lon,
               u.last_hwid_hash AS user_last_hwid
        FROM security_alerts sa
        LEFT JOIN users u ON u.id = sa.user_id
        WHERE sa.id = ?1
        "#,
    )
    .bind(alert_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Security alert not found".to_string()))?;

    let user_id: String = row.try_get("user_id")?;
    let _alert_type: String = row.try_get("alert_type")?;
    let new_hwid: Option<String> = row.try_get("new_hwid_hash")?;
    let user_last_hwid: Option<String> = row.try_get("user_last_hwid")?;
    let new_ip: Option<String> = row.try_get("new_ip_hash")?;
    let new_hint: Option<String> = row.try_get("new_hint")?;
    let new_lat: Option<f64> = row.try_get("new_lat")?;
    let new_lon: Option<f64> = row.try_get("new_lon")?;
    let geo = match (new_lat, new_lon) {
        (Some(a), Some(b)) => Some((a, b)),
        _ => None,
    };
    let now_ms = chrono::Utc::now().timestamp_millis();

    if let Some(ref hwid) = new_hwid {
        upsert_approved_device(pool, &user_id, "hwid", hwid, None, None, approved_by, now_ms)
            .await?;
    }
    if let Some(ref ip_h) = new_ip {
        upsert_approved_device(
            pool,
            &user_id,
            "ip",
            ip_h,
            new_hint.as_deref(),
            geo,
            approved_by,
            now_ms,
        )
        .await?;
    }

    // Persist symmetric approval for every account currently sharing this HWID so neither
    // side re-triggers `multi_account` alerts after one admin confirmation.
    if let Some(eff_hwid) = new_hwid.as_deref().or(user_last_hwid.as_deref()) {
        let peer_rows = sqlx::query(
            r#"
            SELECT DISTINCT u.id
            FROM users u
            WHERE u.id != ?1
              AND (
                  u.last_hwid_hash = ?2
                  OR EXISTS (
                      SELECT 1 FROM approved_devices ad
                      WHERE ad.user_id = u.id AND ad.kind = 'hwid' AND ad.value_hash = ?2
                  )
              )
            "#,
        )
        .bind(&user_id)
        .bind(eff_hwid)
        .fetch_all(pool)
        .await?;

        let mut involved_uids = vec![user_id.clone()];
        for pr in peer_rows {
            let peer_id: String = pr.try_get("id")?;
            let (ua, ub) = if user_id < peer_id {
                (user_id.as_str(), peer_id.as_str())
            } else {
                (peer_id.as_str(), user_id.as_str())
            };
            sqlx::query(
                r#"
                INSERT OR IGNORE INTO approved_account_links (user_a, user_b, hwid_hash, approved_by, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
            )
            .bind(ua)
            .bind(ub)
            .bind(eff_hwid)
            .bind(approved_by)
            .bind(now_ms)
            .execute(pool)
            .await?;
            involved_uids.push(peer_id);
        }

        for uid in &involved_uids {
            if find_related_accounts(pool, uid, Some(eff_hwid), None)
                .await
                .map(|r| r.is_empty())
                .unwrap_or(false)
            {
                let _ = sqlx::query(
                    r#"
                    UPDATE security_alerts
                    SET status = 'approved'
                    WHERE user_id = ?1
                      AND alert_type = 'multi_account'
                      AND status = 'open'
                    "#,
                )
                .bind(uid)
                .execute(pool)
                .await;
            }
        }
    }

    sqlx::query("UPDATE security_alerts SET status = 'approved' WHERE id = ?1")
        .bind(alert_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn ignore_security_alert(pool: &SqlitePool, alert_id: &str) -> Result<(), AppError> {
    let res = sqlx::query("UPDATE security_alerts SET status = 'ignored' WHERE id = ?1")
        .bind(alert_id)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("Security alert not found".to_string()));
    }
    Ok(())
}

/// Blocks ONLY the suspicious device/hardware (and/or IP) from a security alert,
/// leaving the legitimate user's original account and devices unbanned.
pub async fn block_device_from_alert(
    pool: &SqlitePool,
    alert_id: &str,
    banned_by: &str,
) -> Result<AppliedBanInfo, AppError> {
    let row = sqlx::query(
        r#"
        SELECT alert_type, user_id, external_user_id, new_hwid_hash, new_ip_hash, details
        FROM security_alerts
        WHERE id = ?1
        "#,
    )
    .bind(alert_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Security alert not found".to_string()))?;

    let alert_type: String = row.try_get("alert_type")?;
    let alert_uid: String = row.try_get("user_id")?;
    let alert_ext_id: Option<String> = row.try_get("external_user_id")?;
    let new_hwid: Option<String> = row.try_get("new_hwid_hash")?;
    let new_ip: Option<String> = row.try_get("new_ip_hash")?;
    let details: String = row.try_get("details")?;

    let is_link_alert = matches!(
        alert_type.as_str(),
        "suspicious_link_attempt"
            | "link_multi_account"
            | "link_hwid_mismatch"
            | "link_cabinet_multi_hwid"
            | "link_ip_mismatch"
            | "link_cabinet_hopping"
    );
    let ban_uid = if is_link_alert {
        Some(alert_uid)
    } else {
        None
    };
    let ban_ext = if is_link_alert && alert_type != "suspicious_link_attempt" {
        alert_ext_id
    } else {
        None
    };

    if new_hwid.is_none() && new_ip.is_none() && ban_uid.is_none() {
        return Err(AppError::BadRequest(
            "Alert has no device HWID, IP hash, or offending user to block".to_string(),
        ));
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    let ban_id = Uuid::new_v4().to_string();
    let reason = format!("Блокировка подозрительного устройства ({details})")
        .chars()
        .take(180)
        .collect::<String>();

    // On link/spoof alerts block HWID + IP + offending user; on hwid_change block only intruder HWID (or IP fallback).
    let ban_hwid = new_hwid.clone();
    let ban_ip = if is_link_alert || ban_hwid.is_none() {
        new_ip.clone()
    } else {
        None
    };

    sqlx::query(
        r#"
        INSERT INTO global_bans (id, user_id, external_user_id, ip_hash, hwid_hash, reason, banned_by, expires_at, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)
        "#,
    )
    .bind(&ban_id)
    .bind(&ban_uid)
    .bind(&ban_ext)
    .bind(&ban_ip)
    .bind(&ban_hwid)
    .bind(&reason)
    .bind(banned_by)
    .bind(now_ms)
    .execute(pool)
    .await?;

    if let Some(ref uid) = ban_uid {
        sqlx::query("UPDATE sessions SET revoked_at = ?2 WHERE user_id = ?1 AND revoked_at IS NULL")
            .bind(uid)
            .bind(now_ms)
            .execute(pool)
            .await?;
    }

    sqlx::query("UPDATE security_alerts SET status = 'blocked' WHERE id = ?1")
        .bind(alert_id)
        .execute(pool)
        .await?;

    Ok(AppliedBanInfo {
        ban_id,
        user_id: ban_uid,
        external_user_id: ban_ext,
        ip_hash: ban_ip,
        hwid_hash: ban_hwid,
    })
}

pub async fn fetch_user_detail(
    pool: &SqlitePool,
    config: &AppConfig,
    query: &str,
    presence: &OnlinePresenceSets,
) -> Result<Option<AdminUserDetailView>, AppError> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(None);
    }
    let pattern = format!("%{q}%");

    let row = sqlx::query(
        r#"
        SELECT u.id, u.last_ip_hash, u.last_hwid_hash, u.created_at,
               COALESCE(u.last_seen_at, 0) AS last_seen_at
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id = ?1
           OR LOWER(u.username) = LOWER(?1)
           OR u.log_external_user_id = ?1
           OR el.external_user_id = ?1
           OR u.username LIKE ?2
           OR u.display_name LIKE ?2
        ORDER BY
            CASE
                WHEN u.id = ?1 THEN 0
                WHEN el.external_user_id = ?1 THEN 1
                WHEN LOWER(u.username) = LOWER(?1) THEN 2
                WHEN u.log_external_user_id = ?1 AND u.username NOT LIKE 'player\_%' ESCAPE '\' THEN 3
                WHEN u.log_external_user_id = ?1 THEN 4
                WHEN u.username NOT LIKE 'player\_%' ESCAPE '\' THEN 5
                ELSE 6
            END,
            u.created_at ASC
        LIMIT 1
        "#,
    )
    .bind(q)
    .bind(&pattern)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let uid: String = row.try_get("id")?;
    let last_ip: Option<String> = row.try_get("last_ip_hash")?;
    let last_hwid: Option<String> = row.try_get("last_hwid_hash")?;
    let created_at: i64 = row.try_get("created_at")?;
    let last_seen_at: i64 = row.try_get("last_seen_at")?;
    let is_online = presence.online_ids.contains(&uid);
    let in_game = presence.in_game_ids.contains(&uid);
    let web_online = !is_online && presence.web_online_user_ids.contains(&uid);

    let Some((summary, _)) = fetch_user_summary_with_admin(pool, config, &uid, None).await? else {
        return Ok(None);
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    let ban_row = sqlx::query(
        r#"
        SELECT id, reason
        FROM global_bans
        WHERE (expires_at IS NULL OR expires_at > ?1)
          AND (
              user_id = ?2
              OR (?3 IS NOT NULL AND external_user_id = ?3)
              OR (?4 IS NOT NULL AND ip_hash = ?4)
              OR (?5 IS NOT NULL AND hwid_hash = ?5)
          )
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(now_ms)
    .bind(&uid)
    .bind(summary.external_user_id.as_deref())
    .bind(last_ip.as_deref())
    .bind(last_hwid.as_deref())
    .fetch_optional(pool)
    .await?;

    let (is_banned, active_ban_id, active_ban_reason) = if let Some(br) = ban_row {
        (
            true,
            Some(br.try_get::<String, _>("id")?),
            Some(br.try_get::<String, _>("reason")?),
        )
    } else {
        (false, None, None)
    };

    let dev_rows = sqlx::query(
        r#"
        SELECT kind, value_hash, hint, approved_by, first_seen_at, last_seen_at
        FROM approved_devices
        WHERE user_id = ?1
        ORDER BY last_seen_at DESC
        LIMIT 40
        "#,
    )
    .bind(&uid)
    .fetch_all(pool)
    .await?;

    let mut devices = Vec::with_capacity(dev_rows.len());
    for d in dev_rows {
        devices.push(AdminDeviceRecord {
            kind: d.try_get("kind")?,
            value_hash: d.try_get("value_hash")?,
            hint: d.try_get("hint")?,
            status: format!("approved ({})", d.try_get::<String, _>("approved_by")?),
            first_seen_at: d.try_get("first_seen_at")?,
            last_seen_at: d.try_get("last_seen_at")?,
        });
    }

    let alert_rows = sqlx::query(
        r#"
        SELECT id, user_id, username, display_name, external_user_id,
               alert_type, old_value, new_value, new_hwid_hash, new_ip_hash,
               new_hint, distance_km, details, related_accounts_json, status, created_at
        FROM security_alerts
        WHERE user_id = ?1
        ORDER BY created_at DESC
        LIMIT 25
        "#,
    )
    .bind(&uid)
    .fetch_all(pool)
    .await?;

    let mut open_alerts = Vec::with_capacity(alert_rows.len());
    for a in alert_rows {
        open_alerts.push(row_to_security_alert(&a)?);
    }

    // Related accounts sharing any approved or last HWID (disk fingerprint)
    let rel_rows = sqlx::query(
        r#"
        SELECT DISTINCT u.id, u.username, u.display_name, u.active_badge, u.role_color,
               u.log_external_user_id, u.log_external_username,
               u.custom_prefix, u.custom_prefix_color, u.custom_nick, u.custom_suffix, u.custom_suffix_color,
               u.created_at, COALESCE(u.last_seen_at, u.created_at) AS last_seen_at,
               el.external_user_id AS verified_ext_id, el.external_username AS verified_ext_name
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id != ?1
          AND (
              (?2 IS NOT NULL AND u.last_hwid_hash = ?2)
              OR EXISTS (
                  SELECT 1 FROM approved_devices ad1
                  JOIN approved_devices ad2 ON ad1.kind = ad2.kind AND ad1.value_hash = ad2.value_hash
                  WHERE ad1.kind = 'hwid' AND ad1.user_id = ?1 AND ad2.user_id = u.id
              )
          )
        LIMIT 15
        "#,
    )
    .bind(&uid)
    .bind(last_hwid.as_deref())
    .fetch_all(pool)
    .await?;

    let mut related_accounts = Vec::with_capacity(rel_rows.len());
    for r in rel_rows {
        let v_id: Option<String> = r.try_get("verified_ext_id")?;
        let v_name: Option<String> = r.try_get("verified_ext_name")?;
        let l_id: Option<String> = r.try_get("log_external_user_id")?;
        let l_name: Option<String> = r.try_get("log_external_username")?;
        let verified = v_id.is_some();
        let ext_id = v_id.or(l_id);
        let badges = fetch_user_badges_by_ext_id(pool, ext_id.as_deref()).await?;
        let rel_uid: String = r.try_get("id")?;
        let rel_online = presence.online_ids.contains(&rel_uid);
        let rel_in_game = presence.in_game_ids.contains(&rel_uid);
        let rel_web_online = !rel_online && presence.web_online_user_ids.contains(&rel_uid);
        related_accounts.push(AdminUserLookupItem {
            id: rel_uid,
            username: r.try_get("username")?,
            display_name: r.try_get("display_name")?,
            verified,
            active_badge: r.try_get("active_badge")?,
            badges,
            role_color: r.try_get("role_color")?,
            external_user_id: ext_id,
            external_username: v_name.or(l_name),
            custom_prefix: r.try_get("custom_prefix")?,
            custom_prefix_color: r.try_get("custom_prefix_color")?,
            custom_nick: r.try_get("custom_nick")?,
            custom_suffix: r.try_get("custom_suffix")?,
            custom_suffix_color: r.try_get("custom_suffix_color")?,
            is_banned: false,
            created_at: r.try_get("created_at")?,
            last_seen_at: r.try_get("last_seen_at")?,
            is_online: rel_online,
            in_game: rel_in_game,
            web_online: rel_web_online,
        });
    }

    let web_cabinet = {
        let link_acc = sqlx::query(
            r#"
            SELECT wa.id, wa.email, wa.display_name, wa.google_sub, wa.can_hide_server
            FROM web_account_links wal
            JOIN web_accounts wa ON wa.id = wal.web_account_id
            WHERE wal.user_id = ?1 OR (?2 IS NOT NULL AND wal.roblox_user_id = ?2)
            LIMIT 1
            "#,
        )
        .bind(&summary.id)
        .bind(summary.external_user_id.as_deref())
        .fetch_optional(pool)
        .await?;

        if let Some(wa_row) = link_acc {
            let acc_id: String = wa_row.try_get("id")?;
            let email: Option<String> = wa_row.try_get("email")?;
            let display_name: String = wa_row.try_get("display_name")?;
            let google_sub: Option<String> = wa_row.try_get("google_sub")?;
            let can_hide_server: i64 = wa_row.try_get("can_hide_server").unwrap_or(0);
            let prof_rows = sqlx::query(
                r#"
                SELECT user_id, roblox_user_id, roblox_username, roblox_display_name, link_method, linked_at
                FROM web_account_links
                WHERE web_account_id = ?1
                ORDER BY linked_at ASC
                "#,
            )
            .bind(&acc_id)
            .fetch_all(pool)
            .await?;
            let mut linked_profiles = Vec::with_capacity(prof_rows.len());
            for pr in prof_rows {
                linked_profiles.push(AdminWebCabinetProfile {
                    user_id: pr.try_get("user_id")?,
                    roblox_user_id: pr.try_get("roblox_user_id")?,
                    roblox_username: pr.try_get("roblox_username")?,
                    roblox_display_name: pr.try_get("roblox_display_name")?,
                    link_method: pr.try_get("link_method")?,
                    linked_at: pr.try_get("linked_at")?,
                });
            }
            Some(AdminWebCabinetInfo {
                account_id: acc_id,
                email,
                display_name,
                has_google: google_sub.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
                can_hide_server: can_hide_server != 0,
                linked_profiles,
            })
        } else {
            None
        }
    };

    Ok(Some(AdminUserDetailView {
        id: summary.id,
        username: summary.username,
        display_name: summary.display_name,
        verified: summary.verified,
        verified_note: summary.verified_note,
        hide_verification: summary.hide_verification,
        badges: summary.badges,
        active_badge: summary.active_badge,
        role_color: summary.role_color,
        external_user_id: summary.external_user_id,
        external_username: summary.external_username,
        custom_prefix: summary.custom_prefix,
        custom_prefix_color: summary.custom_prefix_color,
        custom_nick: summary.custom_nick,
        custom_suffix: summary.custom_suffix,
        custom_suffix_color: summary.custom_suffix_color,
        is_banned,
        active_ban_id,
        active_ban_reason,
        devices,
        related_accounts,
        open_alerts,
        web_cabinet,
        created_at,
        last_seen_at,
        is_online,
        in_game,
        web_online,
    }))
}

pub struct PlayerDiagnosticInput<'a> {
    pub user_id: Option<&'a str>,
    pub reason: &'a str,
    pub username: Option<&'a str>,
    pub display_name: Option<&'a str>,
    pub game_user_id: Option<&'a str>,
    pub game_username: Option<&'a str>,
    pub client_version: Option<&'a str>,
    pub log_excerpt: Option<&'a str>,
}

pub async fn insert_player_diagnostic(pool: &SqlitePool, input: PlayerDiagnosticInput<'_>) {
    let id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let reason: String = input.reason.chars().take(128).collect();
    let excerpt: Option<String> = input.log_excerpt.map(|s| s.chars().take(4000).collect());
    let _ = sqlx::query(
        r#"
        INSERT INTO player_diagnostic_logs (
            id, user_id, reason, username, display_name,
            game_user_id, game_username, client_version, log_excerpt, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
        "#,
    )
    .bind(&id)
    .bind(input.user_id)
    .bind(&reason)
    .bind(input.username)
    .bind(input.display_name)
    .bind(input.game_user_id)
    .bind(input.game_username)
    .bind(input.client_version)
    .bind(excerpt.as_deref())
    .bind(now_ms)
    .execute(pool)
    .await;

    let _ = sqlx::query(
        r#"
        DELETE FROM player_diagnostic_logs
        WHERE id NOT IN (
            SELECT id FROM player_diagnostic_logs ORDER BY created_at DESC LIMIT 200
        )
        "#,
    )
    .execute(pool)
    .await;
}

pub async fn list_player_diagnostics(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<AdminPlayerDiagnosticView>, AppError> {
    let lim = limit.clamp(1, 200);
    let rows = sqlx::query(
        r#"
        SELECT id, user_id, reason, username, display_name,
               game_user_id, game_username, client_version, log_excerpt, created_at
        FROM player_diagnostic_logs
        ORDER BY created_at DESC
        LIMIT ?1
        "#,
    )
    .bind(lim)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(AdminPlayerDiagnosticView {
            id: r.try_get("id")?,
            user_id: r.try_get("user_id")?,
            reason: r.try_get("reason")?,
            username: r.try_get("username")?,
            display_name: r.try_get("display_name")?,
            game_user_id: r.try_get("game_user_id")?,
            game_username: r.try_get("game_username")?,
            client_version: r.try_get("client_version")?,
            log_excerpt: r.try_get("log_excerpt")?,
            created_at: r.try_get("created_at")?,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WebAccountRow {
    pub id: String,
    pub email: Option<String>,
    pub has_google: bool,
    pub has_password: bool,
    pub can_hide_server: bool,
    pub display_name: String,
    pub created_at: i64,
    pub last_login_at: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LinkedProfileView {
    pub roblox_user_id: String,
    pub user_id: String,
    pub roblox_username: String,
    pub roblox_display_name: String,
    pub link_method: String,
    pub linked_at: i64,
    pub summary: UserSummary,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct BioChallengeRow {
    pub id: String,
    pub roblox_user_id: String,
    pub roblox_username: String,
    pub phrase: String,
    pub expires_at: i64,
    pub consumed: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OverlayTicketInfo {
    pub roblox_user_id: String,
    pub roblox_username: String,
    pub roblox_display_name: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AdminLinkTicketAuditRow {
    pub id: String,
    pub user_id: Option<String>,
    pub roblox_user_id: Option<String>,
    pub roblox_username: Option<String>,
    pub web_account_id: Option<String>,
    pub hwid_hash: Option<String>,
    pub ip_prefix: Option<String>,
    pub room_id: Option<String>,
    pub consumed: bool,
    pub attempts: i64,
    pub created_at: i64,
    pub confirmed_at: Option<i64>,
    pub expires_at: i64,
}

pub async fn get_web_account_by_id(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<Option<WebAccountRow>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT id, email, google_sub, password_hash, can_hide_server, display_name, created_at, last_login_at
        FROM web_accounts
        WHERE id = ?1
        LIMIT 1
        "#,
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };
    let google_sub: Option<String> = r.try_get("google_sub")?;
    let pw_hash: Option<String> = r.try_get("password_hash")?;
    let can_hide: i64 = r.try_get("can_hide_server").unwrap_or(0);
    Ok(Some(WebAccountRow {
        id: r.try_get("id")?,
        email: r.try_get("email")?,
        has_google: google_sub.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
        has_password: pw_hash.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
        can_hide_server: can_hide != 0,
        display_name: r.try_get("display_name")?,
        created_at: r.try_get("created_at")?,
        last_login_at: r.try_get("last_login_at")?,
    }))
}

#[allow(dead_code)]
pub async fn create_email_web_account(
    pool: &SqlitePool,
    email: &str,
    password_hash: &str,
    display_name: &str,
) -> Result<WebAccountRow, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let id = Uuid::new_v4().to_string();
    let res = sqlx::query(
        r#"
        INSERT INTO web_accounts (id, email, google_sub, password_hash, display_name, created_at, last_login_at)
        VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?5)
        "#,
    )
    .bind(&id)
    .bind(email)
    .bind(password_hash)
    .bind(display_name)
    .bind(now_ms)
    .execute(pool)
    .await;

    if let Err(e) = res {
        let msg = e.to_string();
        if msg.contains("UNIQUE") {
            return Err(AppError::Conflict(
                "Аккаунт с такой почтой уже зарегистрирован".to_string(),
            ));
        }
        return Err(e.into());
    }

    Ok(WebAccountRow {
        id,
        email: Some(email.to_string()),
        has_google: false,
        has_password: true,
        can_hide_server: false,
        display_name: display_name.to_string(),
        created_at: now_ms,
        last_login_at: now_ms,
    })
}

#[allow(dead_code)]
pub async fn authenticate_email_web_account(
    pool: &SqlitePool,
    email: &str,
) -> Result<Option<(WebAccountRow, String)>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT id, email, google_sub, password_hash, can_hide_server, display_name, created_at, last_login_at
        FROM web_accounts
        WHERE LOWER(email) = LOWER(?1)
        LIMIT 1
        "#,
    )
    .bind(email)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };
    let pw_hash: Option<String> = r.try_get("password_hash")?;
    let Some(pw_hash) = pw_hash.filter(|s| !s.is_empty()) else {
        return Err(AppError::BadRequest(
            "Этот аккаунт зарегистрирован через Google. Нажмите «Войти через Google».".to_string(),
        ));
    };
    let google_sub: Option<String> = r.try_get("google_sub")?;
    let can_hide: i64 = r.try_get("can_hide_server").unwrap_or(0);
    let id: String = r.try_get("id")?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let _ = sqlx::query("UPDATE web_accounts SET last_login_at = ?2 WHERE id = ?1")
        .bind(&id)
        .bind(now_ms)
        .execute(pool)
        .await;

    Ok(Some((
        WebAccountRow {
            id,
            email: r.try_get("email")?,
            has_google: google_sub.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
            has_password: true,
            can_hide_server: can_hide != 0,
            display_name: r.try_get("display_name")?,
            created_at: r.try_get("created_at")?,
            last_login_at: now_ms,
        },
        pw_hash,
    )))
}

pub async fn upsert_google_web_account(
    pool: &SqlitePool,
    google_sub: &str,
    email: Option<&str>,
    display_name: &str,
) -> Result<WebAccountRow, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Some(row) = sqlx::query(
        "SELECT id, created_at, can_hide_server FROM web_accounts WHERE google_sub = ?1 LIMIT 1",
    )
    .bind(google_sub)
    .fetch_optional(pool)
    .await?
    {
        let id: String = row.try_get("id")?;
        let created_at: i64 = row.try_get("created_at")?;
        let can_hide: i64 = row.try_get("can_hide_server").unwrap_or(0);
        sqlx::query(
            "UPDATE web_accounts SET email = COALESCE(?2, email), password_hash = NULL, display_name = ?3, last_login_at = ?4 WHERE id = ?1",
        )
        .bind(&id)
        .bind(email)
        .bind(display_name)
        .bind(now_ms)
        .execute(pool)
        .await?;
        return Ok(WebAccountRow {
            id,
            email: email.map(str::to_string),
            has_google: true,
            has_password: false,
            can_hide_server: can_hide != 0,
            display_name: display_name.to_string(),
            created_at,
            last_login_at: now_ms,
        });
    }

    if let Some(em) = email {
        if let Some(row) = sqlx::query(
            "SELECT id, created_at, can_hide_server FROM web_accounts WHERE LOWER(email) = LOWER(?1) LIMIT 1",
        )
        .bind(em)
        .fetch_optional(pool)
        .await?
        {
            let id: String = row.try_get("id")?;
            let created_at: i64 = row.try_get("created_at")?;
            let can_hide: i64 = row.try_get("can_hide_server").unwrap_or(0);
            // Password auth is disabled: attach verified google_sub and wipe any password_hash.
            sqlx::query(
                "UPDATE web_accounts SET google_sub = ?2, password_hash = NULL, display_name = ?3, last_login_at = ?4 WHERE id = ?1",
            )
            .bind(&id)
            .bind(google_sub)
            .bind(display_name)
            .bind(now_ms)
            .execute(pool)
            .await?;
            return Ok(WebAccountRow {
                id,
                email: Some(em.to_string()),
                has_google: true,
                has_password: false,
                can_hide_server: can_hide != 0,
                display_name: display_name.to_string(),
                created_at,
                last_login_at: now_ms,
            });
        }
    }

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        r#"
        INSERT INTO web_accounts (id, email, google_sub, password_hash, display_name, created_at, last_login_at)
        VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?5)
        "#,
    )
    .bind(&id)
    .bind(email)
    .bind(google_sub)
    .bind(display_name)
    .bind(now_ms)
    .execute(pool)
    .await?;

    Ok(WebAccountRow {
        id,
        email: email.map(str::to_string),
        has_google: true,
        has_password: false,
        can_hide_server: false,
        display_name: display_name.to_string(),
        created_at: now_ms,
        last_login_at: now_ms,
    })
}

pub async fn resolve_or_create_user_for_roblox(
    pool: &SqlitePool,
    roblox_user_id: &str,
    roblox_username: &str,
    roblox_display_name: &str,
) -> Result<String, AppError> {
    if let Some(existing) = sqlx::query(
        r#"
        SELECT u.id
        FROM external_links el
        JOIN users u ON u.id = el.user_id
        WHERE el.external_user_id = ?1
        LIMIT 1
        "#,
    )
    .bind(roblox_user_id)
    .fetch_optional(pool)
    .await?
    {
        let uid: String = existing.try_get("id")?;
        return Ok(uid);
    }

    let uid = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let short_uid = &uid[..8];
    let clean_name = sanitize_display_name(roblox_username)
        .unwrap_or_else(|| format!("rbx_{short_uid}"));
    let clean_dn = sanitize_display_name(roblox_display_name)
        .unwrap_or_else(|| clean_name.clone());

    let taken: Option<String> =
        sqlx::query_scalar("SELECT id FROM users WHERE LOWER(username) = LOWER(?1) LIMIT 1")
            .bind(&clean_name)
            .fetch_optional(pool)
            .await?;
    let final_username = if taken.is_some() {
        format!("{clean_name}_{}", &uid[..4])
    } else {
        clean_name
    };

    sqlx::query(
        r#"
        INSERT INTO users (id, username, display_name, password_hash, log_external_user_id, log_external_username, created_at)
        VALUES (?1, ?2, ?3, '!auto', ?4, ?5, ?6)
        "#,
    )
    .bind(&uid)
    .bind(&final_username)
    .bind(&clean_dn)
    .bind(roblox_user_id)
    .bind(roblox_username)
    .bind(now_ms)
    .execute(pool)
    .await?;

    Ok(uid)
}

pub async fn bind_roblox_profile_to_web_account(
    pool: &SqlitePool,
    web_account_id: &str,
    roblox_user_id: &str,
    roblox_username: &str,
    roblox_display_name: &str,
    link_method: &str,
    preferred_user_id: Option<&str>,
) -> Result<String, AppError> {
    if let Some(existing_owner) = sqlx::query_scalar::<_, String>(
        "SELECT web_account_id FROM web_account_links WHERE roblox_user_id = ?1 LIMIT 1",
    )
    .bind(roblox_user_id)
    .fetch_optional(pool)
    .await?
    {
        if existing_owner != web_account_id {
            return Err(AppError::Conflict(
                "Этот профиль Roblox уже привязан к другому веб-кабинету".to_string(),
            ));
        }
    }

    let user_id = match preferred_user_id {
        Some(uid) => {
            let _ = sqlx::query(
                "UPDATE users SET log_external_user_id = COALESCE(log_external_user_id, ?2), log_external_username = COALESCE(log_external_username, ?3) WHERE id = ?1",
            )
            .bind(uid)
            .bind(roblox_user_id)
            .bind(roblox_username)
            .execute(pool)
            .await;
            uid.to_string()
        }
        None => {
            resolve_or_create_user_for_roblox(
                pool,
                roblox_user_id,
                roblox_username,
                roblox_display_name,
            )
            .await?
        }
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    let res = sqlx::query(
        r#"
        INSERT INTO web_account_links (roblox_user_id, web_account_id, user_id, roblox_username, roblox_display_name, link_method, linked_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        ON CONFLICT(roblox_user_id) DO UPDATE SET
            user_id = excluded.user_id,
            roblox_username = excluded.roblox_username,
            roblox_display_name = excluded.roblox_display_name,
            link_method = excluded.link_method,
            linked_at = excluded.linked_at
        WHERE web_account_links.web_account_id = excluded.web_account_id
        "#,
    )
    .bind(roblox_user_id)
    .bind(web_account_id)
    .bind(&user_id)
    .bind(roblox_username)
    .bind(roblox_display_name)
    .bind(link_method)
    .bind(now_ms)
    .execute(pool)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::Conflict(
            "Этот профиль Roblox уже привязан к другому веб-кабинету".to_string(),
        ));
    }

    Ok(user_id)
}

pub async fn list_web_account_profiles(
    pool: &SqlitePool,
    config: &AppConfig,
    web_account_id: &str,
) -> Result<Vec<LinkedProfileView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT roblox_user_id, user_id, roblox_username, roblox_display_name, link_method, linked_at
        FROM web_account_links
        WHERE web_account_id = ?1
        ORDER BY linked_at ASC
        "#,
    )
    .bind(web_account_id)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let uid: String = r.try_get("user_id")?;
        if let Some((summary, _)) = fetch_user_summary_with_admin(pool, config, &uid, None).await? {
            out.push(LinkedProfileView {
                roblox_user_id: r.try_get("roblox_user_id")?,
                user_id: uid,
                roblox_username: r.try_get("roblox_username")?,
                roblox_display_name: r.try_get("roblox_display_name")?,
                link_method: r.try_get("link_method")?,
                linked_at: r.try_get("linked_at")?,
                summary,
            });
        }
    }
    Ok(out)
}

pub async fn get_linked_profile_for_web_send(
    pool: &SqlitePool,
    config: &AppConfig,
    web_account_id: &str,
    user_id: &str,
) -> Result<Option<UserSummary>, AppError> {
    let row = sqlx::query_scalar::<_, String>(
        "SELECT user_id FROM web_account_links WHERE web_account_id = ?1 AND user_id = ?2 LIMIT 1",
    )
    .bind(web_account_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some(uid) = row else {
        return Ok(None);
    };
    Ok(fetch_user_summary_with_admin(pool, config, &uid, None)
        .await?
        .map(|(s, _)| s))
}

pub const CUSTOM_NICK_COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;

fn is_reserved_custom_nick(nick: &str) -> bool {
    let low = nick.trim().to_ascii_lowercase();
    let compact: String = low.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    const RESERVED: &[&str] = &[
        "admin",
        "administrator",
        "moderator",
        "moder",
        "staff",
        "developer",
        "dev",
        "owner",
        "support",
        "system",
        "chatoverlay",
        "roblox",
        "official",
        "verified",
    ];
    RESERVED.iter().any(|r| low == *r || compact == *r)
}

pub async fn validate_custom_nick_change_preconditions(
    pool: &SqlitePool,
    web_account_id: &str,
    roblox_user_id: &str,
    clean_nick: &str,
) -> Result<String, AppError> {
    let link_row = sqlx::query(
        r#"
        SELECT wal.user_id, u.custom_nick, u.custom_nick_updated_at
        FROM web_account_links wal
        JOIN users u ON u.id = wal.user_id
        WHERE wal.web_account_id = ?1 AND wal.roblox_user_id = ?2
        LIMIT 1
        "#,
    )
    .bind(web_account_id)
    .bind(roblox_user_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Привязанный профиль не найден".to_string()))?;

    let uid: String = link_row.try_get("user_id")?;
    let current_nick: Option<String> = link_row.try_get("custom_nick")?;
    let updated_at: Option<i64> = link_row.try_get("custom_nick_updated_at")?;

    if let Some(reason) =
        check_global_ban(pool, Some(&uid), Some(roblox_user_id), None, None).await?
    {
        return Err(AppError::Forbidden(format!(
            "Этот профиль заблокирован: {reason}"
        )));
    }

    if current_nick
        .as_deref()
        .is_some_and(|c| c.eq_ignore_ascii_case(clean_nick) && c == clean_nick)
    {
        return Err(AppError::BadRequest(
            "Этот визуальный никнейм уже установлен".to_string(),
        ));
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Some(prev_ts) = updated_at {
        let elapsed = now_ms.saturating_sub(prev_ts);
        if elapsed < CUSTOM_NICK_COOLDOWN_MS {
            let rem_mins = ((CUSTOM_NICK_COOLDOWN_MS - elapsed) / 60_000).max(1);
            let hours = rem_mins / 60;
            let mins = rem_mins % 60;
            return Err(AppError::TooManyRequests(if hours > 0 {
                format!("Сменять визуальный ник можно раз в 24 часа (осталось {hours} ч {mins} мин)")
            } else {
                format!("Сменять визуальный ник можно раз в 24 часа (осталось {mins} мин)")
            }));
        }
    }

    if is_reserved_custom_nick(clean_nick) {
        return Err(AppError::BadRequest(
            "Этот никнейм зарезервирован системой".to_string(),
        ));
    }

    // Strict exact uniqueness (no fuzzy/similarity check): forbid matching any other user's
    // custom_nick, username, Roblox username, or verified/admin display_name.
    let conflict: Option<String> = sqlx::query_scalar(
        r#"
        SELECT u.id
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id != ?1
          AND (
              LOWER(COALESCE(u.custom_nick, '')) = LOWER(?2)
              OR LOWER(u.username) = LOWER(?2)
              OR LOWER(COALESCE(u.log_external_username, '')) = LOWER(?2)
              OR LOWER(COALESCE(el.external_username, '')) = LOWER(?2)
              OR (
                  (u.is_admin != 0
                   OR el.external_user_id IS NOT NULL
                   OR EXISTS (
                       SELECT 1 FROM verified_external_ids v
                       WHERE v.external_user_id = COALESCE(el.external_user_id, u.log_external_user_id)
                   ))
                  AND LOWER(u.display_name) = LOWER(?2)
              )
          )
        LIMIT 1
        "#,
    )
    .bind(&uid)
    .bind(clean_nick)
    .fetch_optional(pool)
    .await?;

    if conflict.is_some() {
        return Err(AppError::Conflict(
            "Этот никнейм уже занят или защищён от подражания".to_string(),
        ));
    }

    Ok(uid)
}

pub async fn apply_cabinet_custom_nick(
    pool: &SqlitePool,
    user_id: &str,
    clean_nick: &str,
    now_ms: i64,
) -> Result<(), AppError> {
    sqlx::query("UPDATE users SET custom_nick = ?2, custom_nick_updated_at = ?3 WHERE id = ?1")
        .bind(user_id)
        .bind(clean_nick)
        .bind(now_ms)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn reset_cabinet_custom_nick(
    pool: &SqlitePool,
    web_account_id: &str,
    roblox_user_id: &str,
) -> Result<String, AppError> {
    let uid: Option<String> = sqlx::query_scalar(
        "SELECT user_id FROM web_account_links WHERE web_account_id = ?1 AND roblox_user_id = ?2 LIMIT 1",
    )
    .bind(web_account_id)
    .bind(roblox_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(uid) = uid else {
        return Err(AppError::NotFound("Привязанный профиль не найден".to_string()));
    };
    sqlx::query("UPDATE users SET custom_nick = NULL WHERE id = ?1")
        .bind(&uid)
        .execute(pool)
        .await?;
    Ok(uid)
}

pub async fn unlink_web_account_profile(
    pool: &SqlitePool,
    web_account_id: &str,
    roblox_user_id: &str,
) -> Result<Option<String>, AppError> {
    let uid: Option<String> = sqlx::query_scalar(
        "SELECT user_id FROM web_account_links WHERE web_account_id = ?1 AND roblox_user_id = ?2 LIMIT 1",
    )
    .bind(web_account_id)
    .bind(roblox_user_id)
    .fetch_optional(pool)
    .await?;

    let res = sqlx::query(
        "DELETE FROM web_account_links WHERE web_account_id = ?1 AND roblox_user_id = ?2",
    )
    .bind(web_account_id)
    .bind(roblox_user_id)
    .execute(pool)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("Привязанный профиль не найден".to_string()));
    }
    Ok(uid)
}

#[allow(dead_code)]
pub async fn create_bio_challenge(
    pool: &SqlitePool,
    web_account_id: &str,
    roblox_user_id: &str,
    roblox_username: &str,
    phrase: &str,
    ttl_ms: i64,
) -> Result<BioChallengeRow, AppError> {
    let id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let expires_at = now_ms + ttl_ms;
    sqlx::query(
        r#"
        INSERT INTO web_bio_challenges (id, web_account_id, roblox_user_id, roblox_username, phrase, expires_at, consumed, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
        "#,
    )
    .bind(&id)
    .bind(web_account_id)
    .bind(roblox_user_id)
    .bind(roblox_username)
    .bind(phrase)
    .bind(expires_at)
    .bind(now_ms)
    .execute(pool)
    .await?;

    Ok(BioChallengeRow {
        id,
        roblox_user_id: roblox_user_id.to_string(),
        roblox_username: roblox_username.to_string(),
        phrase: phrase.to_string(),
        expires_at,
        consumed: false,
    })
}

#[allow(dead_code)]
pub async fn get_bio_challenge(
    pool: &SqlitePool,
    web_account_id: &str,
    challenge_id: &str,
) -> Result<Option<BioChallengeRow>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT id, roblox_user_id, roblox_username, phrase, expires_at, consumed
        FROM web_bio_challenges
        WHERE id = ?1 AND web_account_id = ?2
        LIMIT 1
        "#,
    )
    .bind(challenge_id)
    .bind(web_account_id)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let consumed_i: i64 = r.try_get("consumed")?;
    Ok(Some(BioChallengeRow {
        id: r.try_get("id")?,
        roblox_user_id: r.try_get("roblox_user_id")?,
        roblox_username: r.try_get("roblox_username")?,
        phrase: r.try_get("phrase")?,
        expires_at: r.try_get("expires_at")?,
        consumed: consumed_i != 0,
    }))
}

#[allow(dead_code)]
pub async fn mark_bio_challenge_consumed(pool: &SqlitePool, challenge_id: &str) -> Result<bool, AppError> {
    let res = sqlx::query(
        "UPDATE web_bio_challenges SET consumed = 1 WHERE id = ?1 AND consumed = 0",
    )
    .bind(challenge_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

pub async fn record_link_attempt_and_check_alerts(
    pool: &SqlitePool,
    user_id: &str,
    roblox_user_id: &str,
    roblox_username: &str,
    roblox_display_name: &str,
    hwid_hash: Option<&str>,
    ip_hash: Option<&str>,
    ip_prefix: Option<&str>,
    room_id: Option<&str>,
) -> Result<(Option<String>, bool), AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut alerts_changed = false;
    let room_label = room_id.unwrap_or("unknown");

    // 1. Check if this Roblox profile is already bound to a web cabinet account
    let existing_web_link = sqlx::query(
        r#"
        SELECT wal.web_account_id, wal.linked_hwid_hash, wal.linked_ip_prefix,
               COALESCE(wa.email, wa.display_name, wal.web_account_id) AS owner_label
        FROM web_account_links wal
        LEFT JOIN web_accounts wa ON wa.id = wal.web_account_id
        WHERE wal.roblox_user_id = ?1
        LIMIT 1
        "#,
    )
    .bind(roblox_user_id)
    .fetch_optional(pool)
    .await?;

    if let Some(row) = existing_web_link {
        let owner_label: Option<String> = row.try_get("owner_label").ok();
        let owner_hwid: Option<String> = row.try_get("linked_hwid_hash").ok().flatten();
        let details = format!(
            "Попытка повторной привязки уже привязанного Roblox профиля @{} (ID {}) из комнаты {}; кабинет={}, текущий HWID={:?}, текущий IP-префикс={:?}, владелец HWID={:?}",
            roblox_username,
            roblox_user_id,
            room_label,
            owner_label.as_deref().unwrap_or("?"),
            hwid_hash,
            ip_prefix,
            owner_hwid.as_deref()
        );
        if insert_security_alert_dedup(
            pool,
            user_id,
            roblox_username,
            roblox_display_name,
            Some(roblox_user_id),
            "suspicious_link_attempt",
            owner_hwid.as_deref(),
            Some(roblox_user_id),
            hwid_hash,
            ip_hash,
            ip_prefix,
            None,
            None,
            &details,
            &[user_id.to_string()],
            now_ms,
        )
        .await?
        {
            alerts_changed = true;
        }
        return Ok((
            Some("Этот Roblox профиль уже привязан к кабинету. Если это ваш профиль — войдите в уже привязанный кабинет.".to_string()),
            alerts_changed,
        ));
    }

    // 1b. Check if this Roblox ID already belongs to a verified external_links owner on another user_id
    if let Some(ext_owner) = sqlx::query_scalar::<_, String>(
        "SELECT user_id FROM external_links WHERE external_user_id = ?1 AND user_id != ?2 LIMIT 1",
    )
    .bind(roblox_user_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    {
        let details = format!(
            "Попытка привязать верифицированный Roblox ID {roblox_user_id} (@{roblox_username}) с чужого аккаунта {user_id} (владелец {ext_owner}, комната {room_label}), HWID={hwid_hash:?}, IP={ip_prefix:?}"
        );
        if insert_security_alert_dedup(
            pool,
            user_id,
            roblox_username,
            roblox_display_name,
            Some(roblox_user_id),
            "suspicious_link_attempt",
            Some(&ext_owner),
            Some(roblox_user_id),
            hwid_hash,
            ip_hash,
            ip_prefix,
            None,
            None,
            &details,
            &[user_id.to_string(), ext_owner.clone()],
            now_ms,
        )
        .await?
        {
            alerts_changed = true;
        }
        return Ok((
            Some("Этот Roblox профиль подтверждён за другим аккаунтом. Войдите через него для привязки.".to_string()),
            alerts_changed,
        ));
    }

    // 2. Check if this HWID has previously attempted or bound other Roblox accounts
    if let Some(hw) = hwid_hash.filter(|s| !s.trim().is_empty()) {
        let other_ticket_rows = sqlx::query(
            r#"
            SELECT DISTINCT roblox_user_id, roblox_username
            FROM web_link_tickets
            WHERE hwid_hash = ?1
              AND roblox_user_id IS NOT NULL
              AND roblox_user_id != ?2
            LIMIT 8
            "#,
        )
        .bind(hw)
        .bind(roblox_user_id)
        .fetch_all(pool)
        .await?;

        let other_link_rows = sqlx::query(
            r#"
            SELECT DISTINCT roblox_user_id, roblox_username
            FROM web_account_links
            WHERE linked_hwid_hash = ?1
              AND roblox_user_id != ?2
            LIMIT 8
            "#,
        )
        .bind(hw)
        .bind(roblox_user_id)
        .fetch_all(pool)
        .await?;

        let mut others: Vec<String> = Vec::new();
        for r in other_ticket_rows.into_iter().chain(other_link_rows.into_iter()) {
            let rid: String = r.try_get("roblox_user_id")?;
            let rname: String = r.try_get("roblox_username")?;
            let tag = format!("@{rname} ({rid})");
            if !others.contains(&tag) {
                others.push(tag);
            }
        }
        if !others.is_empty() {
            let details = format!(
                "С одного HWID пытались привязать несколько Roblox профилей: текущий @{} (ID {}, комната {}), ранее замечены: {}",
                roblox_username,
                roblox_user_id,
                room_label,
                others.join(", ")
            );
            if insert_security_alert_dedup(
                pool,
                user_id,
                roblox_username,
                roblox_display_name,
                Some(roblox_user_id),
                "link_multi_account",
                Some(&others.join(", ")),
                Some(roblox_user_id),
                Some(hw),
                ip_hash,
                ip_prefix,
                None,
                None,
                &details,
                &[user_id.to_string()],
                now_ms,
            )
            .await?
            {
                alerts_changed = true;
            }
        }

        // 3. Check if this Roblox profile was previously seen on a different HWID (unless current HWID is approved)
        let current_hwid_approved = sqlx::query(
            r#"
            SELECT 1 FROM approved_devices ad
            JOIN users u ON u.id = ad.user_id
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE ad.kind = 'hwid' AND ad.value_hash = ?1
              AND (el.external_user_id = ?2 OR u.log_external_user_id = ?2 OR u.id = ?3)
            LIMIT 1
            "#,
        )
        .bind(hw)
        .bind(roblox_user_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .is_some();

        let prev_user_hwids = if current_hwid_approved {
            Vec::new()
        } else {
            sqlx::query(
                r#"
                SELECT DISTINCT hw FROM (
                    SELECT u.last_hwid_hash AS hw
                    FROM users u
                    LEFT JOIN external_links el ON el.user_id = u.id
                    WHERE (el.external_user_id = ?1 OR u.log_external_user_id = ?1 OR u.id = ?2)
                      AND u.last_hwid_hash IS NOT NULL AND TRIM(u.last_hwid_hash) != ''
                    UNION
                    SELECT ad.value_hash AS hw
                    FROM approved_devices ad
                    JOIN users u ON u.id = ad.user_id
                    LEFT JOIN external_links el ON el.user_id = u.id
                    WHERE ad.kind = 'hwid'
                      AND (el.external_user_id = ?1 OR u.log_external_user_id = ?1 OR u.id = ?2)
                      AND ad.value_hash IS NOT NULL AND TRIM(ad.value_hash) != ''
                    UNION
                    SELECT t.hwid_hash AS hw
                    FROM web_link_tickets t
                    WHERE t.roblox_user_id = ?1
                      AND t.hwid_hash IS NOT NULL AND TRIM(t.hwid_hash) != ''
                )
                WHERE hw != ?3
                LIMIT 5
                "#,
            )
            .bind(roblox_user_id)
            .bind(user_id)
            .bind(hw)
            .fetch_all(pool)
            .await?
        };

        if !prev_user_hwids.is_empty() {
            let old_hwids: Vec<String> = prev_user_hwids
                .into_iter()
                .filter_map(|r| r.try_get::<String, _>("hw").ok())
                .collect();
            let details = format!(
                "Несовпадение HWID при привязке профиля @{} (ID {}, комната {}): текущий HWID={hw}, прежние HWID={}",
                roblox_username,
                roblox_user_id,
                room_label,
                old_hwids.join(", ")
            );
            if insert_security_alert_dedup(
                pool,
                user_id,
                roblox_username,
                roblox_display_name,
                Some(roblox_user_id),
                "link_hwid_mismatch",
                old_hwids.first().map(|s| s.as_str()),
                Some(hw),
                Some(hw),
                ip_hash,
                ip_prefix,
                None,
                None,
                &details,
                &[user_id.to_string()],
                now_ms,
            )
            .await?
            {
                alerts_changed = true;
            }
            return Ok((
                Some("Привязка заблокирована: обнаружено другое устройство (HWID) для этого Roblox профиля. Войдите со своего основного устройства или подайте заявку через About.".to_string()),
                alerts_changed,
            ));
        }
    }

    Ok((None, alerts_changed))
}

pub async fn create_overlay_to_web_ticket(
    pool: &SqlitePool,
    user_id: &str,
    roblox_user_id: &str,
    roblox_username: &str,
    roblox_display_name: &str,
    secret_hash: &str,
    confirm_code: &str,
    ttl_ms: i64,
    ip_hash: Option<&str>,
    ip_prefix: Option<&str>,
    hwid_hash: Option<&str>,
    room_id: Option<&str>,
) -> Result<i64, AppError> {
    let id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let expires_at = now_ms + ttl_ms;
    let retention_cutoff = now_ms - 30 * 24 * 60 * 60 * 1000;
    let _ = sqlx::query("DELETE FROM web_link_tickets WHERE expires_at < ?1")
        .bind(retention_cutoff)
        .execute(pool)
        .await;
    // Invalidate any previously unconsumed tickets for this user or Roblox profile
    let _ = sqlx::query(
        "UPDATE web_link_tickets SET consumed = 1 WHERE flow = 'overlay_to_web' AND consumed = 0 AND (user_id = ?1 OR roblox_user_id = ?2)",
    )
    .bind(user_id)
    .bind(roblox_user_id)
    .execute(pool)
    .await;
    sqlx::query(
        r#"
        INSERT INTO web_link_tickets (
            id, flow, secret_hash, confirm_code, user_id, roblox_user_id, roblox_username,
            roblox_display_name, web_account_id, attempts, expires_at, consumed, created_at,
            ip_hash, ip_prefix, hwid_hash, room_id
        ) VALUES (?1, 'overlay_to_web', ?2, ?3, ?4, ?5, ?6, ?7, NULL, 0, ?8, 0, ?9, ?10, ?11, ?12, ?13)
        "#,
    )
    .bind(&id)
    .bind(secret_hash)
    .bind(confirm_code)
    .bind(user_id)
    .bind(roblox_user_id)
    .bind(roblox_username)
    .bind(roblox_display_name)
    .bind(expires_at)
    .bind(now_ms)
    .bind(ip_hash)
    .bind(ip_prefix)
    .bind(hwid_hash)
    .bind(room_id)
    .execute(pool)
    .await?;
    Ok(expires_at)
}

pub async fn peek_overlay_to_web_ticket(
    pool: &SqlitePool,
    secret_hash: &str,
) -> Result<Option<OverlayTicketInfo>, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let row = sqlx::query(
        r#"
        SELECT roblox_user_id, roblox_username, roblox_display_name, expires_at, consumed
        FROM web_link_tickets
        WHERE secret_hash = ?1 AND flow = 'overlay_to_web'
        LIMIT 1
        "#,
    )
    .bind(secret_hash)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let consumed_i: i64 = r.try_get("consumed")?;
    let expires_at: i64 = r.try_get("expires_at")?;
    if consumed_i != 0 || expires_at < now_ms {
        return Ok(None);
    }
    Ok(Some(OverlayTicketInfo {
        roblox_user_id: r.try_get::<Option<String>, _>("roblox_user_id")?.unwrap_or_default(),
        roblox_username: r.try_get::<Option<String>, _>("roblox_username")?.unwrap_or_default(),
        roblox_display_name: r.try_get::<Option<String>, _>("roblox_display_name")?.unwrap_or_default(),
        expires_at,
    }))
}

fn normalize_confirm_digits(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_digit()).collect()
}

pub async fn consume_overlay_to_web_ticket(
    pool: &SqlitePool,
    secret_hash: &str,
    confirm_code: &str,
    web_account_id: &str,
    web_ip_hash: Option<&str>,
    web_ip_prefix: Option<&str>,
) -> Result<(String, bool), AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let row = sqlx::query(
        r#"
        SELECT id, user_id, roblox_user_id, roblox_username, roblox_display_name,
               confirm_code, attempts, expires_at, consumed, ip_hash, ip_prefix, hwid_hash, room_id
        FROM web_link_tickets
        WHERE secret_hash = ?1 AND flow = 'overlay_to_web'
        LIMIT 1
        "#,
    )
    .bind(secret_hash)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::BadRequest("Ссылка привязки недействительна".to_string()))?;

    let id: String = row.try_get("id")?;
    let consumed_i: i64 = row.try_get("consumed")?;
    let expires_at: i64 = row.try_get("expires_at")?;
    let attempts: i64 = row.try_get("attempts")?;
    if consumed_i != 0 || expires_at < now_ms {
        return Err(AppError::BadRequest(
            "Срок действия ссылки истёк — нажмите кнопку в настройках оверлея снова".to_string(),
        ));
    }

    let expected_code = normalize_confirm_digits(
        row.try_get::<Option<String>, _>("confirm_code")?.as_deref().unwrap_or(""),
    );
    let given_code = normalize_confirm_digits(confirm_code);
    if expected_code.len() != 6 || !crate::auth::constant_time_eq(&given_code, &expected_code) {
        let next_attempts = attempts + 1;
        let invalidate = next_attempts >= 5;
        let _ = sqlx::query(
            "UPDATE web_link_tickets SET attempts = ?2, consumed = CASE WHEN ?3 THEN 1 ELSE consumed END WHERE id = ?1 AND consumed = 0",
        )
        .bind(&id)
        .bind(next_attempts)
        .bind(invalidate)
        .execute(pool)
        .await;
        return Err(AppError::BadRequest(if invalidate {
            "Слишком много неверных попыток кода — запросите новую ссылку в оверлее".to_string()
        } else {
            "Неверный 6-значный код сверки из настроек оверлея".to_string()
        }));
    }

    let user_id = row
        .try_get::<Option<String>, _>("user_id")?
        .ok_or_else(|| AppError::BadRequest("Тикет не содержит user_id".to_string()))?;
    let rbx_id = row
        .try_get::<Option<String>, _>("roblox_user_id")?
        .ok_or_else(|| AppError::BadRequest("Тикет не содержит Roblox ID".to_string()))?;
    let rbx_name = row
        .try_get::<Option<String>, _>("roblox_username")?
        .unwrap_or_else(|| "Player".to_string());
    let rbx_dn = row
        .try_get::<Option<String>, _>("roblox_display_name")?
        .unwrap_or_else(|| rbx_name.clone());
    let ticket_ip_hash: Option<String> = row.try_get("ip_hash").ok().flatten();
    let ticket_ip_prefix: Option<String> = row.try_get("ip_prefix").ok().flatten();
    let ticket_hwid_hash: Option<String> = row.try_get("hwid_hash").ok().flatten();
    let ticket_room_id: Option<String> = row.try_get("room_id").ok().flatten();

    if let Some(reason) = check_global_ban(
        pool,
        Some(&user_id),
        Some(&rbx_id),
        ticket_ip_hash.as_deref().or(web_ip_hash),
        ticket_hwid_hash.as_deref(),
    )
    .await?
    {
        return Err(AppError::Forbidden(format!("Бан: {reason}")));
    }
    if let Some(w_ip) = web_ip_hash {
        if let Some(reason) = check_global_ban(pool, None, None, Some(w_ip), None).await? {
            return Err(AppError::Forbidden(format!("Бан: {reason}")));
        }
    }

    let mut tx = pool.begin().await?;
    let upd = sqlx::query(
        "UPDATE web_link_tickets SET consumed = 1, web_account_id = ?2, confirmed_at = ?3 WHERE id = ?1 AND consumed = 0",
    )
    .bind(&id)
    .bind(web_account_id)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    if upd.rows_affected() == 0 {
        return Err(AppError::BadRequest("Тикет уже использован".to_string()));
    }

    if let Some(existing_owner) = sqlx::query_scalar::<_, String>(
        "SELECT web_account_id FROM web_account_links WHERE roblox_user_id = ?1 LIMIT 1",
    )
    .bind(&rbx_id)
    .fetch_optional(&mut *tx)
    .await?
    {
        if existing_owner != web_account_id {
            return Err(AppError::Conflict(
                "Этот профиль Roblox уже привязан к другому веб-кабинету".to_string(),
            ));
        }
    }

    let _ = sqlx::query(
        "UPDATE users SET log_external_user_id = COALESCE(log_external_user_id, ?2), log_external_username = COALESCE(log_external_username, ?3) WHERE id = ?1",
    )
    .bind(&user_id)
    .bind(&rbx_id)
    .bind(&rbx_name)
    .execute(&mut *tx)
    .await?;

    let effective_ip_hash = ticket_ip_hash.as_deref().or(web_ip_hash);
    let effective_ip_prefix = ticket_ip_prefix.as_deref().or(web_ip_prefix);
    let link_res = sqlx::query(
        r#"
        INSERT INTO web_account_links (
            roblox_user_id, web_account_id, user_id, roblox_username, roblox_display_name,
            link_method, linked_at, linked_hwid_hash, linked_ip_hash, linked_ip_prefix
        )
        VALUES (?1, ?2, ?3, ?4, ?5, 'overlay_ticket', ?6, ?7, ?8, ?9)
        ON CONFLICT(roblox_user_id) DO UPDATE SET
            user_id = excluded.user_id,
            roblox_username = excluded.roblox_username,
            roblox_display_name = excluded.roblox_display_name,
            link_method = excluded.link_method,
            linked_at = excluded.linked_at,
            linked_hwid_hash = COALESCE(excluded.linked_hwid_hash, web_account_links.linked_hwid_hash),
            linked_ip_hash = COALESCE(excluded.linked_ip_hash, web_account_links.linked_ip_hash),
            linked_ip_prefix = COALESCE(excluded.linked_ip_prefix, web_account_links.linked_ip_prefix)
        WHERE web_account_links.web_account_id = excluded.web_account_id
        "#,
    )
    .bind(&rbx_id)
    .bind(web_account_id)
    .bind(&user_id)
    .bind(&rbx_name)
    .bind(&rbx_dn)
    .bind(now_ms)
    .bind(ticket_hwid_hash.as_deref())
    .bind(effective_ip_hash)
    .bind(effective_ip_prefix)
    .execute(&mut *tx)
    .await?;
    if link_res.rows_affected() == 0 {
        return Err(AppError::Conflict(
            "Этот профиль Roblox уже привязан к другому веб-кабинету".to_string(),
        ));
    }
    tx.commit().await?;
    let bound_uid = user_id;

    let mut alerts_changed = false;
    if let (Some(t_pref), Some(w_pref)) = (ticket_ip_prefix.as_deref(), web_ip_prefix) {
        if t_pref != w_pref && t_pref != "unknown" && w_pref != "unknown" {
            let details = format!(
                "Подтверждение привязки @{} (ID {rbx_id}) из другой подсети: оверлей={t_pref}, браузер={w_pref}, комната={}, HWID={:?}",
                rbx_name,
                ticket_room_id.as_deref().unwrap_or("unknown"),
                ticket_hwid_hash
            );
            if insert_security_alert_dedup(
                pool,
                &bound_uid,
                &rbx_name,
                &rbx_dn,
                Some(&rbx_id),
                "link_ip_mismatch",
                Some(t_pref),
                Some(w_pref),
                ticket_hwid_hash.as_deref(),
                web_ip_hash.or(ticket_ip_hash.as_deref()),
                Some(w_pref),
                None,
                None,
                &details,
                &[bound_uid.clone()],
                now_ms,
            )
            .await?
            {
                alerts_changed = true;
            }
        }
    }

    let prev_cab_cnt: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(DISTINCT web_account_id)
        FROM web_link_tickets
        WHERE roblox_user_id = ?1 AND web_account_id IS NOT NULL AND web_account_id != ?2
        "#,
    )
    .bind(&rbx_id)
    .bind(web_account_id)
    .fetch_one(pool)
    .await?;
    if prev_cab_cnt > 0 {
        let details = format!(
            "Перепривязка профиля @{} (ID {rbx_id}) между разными веб-кабинетами (текущий {web_account_id}, прежних кабинетов: {prev_cab_cnt}, HWID={:?})",
            rbx_name,
            ticket_hwid_hash
        );
        if insert_security_alert_dedup(
            pool,
            &bound_uid,
            &rbx_name,
            &rbx_dn,
            Some(&rbx_id),
            "link_cabinet_hopping",
            Some(&prev_cab_cnt.to_string()),
            Some(web_account_id),
            ticket_hwid_hash.as_deref(),
            effective_ip_hash,
            effective_ip_prefix,
            None,
            None,
            &details,
            &[bound_uid.clone()],
            now_ms,
        )
        .await?
        {
            alerts_changed = true;
        }
    }

    let hwid_rows = sqlx::query(
        r#"
        SELECT DISTINCT linked_hwid_hash
        FROM web_account_links
        WHERE web_account_id = ?1
          AND linked_hwid_hash IS NOT NULL
          AND TRIM(linked_hwid_hash) != ''
        "#,
    )
    .bind(web_account_id)
    .fetch_all(pool)
    .await?;

    let distinct_hwids: Vec<String> = hwid_rows
        .into_iter()
        .filter_map(|r| r.try_get::<String, _>("linked_hwid_hash").ok())
        .collect();
    if distinct_hwids.len() >= 2 {
        let details = format!(
            "К одному веб-кабинету ({web_account_id}) привязаны профили с разных HWID ({}): профиль @{} (ID {}, комната {})",
            distinct_hwids.join(", "),
            rbx_name,
            rbx_id,
            ticket_room_id.as_deref().unwrap_or("unknown"),
        );
        if insert_security_alert_dedup(
            pool,
            &bound_uid,
            &rbx_name,
            &rbx_dn,
            Some(&rbx_id),
            "link_cabinet_multi_hwid",
            distinct_hwids.first().map(|s| s.as_str()),
            ticket_hwid_hash.as_deref(),
            ticket_hwid_hash.as_deref(),
            effective_ip_hash,
            effective_ip_prefix,
            None,
            None,
            &details,
            &[bound_uid.clone()],
            now_ms,
        )
        .await?
        {
            alerts_changed = true;
        }
    }

    Ok((bound_uid, alerts_changed))
}

#[allow(dead_code)]
pub async fn create_web_to_overlay_code(
    pool: &SqlitePool,
    web_account_id: &str,
    secret_hash: &str,
    ttl_ms: i64,
) -> Result<i64, AppError> {
    let id = Uuid::new_v4().to_string();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let expires_at = now_ms + ttl_ms;
    let _ = sqlx::query(
        "UPDATE web_link_tickets SET consumed = 1 WHERE flow = 'web_to_overlay' AND web_account_id = ?1 AND consumed = 0",
    )
    .bind(web_account_id)
    .execute(pool)
    .await;

    sqlx::query(
        r#"
        INSERT INTO web_link_tickets (
            id, flow, secret_hash, confirm_code, user_id, roblox_user_id, roblox_username,
            roblox_display_name, web_account_id, attempts, expires_at, consumed, created_at
        ) VALUES (?1, 'web_to_overlay', ?2, NULL, NULL, NULL, NULL, NULL, ?3, 0, ?4, 0, ?5)
        "#,
    )
    .bind(&id)
    .bind(secret_hash)
    .bind(web_account_id)
    .bind(expires_at)
    .bind(now_ms)
    .execute(pool)
    .await?;

    Ok(expires_at)
}

#[allow(dead_code)]
pub async fn redeem_web_to_overlay_code(
    pool: &SqlitePool,
    secret_hash: &str,
    user_id: &str,
    roblox_user_id: &str,
    roblox_username: &str,
    roblox_display_name: &str,
) -> Result<String, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let row = sqlx::query(
        r#"
        SELECT id, web_account_id, expires_at, consumed
        FROM web_link_tickets
        WHERE secret_hash = ?1 AND flow = 'web_to_overlay'
        LIMIT 1
        "#,
    )
    .bind(secret_hash)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::BadRequest("Неверный или устаревший код привязки".to_string()))?;

    let id: String = row.try_get("id")?;
    let consumed_i: i64 = row.try_get("consumed")?;
    let expires_at: i64 = row.try_get("expires_at")?;
    if consumed_i != 0 || expires_at < now_ms {
        return Err(AppError::BadRequest(
            "Код привязки истёк или уже использован".to_string(),
        ));
    }

    let web_account_id = row
        .try_get::<Option<String>, _>("web_account_id")?
        .ok_or_else(|| AppError::BadRequest("Код не привязан к кабинету".to_string()))?;

    let upd = sqlx::query("UPDATE web_link_tickets SET consumed = 1 WHERE id = ?1 AND consumed = 0")
        .bind(&id)
        .execute(pool)
        .await?;
    if upd.rows_affected() == 0 {
        return Err(AppError::BadRequest("Код уже использован".to_string()));
    }

    if let Err(err) = bind_roblox_profile_to_web_account(
        pool,
        &web_account_id,
        roblox_user_id,
        roblox_username,
        roblox_display_name,
        "overlay_code",
        Some(user_id),
    )
    .await
    {
        let _ = sqlx::query("UPDATE web_link_tickets SET consumed = 0 WHERE id = ?1")
            .bind(&id)
            .execute(pool)
            .await;
        return Err(err);
    }

    Ok(web_account_id)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManualLinkRequestWebView {
    pub id: String,
    pub roblox_username: String,
    pub phrase: String,
    pub contact: Option<String>,
    pub status: String,
    pub resolved_roblox_user_id: Option<String>,
    pub resolved_roblox_username: Option<String>,
    pub admin_note: Option<String>,
    pub created_at: i64,
    pub reviewed_at: Option<i64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManualLinkRequestAdminView {
    pub id: String,
    pub web_account_id: String,
    pub cabinet_email: Option<String>,
    pub cabinet_display_name: String,
    pub linked_profiles_count: i64,
    pub roblox_username: String,
    pub phrase: String,
    pub contact: Option<String>,
    pub status: String,
    pub resolved_roblox_user_id: Option<String>,
    pub resolved_roblox_username: Option<String>,
    pub created_at: i64,
}

pub async fn create_manual_link_request(
    pool: &SqlitePool,
    web_account_id: &str,
    roblox_username: &str,
    phrase: &str,
    contact: Option<&str>,
) -> Result<ManualLinkRequestWebView, AppError> {
    let pending_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM web_manual_link_requests WHERE web_account_id = ?1 AND status = 'pending'",
    )
    .bind(web_account_id)
    .fetch_one(pool)
    .await?;

    if pending_count >= 1 {
        return Err(AppError::Conflict(
            "У вас уже есть активная заявка на проверке. Дождитесь решения или отмените её."
                .to_string(),
        ));
    }

    let already_linked: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM web_account_links WHERE web_account_id = ?1 AND LOWER(roblox_username) = LOWER(?2) LIMIT 1",
    )
    .bind(web_account_id)
    .bind(roblox_username)
    .fetch_optional(pool)
    .await?;

    if already_linked.is_some() {
        return Err(AppError::Conflict(
            "Этот профиль Roblox уже привязан к вашему кабинету.".to_string(),
        ));
    }

    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().timestamp_millis();
    let contact_owned = contact.map(|s| s.to_string());

    sqlx::query(
        r#"
        INSERT INTO web_manual_link_requests
            (id, web_account_id, roblox_username, phrase, contact, status, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)
        "#,
    )
    .bind(&id)
    .bind(web_account_id)
    .bind(roblox_username)
    .bind(phrase)
    .bind(&contact_owned)
    .bind(now)
    .execute(pool)
    .await?;

    Ok(ManualLinkRequestWebView {
        id,
        roblox_username: roblox_username.to_string(),
        phrase: phrase.to_string(),
        contact: contact_owned,
        status: "pending".to_string(),
        resolved_roblox_user_id: None,
        resolved_roblox_username: None,
        admin_note: None,
        created_at: now,
        reviewed_at: None,
    })
}

pub async fn list_user_manual_link_requests(
    pool: &SqlitePool,
    web_account_id: &str,
) -> Result<Vec<ManualLinkRequestWebView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT id, roblox_username, phrase, contact, status,
               resolved_roblox_user_id, resolved_roblox_username,
               admin_note, created_at, reviewed_at
        FROM web_manual_link_requests
        WHERE web_account_id = ?1
        ORDER BY created_at DESC
        LIMIT 10
        "#,
    )
    .bind(web_account_id)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(ManualLinkRequestWebView {
            id: row.try_get("id")?,
            roblox_username: row.try_get("roblox_username")?,
            phrase: row.try_get("phrase")?,
            contact: row.try_get("contact")?,
            status: row.try_get("status")?,
            resolved_roblox_user_id: row.try_get("resolved_roblox_user_id")?,
            resolved_roblox_username: row.try_get("resolved_roblox_username")?,
            admin_note: row.try_get("admin_note")?,
            created_at: row.try_get("created_at")?,
            reviewed_at: row.try_get("reviewed_at")?,
        });
    }
    Ok(out)
}

pub async fn cancel_user_manual_link_request(
    pool: &SqlitePool,
    web_account_id: &str,
    request_id: &str,
) -> Result<(), AppError> {
    let res = sqlx::query(
        "DELETE FROM web_manual_link_requests WHERE id = ?1 AND web_account_id = ?2 AND status = 'pending'",
    )
    .bind(request_id)
    .bind(web_account_id)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "Активная заявка не найдена".to_string(),
        ));
    }
    Ok(())
}

pub async fn list_pending_manual_link_requests(
    pool: &SqlitePool,
) -> Result<Vec<ManualLinkRequestAdminView>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT r.id, r.web_account_id, r.roblox_username, r.phrase, r.contact, r.status,
               r.resolved_roblox_user_id, r.resolved_roblox_username, r.created_at,
               wa.email AS cabinet_email,
               wa.display_name AS cabinet_display_name,
               (SELECT COUNT(*) FROM web_account_links wrp WHERE wrp.web_account_id = r.web_account_id) AS linked_profiles_count
        FROM web_manual_link_requests r
        INNER JOIN web_accounts wa ON wa.id = r.web_account_id
        WHERE r.status = 'pending'
        ORDER BY r.created_at ASC
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(ManualLinkRequestAdminView {
            id: row.try_get("id")?,
            web_account_id: row.try_get("web_account_id")?,
            cabinet_email: row.try_get("cabinet_email")?,
            cabinet_display_name: row.try_get("cabinet_display_name")?,
            linked_profiles_count: row.try_get("linked_profiles_count")?,
            roblox_username: row.try_get("roblox_username")?,
            phrase: row.try_get("phrase")?,
            contact: row.try_get("contact")?,
            status: row.try_get("status")?,
            resolved_roblox_user_id: row.try_get("resolved_roblox_user_id")?,
            resolved_roblox_username: row.try_get("resolved_roblox_username")?,
            created_at: row.try_get("created_at")?,
        });
    }
    Ok(out)
}

pub async fn approve_manual_link_request(
    pool: &SqlitePool,
    request_id: &str,
    roblox_user_id: &str,
    resolved_username: Option<&str>,
    resolved_display_name: Option<&str>,
    reviewed_by: &str,
) -> Result<(String, String), AppError> {
    let row = sqlx::query(
        "SELECT web_account_id, roblox_username, status FROM web_manual_link_requests WHERE id = ?1",
    )
    .bind(request_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Заявка не найдена".to_string()))?;

    let status: String = row.try_get("status")?;
    if status != "pending" {
        return Err(AppError::Conflict("Заявка уже обработана".to_string()));
    }

    let web_account_id: String = row.try_get("web_account_id")?;
    let submitted_username: String = row.try_get("roblox_username")?;

    if let Some(reason) =
        check_global_ban(pool, None, Some(roblox_user_id), None, None).await?
    {
        return Err(AppError::Forbidden(format!(
            "Этот Roblox ID заблокирован: {reason}"
        )));
    }

    let final_username = resolved_username
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&submitted_username);
    let final_display = resolved_display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(final_username);

    let linked_user_id = bind_roblox_profile_to_web_account(
        pool,
        &web_account_id,
        roblox_user_id,
        final_username,
        final_display,
        "manual",
        None,
    )
    .await?;

    let now = chrono::Utc::now().timestamp_millis();
    sqlx::query(
        r#"
        UPDATE web_manual_link_requests
        SET status = 'approved',
            resolved_roblox_user_id = ?2,
            resolved_roblox_username = ?3,
            admin_note = NULL,
            reviewed_at = ?4,
            reviewed_by = ?5
        WHERE id = ?1 AND status = 'pending'
        "#,
    )
    .bind(request_id)
    .bind(roblox_user_id)
    .bind(final_username)
    .bind(now)
    .bind(reviewed_by)
    .execute(pool)
    .await?;

    Ok((web_account_id, linked_user_id))
}

pub async fn reject_manual_link_request(
    pool: &SqlitePool,
    request_id: &str,
    admin_note: Option<&str>,
    reviewed_by: &str,
) -> Result<(), AppError> {
    let now = chrono::Utc::now().timestamp_millis();
    let note = admin_note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(240).collect::<String>());

    let res = sqlx::query(
        r#"
        UPDATE web_manual_link_requests
        SET status = 'rejected',
            admin_note = ?2,
            reviewed_at = ?3,
            reviewed_by = ?4
        WHERE id = ?1 AND status = 'pending'
        "#,
    )
    .bind(request_id)
    .bind(note)
    .bind(now)
    .bind(reviewed_by)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        let exists: Option<String> =
            sqlx::query_scalar("SELECT status FROM web_manual_link_requests WHERE id = ?1")
                .bind(request_id)
                .fetch_optional(pool)
                .await?;
        return match exists {
            None => Err(AppError::NotFound("Заявка не найдена".to_string())),
            Some(_) => Err(AppError::Conflict("Заявка уже обработана".to_string())),
        };
    }

    Ok(())
}

async fn load_linked_profiles_for_account(
    pool: &SqlitePool,
    web_account_id: &str,
    presence: &OnlinePresenceSets,
) -> Result<Vec<AdminWebAccountLinkedProfile>, AppError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let rows = sqlx::query(
        r#"
        SELECT
            wal.user_id,
            wal.roblox_user_id,
            wal.roblox_username,
            wal.roblox_display_name,
            wal.link_method,
            wal.linked_at,
            wal.linked_hwid_hash,
            wal.linked_ip_prefix,
            u.last_ip_hash,
            u.last_hwid_hash,
            u.active_badge,
            COALESCE(u.hide_verification, 0) AS hide_verification,
            u.custom_prefix,
            u.custom_prefix_color,
            u.custom_nick,
            u.custom_suffix,
            u.custom_suffix_color,
            u.role_color,
            (
                SELECT v.note FROM verified_external_ids v
                WHERE v.external_user_id = wal.roblox_user_id
                LIMIT 1
            ) AS verified_note,
            CASE
                WHEN EXISTS (
                    SELECT 1 FROM external_links el
                    WHERE el.user_id = wal.user_id OR el.external_user_id = wal.roblox_user_id
                ) THEN 1
                WHEN EXISTS (
                    SELECT 1 FROM verified_external_ids v
                    WHERE v.external_user_id = wal.roblox_user_id
                ) THEN 1
                ELSE 0
            END AS is_verif
        FROM web_account_links wal
        LEFT JOIN users u ON u.id = wal.user_id
        WHERE wal.web_account_id = ?1
        ORDER BY wal.linked_at ASC
        "#,
    )
    .bind(web_account_id)
    .fetch_all(pool)
    .await?;

    let mut profiles = Vec::with_capacity(rows.len());
    for r in rows {
        let uid: String = r.try_get("user_id")?;
        let rbx_id: String = r.try_get("roblox_user_id")?;
        let last_ip: Option<String> = r.try_get("last_ip_hash")?;
        let last_hwid: Option<String> = r.try_get("last_hwid_hash")?;
        let linked_hwid_hash: Option<String> = r.try_get::<Option<String>, _>("linked_hwid_hash")?.or_else(|| last_hwid.clone());
        let linked_ip_prefix: Option<String> = r.try_get("linked_ip_prefix")?;
        let is_verif: i64 = r.try_get("is_verif")?;
        let hide_verif: i64 = r.try_get("hide_verification")?;

        let is_banned = sqlx::query(
            r#"
            SELECT 1 FROM global_bans
            WHERE (expires_at IS NULL OR expires_at > ?1)
              AND (
                  user_id = ?2
                  OR external_user_id = ?3
                  OR (?4 IS NOT NULL AND ip_hash = ?4)
                  OR (?5 IS NOT NULL AND hwid_hash = ?5)
              )
            LIMIT 1
            "#,
        )
        .bind(now_ms)
        .bind(&uid)
        .bind(&rbx_id)
        .bind(last_ip.as_deref())
        .bind(last_hwid.as_deref())
        .fetch_optional(pool)
        .await?
        .is_some();

        let is_online = presence.online_ids.contains(&uid);
        let in_game = presence.in_game_ids.contains(&uid);
        let web_online = !is_online && presence.web_online_user_ids.contains(&uid);
        profiles.push(AdminWebAccountLinkedProfile {
            is_online,
            in_game,
            web_online,
            user_id: uid,
            roblox_user_id: rbx_id,
            roblox_username: r.try_get("roblox_username")?,
            roblox_display_name: r.try_get("roblox_display_name")?,
            link_method: r.try_get("link_method")?,
            linked_at: r.try_get("linked_at")?,
            verified: is_verif != 0,
            verified_note: r.try_get("verified_note")?,
            hide_verification: hide_verif != 0,
            active_badge: r.try_get("active_badge")?,
            is_banned,
            custom_prefix: r.try_get("custom_prefix")?,
            custom_prefix_color: r.try_get("custom_prefix_color")?,
            custom_nick: r.try_get("custom_nick")?,
            custom_suffix: r.try_get("custom_suffix")?,
            custom_suffix_color: r.try_get("custom_suffix_color")?,
            role_color: r.try_get("role_color")?,
            linked_hwid_hash,
            linked_ip_prefix,
        });
    }
    Ok(profiles)
}

fn web_account_item_from_row(
    r: &sqlx::sqlite::SqliteRow,
    linked_profiles: Vec<AdminWebAccountLinkedProfile>,
    presence: &OnlinePresenceSets,
) -> Result<AdminWebAccountItem, AppError> {
    let id: String = r.try_get("id")?;
    let google_sub: Option<String> = r.try_get("google_sub")?;
    let pw_hash: Option<String> = r.try_get("password_hash")?;
    let can_hide: i64 = r.try_get("can_hide_server").unwrap_or(0);
    let is_web_online = presence.web_online_account_ids.contains(&id);
    Ok(AdminWebAccountItem {
        id,
        email: r.try_get("email")?,
        display_name: r.try_get("display_name")?,
        has_google: google_sub.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
        has_password: pw_hash.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
        can_hide_server: can_hide != 0,
        is_web_online,
        created_at: r.try_get("created_at")?,
        last_login_at: r.try_get("last_login_at")?,
        pending_requests_count: r.try_get("pending_requests_count")?,
        linked_profiles,
    })
}

pub async fn list_web_accounts_paginated(
    pool: &SqlitePool,
    query: &str,
    sort: &str,
    page: i64,
    page_size: i64,
    presence: &OnlinePresenceSets,
) -> Result<AdminWebAccountsPage, AppError> {
    let q = query.trim();
    let pattern = format!("%{q}%");
    let page = page.max(1);
    let page_size = page_size.clamp(1, 100);
    let offset = (page - 1) * page_size;

    let total: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM web_accounts wa
        WHERE (?1 = ''
               OR wa.id = ?1
               OR COALESCE(wa.email, '') LIKE ?2
               OR wa.display_name LIKE ?2
               OR EXISTS (
                   SELECT 1 FROM web_account_links wal
                   WHERE wal.web_account_id = wa.id
                     AND (wal.roblox_username LIKE ?2
                          OR wal.roblox_display_name LIKE ?2
                          OR wal.roblox_user_id = ?1
                          OR wal.user_id = ?1)
               ))
        "#,
    )
    .bind(q)
    .bind(&pattern)
    .fetch_one(pool)
    .await?;

    let order_clause = match sort.trim() {
        "newest" => "wa.created_at DESC",
        "oldest" => "wa.created_at ASC",
        "linked_count" => "linked_count DESC, wa.last_login_at DESC",
        "name" => "LOWER(wa.display_name) ASC, wa.last_login_at DESC",
        _ => "wa.last_login_at DESC, wa.created_at DESC",
    };

    let sql = format!(
        r#"
        SELECT
            wa.id,
            wa.email,
            wa.google_sub,
            wa.password_hash,
            wa.can_hide_server,
            wa.display_name,
            wa.created_at,
            wa.last_login_at,
            (SELECT COUNT(*) FROM web_account_links wal WHERE wal.web_account_id = wa.id) AS linked_count,
            (SELECT COUNT(*) FROM web_manual_link_requests r WHERE r.web_account_id = wa.id AND r.status = 'pending') AS pending_requests_count
        FROM web_accounts wa
        WHERE (?1 = ''
               OR wa.id = ?1
               OR COALESCE(wa.email, '') LIKE ?2
               OR wa.display_name LIKE ?2
               OR EXISTS (
                   SELECT 1 FROM web_account_links wal
                   WHERE wal.web_account_id = wa.id
                     AND (wal.roblox_username LIKE ?2
                          OR wal.roblox_display_name LIKE ?2
                          OR wal.roblox_user_id = ?1
                          OR wal.user_id = ?1)
               ))
        ORDER BY {order_clause}
        LIMIT ?3 OFFSET ?4
        "#
    );

    let rows = sqlx::query(&sql)
        .bind(q)
        .bind(&pattern)
        .bind(page_size)
        .bind(offset)
        .fetch_all(pool)
        .await?;

    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let account_id: String = r.try_get("id")?;
        let linked_profiles =
            load_linked_profiles_for_account(pool, &account_id, presence).await?;
        items.push(web_account_item_from_row(&r, linked_profiles, presence)?);
    }

    Ok(AdminWebAccountsPage {
        items,
        total,
        page,
        page_size,
    })
}

pub async fn fetch_web_account_detail(
    pool: &SqlitePool,
    account_id: &str,
    presence: &OnlinePresenceSets,
) -> Result<Option<AdminWebAccountDetail>, AppError> {
    let row = sqlx::query(
        r#"
        SELECT
            wa.id,
            wa.email,
            wa.google_sub,
            wa.password_hash,
            wa.can_hide_server,
            wa.display_name,
            wa.created_at,
            wa.last_login_at,
            (SELECT COUNT(*) FROM web_manual_link_requests r WHERE r.web_account_id = wa.id AND r.status = 'pending') AS pending_requests_count
        FROM web_accounts wa
        WHERE wa.id = ?1
        LIMIT 1
        "#,
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };

    let linked_profiles =
        load_linked_profiles_for_account(pool, account_id, presence).await?;
    let account = web_account_item_from_row(&r, linked_profiles, presence)?;

    let req_rows = sqlx::query(
        r#"
        SELECT id, roblox_username, status, resolved_roblox_user_id, admin_note, created_at, reviewed_at
        FROM web_manual_link_requests
        WHERE web_account_id = ?1
        ORDER BY created_at DESC
        LIMIT 25
        "#,
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;

    let mut manual_requests = Vec::with_capacity(req_rows.len());
    for rr in req_rows {
        manual_requests.push(AdminWebAccountManualRequest {
            id: rr.try_get("id")?,
            roblox_username: rr.try_get("roblox_username")?,
            status: rr.try_get("status")?,
            resolved_roblox_user_id: rr.try_get("resolved_roblox_user_id")?,
            admin_note: rr.try_get("admin_note")?,
            created_at: rr.try_get("created_at")?,
            reviewed_at: rr.try_get("reviewed_at")?,
        });
    }

    Ok(Some(AdminWebAccountDetail {
        account,
        manual_requests,
    }))
}

pub async fn update_web_account_display_name(
    pool: &SqlitePool,
    account_id: &str,
    raw_display_name: &str,
) -> Result<String, AppError> {
    let clean = sanitize_display_name(raw_display_name).ok_or_else(|| {
        AppError::BadRequest("Введите корректное имя аккаунта (от 1 до 32 символов)".to_string())
    })?;
    let res = sqlx::query("UPDATE web_accounts SET display_name = ?2 WHERE id = ?1")
        .bind(account_id)
        .bind(&clean)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("Веб-аккаунт не найден".to_string()));
    }
    Ok(clean)
}

pub async fn resolve_dm_target_user(
    pool: &SqlitePool,
    config: &AppConfig,
    raw_query: &str,
    requester_id: &str,
) -> Result<Option<UserSummary>, AppError> {
    let q = raw_query.trim().trim_start_matches('@').trim();
    if q.is_empty() || q.chars().count() > 64 {
        return Ok(None);
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let row = sqlx::query(
        r#"
        SELECT u.id
        FROM users u
        LEFT JOIN external_links el ON el.user_id = u.id
        WHERE u.id != ?2
          AND (
              LOWER(COALESCE(el.external_username, '')) = LOWER(?1)
              OR LOWER(COALESCE(u.log_external_username, '')) = LOWER(?1)
              OR LOWER(u.username) = LOWER(?1)
              OR LOWER(COALESCE(u.custom_nick, '')) = LOWER(?1)
              OR LOWER(u.display_name) = LOWER(?1)
          )
          AND NOT EXISTS (
              SELECT 1 FROM global_bans b
              WHERE (b.expires_at IS NULL OR b.expires_at > ?3)
                AND (
                    b.user_id = u.id
                    OR (COALESCE(el.external_user_id, u.log_external_user_id) IS NOT NULL
                        AND b.external_user_id = COALESCE(el.external_user_id, u.log_external_user_id))
                )
          )
        ORDER BY
            CASE
                WHEN LOWER(COALESCE(el.external_username, '')) = LOWER(?1) THEN 0
                WHEN LOWER(COALESCE(u.log_external_username, '')) = LOWER(?1) THEN 1
                WHEN LOWER(u.username) = LOWER(?1) THEN 2
                WHEN LOWER(COALESCE(u.custom_nick, '')) = LOWER(?1) THEN 3
                ELSE 4
            END,
            CASE WHEN u.last_seen_at IS NULL THEN 1 ELSE 0 END ASC,
            COALESCE(u.last_seen_at, 0) DESC,
            u.created_at DESC
        LIMIT 1
        "#,
    )
    .bind(q)
    .bind(requester_id)
    .bind(now_ms)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };
    let uid: String = r.try_get("id")?;
    let Some(mut summary) = fetch_user_summary(pool, config, &uid, None).await? else {
        return Ok(None);
    };
    summary.badges.clear();
    summary.can_hide_server = false;
    Ok(Some(summary))
}

pub async fn list_recent_link_tickets_for_admin(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<AdminLinkTicketAuditRow>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT id, user_id, roblox_user_id, roblox_username, web_account_id,
               hwid_hash, ip_prefix, room_id, consumed, attempts,
               created_at, confirmed_at, expires_at
        FROM web_link_tickets
        WHERE flow = 'overlay_to_web'
        ORDER BY created_at DESC
        LIMIT ?1
        "#,
    )
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(AdminLinkTicketAuditRow {
            id: r.try_get("id")?,
            user_id: r.try_get("user_id")?,
            roblox_user_id: r.try_get("roblox_user_id")?,
            roblox_username: r.try_get("roblox_username")?,
            web_account_id: r.try_get("web_account_id")?,
            hwid_hash: r.try_get("hwid_hash")?,
            ip_prefix: r.try_get("ip_prefix")?,
            room_id: r.try_get("room_id")?,
            consumed: r.try_get::<i64, _>("consumed")? != 0,
            attempts: r.try_get("attempts")?,
            created_at: r.try_get("created_at")?,
            confirmed_at: r.try_get("confirmed_at")?,
            expires_at: r.try_get("expires_at")?,
        });
    }
    Ok(out)
}

pub async fn list_user_ids_for_web_account(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<Vec<String>, AppError> {
    let user_ids: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT u.id
        FROM web_account_links wal
        LEFT JOIN external_links el ON el.external_user_id = wal.roblox_user_id
        JOIN users u ON u.id = wal.user_id
            OR (el.user_id IS NOT NULL AND u.id = el.user_id)
        WHERE wal.web_account_id = ?1
        "#,
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    Ok(user_ids)
}

pub async fn set_web_account_hide_server(
    pool: &SqlitePool,
    account_id: &str,
    enabled: bool,
) -> Result<Vec<String>, AppError> {
    let res = sqlx::query("UPDATE web_accounts SET can_hide_server = ?2 WHERE id = ?1")
        .bind(account_id)
        .bind(if enabled { 1_i64 } else { 0_i64 })
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("Веб-аккаунт не найден".to_string()));
    }
    list_user_ids_for_web_account(pool, account_id).await
}

pub async fn find_local_roblox_profile(
    pool: &SqlitePool,
    roblox_username: Option<&str>,
    existing_user_id: Option<&str>,
) -> Result<Option<(String, String, String, String)>, AppError> {
    if let Some(uid) = existing_user_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(row) = sqlx::query(
            r#"
            SELECT u.id,
                   COALESCE(el.external_user_id, u.log_external_user_id) AS rbx_id,
                   COALESCE(el.external_username, u.log_external_username, u.username) AS rbx_name,
                   u.display_name
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE u.id = ?1
            LIMIT 1
            "#,
        )
        .bind(uid)
        .fetch_optional(pool)
        .await?
        {
            let rbx_id: Option<String> = row.try_get("rbx_id")?;
            if let Some(ext) = rbx_id.filter(|s| !s.trim().is_empty()) {
                return Ok(Some((
                    row.try_get("id")?,
                    ext,
                    row.try_get("rbx_name")?,
                    row.try_get("display_name")?,
                )));
            }
        }
    }

    if let Some(uname) = roblox_username.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(row) = sqlx::query(
            r#"
            SELECT u.id,
                   COALESCE(el.external_user_id, u.log_external_user_id) AS rbx_id,
                   COALESCE(el.external_username, u.log_external_username, u.username) AS rbx_name,
                   u.display_name
            FROM users u
            LEFT JOIN external_links el ON el.user_id = u.id
            WHERE COALESCE(el.external_user_id, u.log_external_user_id) IS NOT NULL
              AND (LOWER(u.log_external_username) = LOWER(?1)
                   OR LOWER(el.external_username) = LOWER(?1)
                   OR LOWER(u.username) = LOWER(?1))
            LIMIT 1
            "#,
        )
        .bind(uname)
        .fetch_optional(pool)
        .await?
        {
            let rbx_id: Option<String> = row.try_get("rbx_id")?;
            if let Some(ext) = rbx_id.filter(|s| !s.trim().is_empty()) {
                return Ok(Some((
                    row.try_get("id")?,
                    ext,
                    row.try_get("rbx_name")?,
                    row.try_get("display_name")?,
                )));
            }
        }
    }

    Ok(None)
}

#[allow(clippy::too_many_arguments)]
pub async fn admin_create_or_link_roblox_account(
    pool: &SqlitePool,
    roblox_user_id: &str,
    roblox_username: &str,
    roblox_display_name: &str,
    web_account_id: Option<&str>,
    preferred_user_id: Option<&str>,
    custom_prefix: Option<&str>,
    custom_prefix_color: Option<&str>,
    custom_nick: Option<&str>,
    role_color: Option<&str>,
) -> Result<(String, Option<String>), AppError> {
    let clean_rbx_id = roblox_user_id.trim();
    if clean_rbx_id.is_empty() || !clean_rbx_id.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::BadRequest(
            "Укажите корректный числовой Roblox ID".to_string(),
        ));
    }
    let clean_uname = roblox_username.trim();
    if clean_uname.is_empty() {
        return Err(AppError::BadRequest("Укажите никнейм Roblox".to_string()));
    }
    let clean_dn = if roblox_display_name.trim().is_empty() {
        clean_uname
    } else {
        roblox_display_name.trim()
    };

    let clean_web_id = web_account_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(wid) = clean_web_id {
        if get_web_account_by_id(pool, wid).await?.is_none() {
            return Err(AppError::NotFound("Выбранный веб-кабинет не найден".to_string()));
        }
    }

    let user_id = match clean_web_id {
        Some(wid) => {
            bind_roblox_profile_to_web_account(
                pool,
                wid,
                clean_rbx_id,
                clean_uname,
                clean_dn,
                "admin",
                preferred_user_id,
            )
            .await?
        }
        None => {
            if let Some(uid) = preferred_user_id.map(str::trim).filter(|s| !s.is_empty()) {
                uid.to_string()
            } else {
                resolve_or_create_user_for_roblox(pool, clean_rbx_id, clean_uname, clean_dn).await?
            }
        }
    };

    if let Some(pref_raw) = custom_prefix.map(str::trim).filter(|s| !s.is_empty()) {
        let pref = sanitize_custom_tag(pref_raw, 24).ok_or_else(|| {
            AppError::BadRequest("Некорректный префикс (1..24 символов)".to_string())
        })?;
        let pref_col = custom_prefix_color
            .and_then(|s| validate_nick_color(s))
            .unwrap_or_else(|| "#FFFFFF".to_string());
        sqlx::query("UPDATE users SET custom_prefix = ?2, custom_prefix_color = ?3 WHERE id = ?1")
            .bind(&user_id)
            .bind(&pref)
            .bind(&pref_col)
            .execute(pool)
            .await?;
    }

    if let Some(cnick_raw) = custom_nick.map(str::trim).filter(|s| !s.is_empty()) {
        let cnick = sanitize_display_name(cnick_raw).ok_or_else(|| {
            AppError::BadRequest("Некорректный кастомный ник (1..32 символов)".to_string())
        })?;
        sqlx::query("UPDATE users SET custom_nick = ?2 WHERE id = ?1")
            .bind(&user_id)
            .bind(&cnick)
            .execute(pool)
            .await?;
    }

    if let Some(rcol_raw) = role_color.map(str::trim).filter(|s| !s.is_empty()) {
        let rcol = validate_nick_color(rcol_raw).ok_or_else(|| {
            AppError::BadRequest("Некорректный цвет ника".to_string())
        })?;
        sqlx::query("UPDATE users SET role_color = ?2 WHERE id = ?1")
            .bind(&user_id)
            .bind(&rcol)
            .execute(pool)
            .await?;
    }

    Ok((user_id, clean_web_id.map(str::to_string)))
}

async fn load_group_summary_inner(
    pool: &SqlitePool,
    config: &AppConfig,
    group_id: &str,
    online_ids: &HashSet<String>,
) -> Result<Option<GroupSummary>, AppError> {
    let Some(grow) = sqlx::query(
        "SELECT id, title, owner_user_id, last_message_at FROM group_chats WHERE id = ?1",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let id: String = grow.try_get("id")?;
    let title: String = grow.try_get("title")?;
    let owner_user_id: String = grow.try_get("owner_user_id")?;
    let last_message_at: i64 = grow.try_get("last_message_at")?;

    let mrows = sqlx::query(
        "SELECT user_id, joined_at FROM group_members WHERE group_id = ?1 AND status = 'accepted' ORDER BY joined_at ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;

    let member_ids: Vec<String> = mrows
        .iter()
        .filter_map(|r| r.try_get::<String, _>("user_id").ok())
        .collect();
    let summaries = fetch_public_user_summaries(pool, config, &member_ids, None).await?;
    let summary_map: HashMap<String, UserSummary> =
        summaries.into_iter().map(|u| (u.id.clone(), u)).collect();

    let mut members = Vec::with_capacity(mrows.len());
    let mut online_count = 0_u32;
    for r in mrows {
        let uid: String = r.try_get("user_id")?;
        let joined_at: i64 = r.try_get("joined_at")?;
        let Some(user) = summary_map.get(&uid).cloned() else {
            continue;
        };
        let is_online = online_ids.contains(&uid);
        if is_online {
            online_count += 1;
        }
        members.push(GroupMemberInfo {
            is_owner: uid == owner_user_id,
            is_online,
            joined_at,
            user,
        });
    }
    members.sort_by(|a, b| {
        b.is_online
            .cmp(&a.is_online)
            .then_with(|| b.is_owner.cmp(&a.is_owner))
            .then_with(|| {
                a.user
                    .display_name
                    .to_ascii_lowercase()
                    .cmp(&b.user.display_name.to_ascii_lowercase())
            })
    });

    Ok(Some(GroupSummary {
        room_id: format!("group:{id}"),
        id,
        title,
        owner_user_id,
        members,
        online_count,
        last_message_at,
    }))
}

pub async fn get_group_summary_for_member(
    pool: &SqlitePool,
    config: &AppConfig,
    group_id: &str,
    requester_user_id: &str,
    online_ids: &HashSet<String>,
) -> Result<GroupSummary, AppError> {
    let accepted = sqlx::query(
        "SELECT 1 FROM group_members WHERE group_id = ?1 AND user_id = ?2 AND status = 'accepted'",
    )
    .bind(group_id)
    .bind(requester_user_id)
    .fetch_optional(pool)
    .await?;
    if accepted.is_none() {
        return Err(AppError::Forbidden(
            "Вы не являетесь участником этой группы".to_string(),
        ));
    }
    load_group_summary_inner(pool, config, group_id, online_ids)
        .await?
        .ok_or_else(|| AppError::NotFound("Группа не найдена".to_string()))
}

pub async fn create_group_chat(
    pool: &SqlitePool,
    config: &AppConfig,
    owner_user_id: &str,
    raw_title: &str,
    invite_queries: &[String],
    online_ids: &HashSet<String>,
) -> Result<(GroupSummary, Vec<(String, GroupInviteInfo)>), AppError> {
    let title = sanitize_group_title(raw_title).ok_or_else(|| {
        AppError::BadRequest("Название группы должно быть от 2 до 24 символов".to_string())
    })?;

    let mut seen_targets = HashSet::new();
    seen_targets.insert(owner_user_id.to_string());

    let mut inviter = fetch_user_summary(pool, config, owner_user_id, None)
        .await?
        .ok_or_else(|| AppError::Unauthorized("User not found".to_string()))?;
    inviter.badges.clear();
    inviter.can_hide_server = false;

    let mut resolved_targets = Vec::new();
    for q in invite_queries.iter().take(MAX_GROUP_MEMBERS.saturating_sub(1)) {
        if let Ok(Some(target)) = resolve_dm_target_user(pool, config, q, owner_user_id).await {
            if seen_targets.insert(target.id.clone()) {
                resolved_targets.push(target);
            }
        }
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    let group_id = Uuid::new_v4().simple().to_string();

    let mut tx = pool.begin().await?;
    let existing_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM group_members WHERE user_id = ?1 AND status = 'accepted'",
    )
    .bind(owner_user_id)
    .fetch_one(&mut *tx)
    .await?;
    if existing_count >= MAX_GROUPS_PER_USER as i64 {
        return Err(AppError::BadRequest(format!(
            "Можно состоять максимум в {MAX_GROUPS_PER_USER} группах"
        )));
    }

    sqlx::query(
        "INSERT INTO group_chats (id, title, owner_user_id, created_at, last_message_at) VALUES (?1, ?2, ?3, ?4, ?4)",
    )
    .bind(&group_id)
    .bind(&title)
    .bind(owner_user_id)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO group_members (group_id, user_id, status, invited_by, joined_at) VALUES (?1, ?2, 'accepted', ?2, ?3)",
    )
    .bind(&group_id)
    .bind(owner_user_id)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    let mut pending_invites = Vec::new();
    for target in resolved_targets {
        let _ = sqlx::query(
            "INSERT OR IGNORE INTO group_members (group_id, user_id, status, invited_by, joined_at) VALUES (?1, ?2, 'pending', ?3, ?4)",
        )
        .bind(&group_id)
        .bind(&target.id)
        .bind(owner_user_id)
        .bind(now_ms)
        .execute(&mut *tx)
        .await;

        pending_invites.push((
            target.id.clone(),
            GroupInviteInfo {
                invite_id: format!("{group_id}:{}", target.id),
                group_id: group_id.clone(),
                group_title: title.clone(),
                inviter: inviter.clone(),
                member_count: 1,
                created_at: now_ms,
            },
        ));
    }
    tx.commit().await?;

    let summary = load_group_summary_inner(pool, config, &group_id, online_ids)
        .await?
        .ok_or_else(|| AppError::Internal("Failed to load created group".to_string()))?;
    Ok((summary, pending_invites))
}

pub async fn invite_user_to_group(
    pool: &SqlitePool,
    config: &AppConfig,
    group_id: &str,
    inviter_user_id: &str,
    raw_query: &str,
) -> Result<(String, String, GroupInviteInfo), AppError> {
    let accepted = sqlx::query(
        "SELECT 1 FROM group_members WHERE group_id = ?1 AND user_id = ?2 AND status = 'accepted'",
    )
    .bind(group_id)
    .bind(inviter_user_id)
    .fetch_optional(pool)
    .await?;
    if accepted.is_none() {
        return Err(AppError::Forbidden(
            "Только участники группы могут отправлять приглашения".to_string(),
        ));
    }

    let Some(grow) = sqlx::query("SELECT title FROM group_chats WHERE id = ?1")
        .bind(group_id)
        .fetch_optional(pool)
        .await?
    else {
        return Err(AppError::NotFound("Группа не найдена".to_string()));
    };
    let group_title: String = grow.try_get("title")?;

    let member_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM group_members WHERE group_id = ?1 AND status = 'accepted'",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await?;
    if member_count >= MAX_GROUP_MEMBERS as i64 {
        return Err(AppError::BadRequest(format!(
            "В группе уже максимум участников ({MAX_GROUP_MEMBERS})"
        )));
    }

    let pending_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM group_members WHERE group_id = ?1 AND status = 'pending'",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await?;
    if pending_count >= 20 {
        return Err(AppError::BadRequest(
            "Слишком много ожидающих приглашений в этой группе".to_string(),
        ));
    }

    let Some(target) = resolve_dm_target_user(pool, config, raw_query, inviter_user_id).await? else {
        return Err(AppError::NotFound(
            "Игрок не найден или заблокирован".to_string(),
        ));
    };

    if let Some(existing_status) = sqlx::query_scalar::<_, String>(
        "SELECT status FROM group_members WHERE group_id = ?1 AND user_id = ?2",
    )
    .bind(group_id)
    .bind(&target.id)
    .fetch_optional(pool)
    .await?
    {
        if existing_status == "accepted" {
            return Err(AppError::BadRequest(
                "Этот игрок уже состоит в группе".to_string(),
            ));
        }
        return Err(AppError::BadRequest(
            "Приглашение этому игроку уже отправлено".to_string(),
        ));
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    sqlx::query(
        "INSERT INTO group_members (group_id, user_id, status, invited_by, joined_at) VALUES (?1, ?2, 'pending', ?3, ?4)",
    )
    .bind(group_id)
    .bind(&target.id)
    .bind(inviter_user_id)
    .bind(now_ms)
    .execute(pool)
    .await?;

    let mut inviter = fetch_user_summary(pool, config, inviter_user_id, None)
        .await?
        .ok_or_else(|| AppError::Unauthorized("Inviter not found".to_string()))?;
    inviter.badges.clear();
    inviter.can_hide_server = false;

    let shown_name = target
        .custom_nick
        .clone()
        .or_else(|| Some(target.display_name.clone()))
        .unwrap_or_else(|| target.username.clone());

    Ok((
        target.id.clone(),
        shown_name,
        GroupInviteInfo {
            invite_id: format!("{group_id}:{}", target.id),
            group_id: group_id.to_string(),
            group_title,
            inviter,
            member_count: member_count.max(1) as u32,
            created_at: now_ms,
        },
    ))
}

pub async fn respond_group_invite(
    pool: &SqlitePool,
    config: &AppConfig,
    group_id: &str,
    user_id: &str,
    accept: bool,
    online_ids: &HashSet<String>,
) -> Result<Option<GroupSummary>, AppError> {
    let mut tx = pool.begin().await?;
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM group_members WHERE group_id = ?1 AND user_id = ?2",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(st) = status else {
        return Err(AppError::NotFound("Приглашение не найдено".to_string()));
    };
    if st != "pending" {
        return Err(AppError::BadRequest(
            "Вы уже ответили на это приглашение".to_string(),
        ));
    }

    if !accept {
        sqlx::query("DELETE FROM group_members WHERE group_id = ?1 AND user_id = ?2")
            .bind(group_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(None);
    }

    let member_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM group_members WHERE group_id = ?1 AND status = 'accepted'",
    )
    .bind(group_id)
    .fetch_one(&mut *tx)
    .await?;
    if member_count >= MAX_GROUP_MEMBERS as i64 {
        let _ = sqlx::query("DELETE FROM group_members WHERE group_id = ?1 AND user_id = ?2")
            .bind(group_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await;
        let _ = tx.commit().await;
        return Err(AppError::BadRequest(format!(
            "Группа уже заполнена (максимум {MAX_GROUP_MEMBERS} участников)"
        )));
    }

    let user_groups: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM group_members WHERE user_id = ?1 AND status = 'accepted'",
    )
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    if user_groups >= MAX_GROUPS_PER_USER as i64 {
        return Err(AppError::BadRequest(format!(
            "Достигнут лимит групп ({MAX_GROUPS_PER_USER})"
        )));
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    sqlx::query(
        "UPDATE group_members SET status = 'accepted', joined_at = ?3 WHERE group_id = ?1 AND user_id = ?2",
    )
    .bind(group_id)
    .bind(user_id)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let summary = load_group_summary_inner(pool, config, group_id, online_ids).await?;
    Ok(summary)
}

pub async fn leave_group_chat(
    pool: &SqlitePool,
    config: &AppConfig,
    group_id: &str,
    user_id: &str,
    online_ids: &HashSet<String>,
) -> Result<Option<GroupSummary>, AppError> {
    let mut tx = pool.begin().await?;
    let del = sqlx::query(
        "DELETE FROM group_members WHERE group_id = ?1 AND user_id = ?2 AND status = 'accepted'",
    )
    .bind(group_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    if del.rows_affected() == 0 {
        return Err(AppError::NotFound("Вы не состоите в этой группе".to_string()));
    }

    let next_owner: Option<String> = sqlx::query_scalar(
        "SELECT user_id FROM group_members WHERE group_id = ?1 AND status = 'accepted' ORDER BY joined_at ASC LIMIT 1",
    )
    .bind(group_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(new_owner_id) = next_owner else {
        sqlx::query("DELETE FROM group_chats WHERE id = ?1")
            .bind(group_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(None);
    };

    sqlx::query(
        "UPDATE group_chats SET owner_user_id = ?2 WHERE id = ?1 AND owner_user_id = ?3",
    )
    .bind(group_id)
    .bind(&new_owner_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    load_group_summary_inner(pool, config, group_id, online_ids).await
}

pub async fn delete_group_chat(
    pool: &SqlitePool,
    group_id: &str,
    requester_user_id: &str,
) -> Result<Vec<String>, AppError> {
    let Some(owner_id) = sqlx::query_scalar::<_, String>(
        "SELECT owner_user_id FROM group_chats WHERE id = ?1",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await?
    else {
        return Err(AppError::NotFound("Группа не найдена".to_string()));
    };

    if owner_id != requester_user_id {
        return Err(AppError::Forbidden(
            "Удалить группу может только её создатель".to_string(),
        ));
    }

    let member_rows = sqlx::query("SELECT user_id FROM group_members WHERE group_id = ?1")
        .bind(group_id)
        .fetch_all(pool)
        .await?;
    let affected: Vec<String> = member_rows
        .into_iter()
        .filter_map(|r| r.try_get::<String, _>("user_id").ok())
        .collect();

    sqlx::query("DELETE FROM group_chats WHERE id = ?1")
        .bind(group_id)
        .execute(pool)
        .await?;

    Ok(affected)
}

pub async fn touch_group_last_message(
    pool: &SqlitePool,
    group_id: &str,
    ts_ms: i64,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE group_chats SET last_message_at = MAX(last_message_at, ?2) WHERE id = ?1",
    )
    .bind(group_id)
    .bind(ts_ms)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_user_accepted_group_ids(
    pool: &SqlitePool,
    user_id: &str,
) -> Result<Vec<String>, AppError> {
    let rows = sqlx::query(
        "SELECT group_id FROM group_members WHERE user_id = ?1 AND status = 'accepted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| r.try_get::<String, _>("group_id").ok())
        .collect())
}

pub async fn hide_dm_thread_for_user(
    pool: &SqlitePool,
    user_id: &str,
    room_id: &str,
    now_ms: i64,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        INSERT INTO dm_hidden_threads (user_id, room_id, hidden_at)
        VALUES (?1, ?2, ?3)
        ON CONFLICT(user_id, room_id) DO UPDATE SET hidden_at = excluded.hidden_at
        "#,
    )
    .bind(user_id)
    .bind(room_id)
    .bind(now_ms)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn unhide_dm_thread_all(
    pool: &SqlitePool,
    room_id: &str,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM dm_hidden_threads WHERE room_id = ?1")
        .bind(room_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_user_chat_lists(
    pool: &SqlitePool,
    config: &AppConfig,
    user_id: &str,
    version_tag: &str,
    online_ids: &HashSet<String>,
    retention_ms: i64,
) -> Result<(Vec<GroupSummary>, Vec<GroupInviteInfo>, Vec<DmThreadSummary>), AppError> {
    // 1. Accepted groups (frozen even if >7d quiet)
    let group_rows = sqlx::query(
        r#"
        SELECT gc.id
        FROM group_members gm
        INNER JOIN group_chats gc ON gc.id = gm.group_id
        WHERE gm.user_id = ?1 AND gm.status = 'accepted'
        ORDER BY gc.last_message_at DESC, gm.joined_at DESC
        "#,
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let mut groups = Vec::with_capacity(group_rows.len());
    for r in group_rows {
        let gid: String = r.try_get("id")?;
        if let Some(summary) = load_group_summary_inner(pool, config, &gid, online_ids).await? {
            groups.push(summary);
        }
    }

    // 2. Pending group invites
    let invite_rows = sqlx::query(
        r#"
        SELECT gm.group_id, gm.invited_by, gm.joined_at, gc.title,
               (SELECT COUNT(*) FROM group_members m2 WHERE m2.group_id = gm.group_id AND m2.status = 'accepted') AS member_cnt
        FROM group_members gm
        INNER JOIN group_chats gc ON gc.id = gm.group_id
        WHERE gm.user_id = ?1 AND gm.status = 'pending'
        ORDER BY gm.joined_at DESC
        "#,
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let mut inviter_ids: Vec<String> = invite_rows
        .iter()
        .filter_map(|r| r.try_get::<Option<String>, _>("invited_by").ok().flatten())
        .collect();
    inviter_ids.sort();
    inviter_ids.dedup();
    let inviter_summaries = fetch_public_user_summaries(pool, config, &inviter_ids, None).await?;
    let inviter_map: HashMap<String, UserSummary> = inviter_summaries
        .into_iter()
        .map(|u| (u.id.clone(), u))
        .collect();

    let mut invites = Vec::with_capacity(invite_rows.len());
    for r in invite_rows {
        let gid: String = r.try_get("group_id")?;
        let invited_by: Option<String> = r.try_get("invited_by")?;
        let created_at: i64 = r.try_get("joined_at")?;
        let group_title: String = r.try_get("title")?;
        let member_cnt: i64 = r.try_get("member_cnt")?;
        let Some(inviter) = invited_by.as_deref().and_then(|id| inviter_map.get(id)).cloned() else {
            continue;
        };
        invites.push(GroupInviteInfo {
            invite_id: format!("{gid}:{user_id}"),
            group_id: gid,
            group_title,
            inviter,
            member_count: member_cnt.max(1) as u32,
            created_at,
        });
    }

    // 3. Active DMs with at least 1 message in last 7 days and not hidden after that message
    let cutoff = chrono::Utc::now().timestamp_millis().saturating_sub(retention_ms);
    let prefix_pat = format!("dm:{user_id}:%");
    let suffix_pat = format!("dm:%:{user_id}");
    let dm_rows = sqlx::query(
        r#"
        SELECT m.room_id, MAX(m.created_at) AS last_ts
        FROM messages m
        LEFT JOIN dm_hidden_threads h ON h.user_id = ?1 AND h.room_id = m.room_id
        WHERE m.version_tag = ?2
          AND m.created_at >= ?3
          AND (m.room_id LIKE ?4 OR m.room_id LIKE ?5)
          AND (h.hidden_at IS NULL OR m.created_at > h.hidden_at)
        GROUP BY m.room_id
        ORDER BY last_ts DESC
        LIMIT 30
        "#,
    )
    .bind(user_id)
    .bind(version_tag)
    .bind(cutoff)
    .bind(&prefix_pat)
    .bind(&suffix_pat)
    .fetch_all(pool)
    .await?;

    let mut dm_pairs: Vec<(String, String, i64)> = Vec::new();
    let mut peer_ids: Vec<String> = Vec::new();
    for r in dm_rows {
        let rid: String = r.try_get("room_id")?;
        let last_ts: i64 = r.try_get("last_ts")?;
        if let Some(rest) = rid.strip_prefix("dm:") {
            let mut parts = rest.split(':');
            if let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) {
                let peer_id = if a == user_id { b } else if b == user_id { a } else { continue };
                if peer_id == user_id {
                    continue;
                }
                let peer_owned = peer_id.to_string();
                peer_ids.push(peer_owned.clone());
                dm_pairs.push((rid, peer_owned, last_ts));
            }
        }
    }
    peer_ids.sort();
    peer_ids.dedup();
    let peer_summaries = fetch_public_user_summaries(pool, config, &peer_ids, None).await?;
    let peer_map: HashMap<String, UserSummary> =
        peer_summaries.into_iter().map(|u| (u.id.clone(), u)).collect();

    let mut dms = Vec::with_capacity(dm_pairs.len());
    for (rid, peer_id, last_ts) in dm_pairs {
        let Some(peer) = peer_map.get(&peer_id).cloned() else {
            continue;
        };
        let last_preview: Option<String> = sqlx::query_scalar(
            "SELECT text FROM messages WHERE version_tag = ?1 AND room_id = ?2 ORDER BY created_at DESC, rowid DESC LIMIT 1",
        )
        .bind(version_tag)
        .bind(&rid)
        .fetch_optional(pool)
        .await?;
        dms.push(DmThreadSummary {
            room_id: rid,
            peer,
            last_message_at: last_ts,
            last_preview,
            unread: 0,
        });
    }

    Ok((groups, invites, dms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chatoverlay_shared::MessageKind;

    fn test_config() -> AppConfig {
        AppConfig {
            bind_addr: "127.0.0.1:8080".to_string(),
            database_url: "sqlite::memory:".to_string(),
            jwt_secret: "test-secret-must-be-32-bytes-long!".to_string(),
            ip_hash_salt: "test-salt".to_string(),
            admin_api_key: "admin-key-must-be-at-least-32-chars!".to_string(),
            admin_allowed_ips: Vec::new(),
            admin_usernames: vec!["admin".to_string()],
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

    #[tokio::test]
    async fn migrations_reports_and_triple_ban() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let now = chrono::Utc::now().timestamp_millis();

        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at) VALUES ('u1', 'troll', 'Troll', 'hash', ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();

        record_user_telemetry(
            &pool,
            "u1",
            Some("ip:badip"),
            Some("hwid:badmachine"),
            Some("777001"),
            Some("TrollRbx"),
        )
        .await
        .unwrap();

        let (summary, is_admin) = fetch_user_summary_with_admin(&pool, &cfg, "u1", None)
            .await
            .unwrap()
            .unwrap();
        assert!(!is_admin);
        assert!(!summary.verified);
        assert_eq!(summary.external_user_id.as_deref(), Some("777001"));

        let bad_msg = ChatMessage {
            id: "m1".to_string(),
            room_id: "inst:1:2".to_string(),
            author: summary,
            text: "bad words".to_string(),
            kind: MessageKind::Normal,
            created_at: now,
            from_web: false,
        };
        let rid = create_report(
            &pool,
            "inst:1:2",
            &bad_msg,
            std::slice::from_ref(&bad_msg),
            "u2",
            "reporter",
            "Toxicity",
        )
        .await
        .unwrap();

        let open = list_open_reports(&pool).await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, rid);

        // Ban across account + IP + HWID + external_user_id
        apply_global_ban(
            &pool,
            Some("u1"),
            None,
            Some(&rid),
            "Toxicity",
            "admin",
            None,
            true,
            true,
            true,
        )
        .await
        .unwrap();

        assert!(list_open_reports(&pool).await.unwrap().is_empty());
        // New alt account with same IP or HWID or external ID is blocked!
        assert!(check_global_ban(&pool, Some("new_alt"), None, Some("ip:badip"), None)
            .await
            .unwrap()
            .is_some());
        assert!(check_global_ban(&pool, Some("new_alt"), None, None, Some("hwid:badmachine"))
            .await
            .unwrap()
            .is_some());
        assert!(check_global_ban(&pool, Some("new_alt"), Some("777001"), None, None)
            .await
            .unwrap()
            .is_some());

        // Pre-ban purely by external Roblox User ID (even if never seen before)
        let pre = apply_global_ban(
            &pool,
            None,
            Some("999888777"),
            None,
            "Manual ID ban",
            "admin",
            Some(24),
            true,
            true,
            true,
        )
        .await
        .unwrap();
        assert!(check_global_ban(&pool, None, Some("999888777"), None, None)
            .await
            .unwrap()
            .is_some());
        revoke_global_ban(&pool, &pre.ban_id).await.unwrap();
        assert!(check_global_ban(&pool, None, Some("999888777"), None, None)
            .await
            .unwrap()
            .is_none());

        // Grant and revoke verification badge directly for u1
        grant_verification(&pool, Some("u1"), Some("777001"), Some("VIP"), "admin")
            .await
            .unwrap();
        let (verified_u1, _) = fetch_user_summary_with_admin(&pool, &cfg, "u1", None)
            .await
            .unwrap()
            .unwrap();
        assert!(verified_u1.verified);
        assert_eq!(lookup_users(&pool, "777001").await.unwrap().len(), 1);

        revoke_verification(&pool, Some("u1"), Some("777001"))
            .await
            .unwrap();
        let (unverified_u1, _) = fetch_user_summary_with_admin(&pool, &cfg, "u1", None)
            .await
            .unwrap()
            .unwrap();
        assert!(!unverified_u1.verified);
    }

    #[tokio::test]
    async fn badges_colors_spoof_guard_and_security_alerts() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let now = chrono::Utc::now().timestamp_millis();

        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at) VALUES ('u1', 'alice', 'Alice', '!auto', ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at, last_seen_at) VALUES ('u2', 'attacker', 'Attacker', '!auto', ?1, ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();

        // Baseline telemetry for u1 (Moscow coordinates ~55.7558, 37.6173)
        record_telemetry_and_check_anomalies(
            &pool,
            "u1",
            TelemetryInput {
                ip_hash: Some("ip:moscow1"),
                ip_prefix: Some("95.10.20.0/24"),
                geo: Some((55.7558, 37.6173)),
                hwid_hash: Some("hwid_alice_1"),
                log_external_user_id: Some("100500"),
                log_external_username: Some("AliceRbx"),
            },
        )
        .await
        .unwrap();
        assert!(list_open_security_alerts(&pool).await.unwrap().is_empty());

        // Move to a completely different IP/subnet -> must NOT generate an ip_change alert
        record_telemetry_and_check_anomalies(
            &pool,
            "u1",
            TelemetryInput {
                ip_hash: Some("ip:khimki"),
                ip_prefix: Some("95.99.88.0/24"),
                geo: Some((55.8970, 37.4297)),
                hwid_hash: Some("hwid_alice_1"),
                log_external_user_id: Some("100500"),
                log_external_username: Some("AliceRbx"),
            },
        )
        .await
        .unwrap();
        assert!(list_open_security_alerts(&pool).await.unwrap().is_empty());

        // New HWID + new IP -> MUST create ONLY a hwid_change alert (no ip_change) without banning u1
        record_telemetry_and_check_anomalies(
            &pool,
            "u1",
            TelemetryInput {
                ip_hash: Some("ip:spb"),
                ip_prefix: Some("188.50.10.0/24"),
                geo: Some((59.9343, 30.3351)),
                hwid_hash: Some("hwid_intruder_99"),
                log_external_user_id: Some("100500"),
                log_external_username: Some("AliceRbx"),
            },
        )
        .await
        .unwrap();
        let alerts = list_open_security_alerts(&pool).await.unwrap();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].alert_type, "hwid_change");
        assert!(check_global_ban(&pool, Some("u1"), None, None, Some("hwid_alice_1"))
            .await
            .unwrap()
            .is_none());

        // Block ONLY the suspicious HWID from alert -> u1's original HWID stays unbanned, intruder HWID is banned!
        let hwid_alert = alerts.iter().find(|a| a.alert_type == "hwid_change").unwrap();
        block_device_from_alert(&pool, &hwid_alert.id, "admin")
            .await
            .unwrap();
        assert!(check_global_ban(&pool, Some("u1"), None, None, Some("hwid_alice_1"))
            .await
            .unwrap()
            .is_none());
        assert!(check_global_ban(&pool, None, None, None, Some("hwid_intruder_99"))
            .await
            .unwrap()
            .is_some());

        // Grant verification + multiple badges to u1 and test active badge switching + solid/grad/shimmer color
        grant_verification(&pool, Some("u1"), Some("100500"), None, "admin")
            .await
            .unwrap();
        grant_badge(&pool, Some("u1"), Some("100500"), "tolyan", None, "admin")
            .await
            .unwrap();
        grant_badge(&pool, Some("u1"), Some("100500"), "tolyan_vip", None, "admin")
            .await
            .unwrap();
        set_user_role_color(&pool, Some("u1"), None, Some("#ff8a65"))
            .await
            .unwrap();

        let (switched, _) = set_user_active_badge(&pool, &cfg, "u1", Some("tolyan"))
            .await
            .unwrap();
        assert_eq!(switched.active_badge.as_deref(), Some("tolyan"));
        assert_eq!(switched.role_color.as_deref(), Some("#FF8A65"));
        assert!(switched.badges.contains(&"tolyan_vip".to_string()));

        set_user_role_color(&pool, Some("u1"), None, Some("grad:#ff00aa,#00ccff"))
            .await
            .unwrap();
        let (grad_u, _) = fetch_user_summary_with_admin(&pool, &cfg, "u1", None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grad_u.role_color.as_deref(), Some("grad:#FF00AA,#00CCFF"));

        set_user_role_color(&pool, Some("u1"), None, Some("shimmer:#ffaa00,#ff0088,#7700ff"))
            .await
            .unwrap();
        let (shimmer_u, _) = fetch_user_summary_with_admin(&pool, &cfg, "u1", None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            shimmer_u.role_color.as_deref(),
            Some("shimmer:#FFAA00,#FF0088,#7700FF")
        );

        // Hiding badge sets active_badge to None while keeping verification independent
        let (hidden, _) = set_user_active_badge(&pool, &cfg, "u1", None).await.unwrap();
        assert!(hidden.active_badge.is_none());
        assert!(hidden.verified);
        assert!(!hidden.badges.contains(&"verified".to_string()));

        // Hiding verification flag is persisted independently from badges
        let (hidden_verif, _) = set_user_hide_verification(&pool, &cfg, "u1", true)
            .await
            .unwrap();
        assert!(hidden_verif.verified);
        assert!(hidden_verif.hide_verification);
        let (shown_verif, _) = set_user_hide_verification(&pool, &cfg, "u1", false)
            .await
            .unwrap();
        assert!(!shown_verif.hide_verification);

        // Attacker trying to claim u1's verified Roblox ID is blocked and alerted
        let outcome = record_telemetry_and_check_anomalies(
            &pool,
            "u2",
            TelemetryInput {
                ip_hash: Some("ip:att"),
                ip_prefix: Some("10.0.0.0/24"),
                geo: None,
                hwid_hash: Some("hwid_att"),
                log_external_user_id: Some("100500"),
                log_external_username: Some("AliceRbx"),
            },
        )
        .await
        .unwrap();
        assert!(outcome.spoof_blocked);
        assert!(outcome.allowed_ext_id.is_none());

        // Unverified display name collision with verified user or admin is sanitized
        let safe = sanitize_unverified_display_name(&pool, &cfg, "u2", Some("AliceRbx"))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(safe.to_lowercase(), "alicerbx");

        let detail = fetch_user_detail(&pool, &cfg, "100500", &OnlinePresenceSets::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.id, "u1");
        assert!(detail.verified);
        assert_eq!(detail.badges, vec!["tolyan".to_string(), "tolyan_vip".to_string()]);

        // Custom prefix, custom nick, custom suffix + default #FFFFFF color
        set_user_custom_tags(
            &pool,
            &AdminCustomTagsRequest {
                user_id: Some("u1".to_string()),
                external_user_id: None,
                custom_prefix: Some("[DEV]".to_string()),
                custom_prefix_color: Some("#00ffaa".to_string()),
                custom_nick: Some("KaipovCustom".to_string()),
                custom_suffix: Some("[VIP]".to_string()),
                custom_suffix_color: None,
            },
        )
        .await
        .unwrap();
        let tagged = fetch_user_summary_with_admin(&pool, &cfg, "u1", None)
            .await
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(tagged.custom_prefix.as_deref(), Some("[DEV]"));
        assert_eq!(tagged.custom_prefix_color.as_deref(), Some("#00FFAA"));
        assert_eq!(tagged.custom_nick.as_deref(), Some("KaipovCustom"));
        assert_eq!(tagged.custom_suffix.as_deref(), Some("[VIP]"));
        assert!(tagged.custom_suffix_color.is_none());

        // Custom gradient and shimmer colors for prefix/suffix
        set_user_custom_tags(
            &pool,
            &AdminCustomTagsRequest {
                user_id: Some("u1".to_string()),
                external_user_id: None,
                custom_prefix: Some("[DEV]".to_string()),
                custom_prefix_color: Some("grad:#64b5f6,#c084fc".to_string()),
                custom_nick: Some("KaipovCustom".to_string()),
                custom_suffix: Some("[VIP]".to_string()),
                custom_suffix_color: Some("shimmer:#64b5f6,#f472b6".to_string()),
            },
        )
        .await
        .unwrap();
        let grad_tagged = fetch_user_summary_with_admin(&pool, &cfg, "u1", None)
            .await
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(
            grad_tagged.custom_prefix_color.as_deref(),
            Some("grad:#64B5F6,#C084FC")
        );
        assert_eq!(
            grad_tagged.custom_suffix_color.as_deref(),
            Some("shimmer:#64B5F6,#F472B6")
        );

        // Paginated & sorted user listing (by last_seen default + verified + online + custom prefix/suffix colors)
        let mut online_set = HashSet::new();
        online_set.insert("u1".to_string());
        online_set.insert("u2".to_string());
        let mut in_game_set = HashSet::new();
        in_game_set.insert("u1".to_string());
        let page = list_users_paginated(
            &pool,
            "",
            "verified",
            1,
            100,
            &OnlinePresenceSets {
                online_ids: online_set,
                in_game_ids: in_game_set,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items[0].id, "u1");
        assert!(page.items[0].is_online);
        assert!(page.items[0].in_game);
        assert!(page.items[1].is_online);
        assert!(!page.items[1].in_game);
        assert_eq!(page.items[0].custom_nick.as_deref(), Some("KaipovCustom"));
        assert_eq!(
            page.items[0].custom_prefix_color.as_deref(),
            Some("grad:#64B5F6,#C084FC")
        );
        assert_eq!(
            page.items[0].custom_suffix_color.as_deref(),
            Some("shimmer:#64B5F6,#F472B6")
        );

        // One-sided multi_account approval suppresses future alerts on BOTH accounts
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at) VALUES ('m1', 'alt_a', 'AltA', '!auto', ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at) VALUES ('m2', 'alt_b', 'AltB', '!auto', ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        record_telemetry_and_check_anomalies(
            &pool,
            "m1",
            TelemetryInput {
                ip_hash: Some("ip:shared"),
                ip_prefix: None,
                geo: None,
                hwid_hash: Some("hwid_shared_test"),
                log_external_user_id: Some("9001"),
                log_external_username: Some("AltA"),
            },
        )
        .await
        .unwrap();
        record_telemetry_and_check_anomalies(
            &pool,
            "m2",
            TelemetryInput {
                ip_hash: Some("ip:shared"),
                ip_prefix: None,
                geo: None,
                hwid_hash: Some("hwid_shared_test"),
                log_external_user_id: Some("9002"),
                log_external_username: Some("AltB"),
            },
        )
        .await
        .unwrap();
        let ma_alert = list_open_security_alerts(&pool)
            .await
            .unwrap()
            .into_iter()
            .find(|a| a.alert_type == "multi_account" && a.user_id == "m2")
            .expect("multi_account alert should exist before approval");
        approve_security_alert(&pool, &ma_alert.id, "admin")
            .await
            .unwrap();
        // Subsequent logins by either m1 or m2 with the same HWID must NOT recreate multi_account alerts
        for (uid, ext_id, ext_name) in [("m1", "9001", "AltA"), ("m2", "9002", "AltB")] {
            record_telemetry_and_check_anomalies(
                &pool,
                uid,
                TelemetryInput {
                    ip_hash: Some("ip:shared"),
                    ip_prefix: None,
                    geo: None,
                    hwid_hash: Some("hwid_shared_test"),
                    log_external_user_id: Some(ext_id),
                    log_external_username: Some(ext_name),
                },
            )
            .await
            .unwrap();
        }
        assert!(
            !list_open_security_alerts(&pool)
                .await
                .unwrap()
                .iter()
                .any(|a| a.alert_type == "multi_account" && (a.user_id == "m1" || a.user_id == "m2")),
            "approved multi_account pair must not re-alert on either side"
        );

        // Online sort: in-game (green) -> overlay-only (orange) -> offline, regardless of last_seen_at
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at, last_seen_at) VALUES ('off_new', 'OffNew', 'OffNew', '!auto', ?1, ?2)")
            .bind(now)
            .bind(now + 50_000)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at, last_seen_at) VALUES ('ovl_mid', 'OvlMid', 'OvlMid', '!auto', ?1, ?2)")
            .bind(now)
            .bind(now + 10_000)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at, last_seen_at) VALUES ('game_old', 'GameOld', 'GameOld', '!auto', ?1, ?2)")
            .bind(now)
            .bind(now - 50_000)
            .execute(&pool)
            .await
            .unwrap();
        let mut on_set = HashSet::new();
        on_set.insert("ovl_mid".to_string());
        on_set.insert("game_old".to_string());
        let mut game_set = HashSet::new();
        game_set.insert("game_old".to_string());
        let sorted_online = list_users_paginated(
            &pool,
            "",
            "online",
            1,
            100,
            &OnlinePresenceSets {
                online_ids: on_set,
                in_game_ids: game_set,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let ids: Vec<&str> = sorted_online.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids[0], "game_old");
        assert_eq!(ids[1], "ovl_mid");
        assert_eq!(ids[2], "off_new");
        assert!(sorted_online.items[0].in_game && sorted_online.items[0].is_online);
        assert!(!sorted_online.items[1].in_game && sorted_online.items[1].is_online);
        assert!(!sorted_online.items[2].in_game && !sorted_online.items[2].is_online);

        // Diagnostic logging persists and caps cleanly
        insert_player_diagnostic(
            &pool,
            PlayerDiagnosticInput {
                user_id: Some("u1"),
                reason: "test_player_fallback",
                username: Some("player_123"),
                display_name: Some("Player"),
                game_user_id: Some("999"),
                game_username: None,
                client_version: Some("0.1.2"),
                log_excerpt: Some("sample excerpt"),
            },
        )
        .await;
        let diags = list_player_diagnostics(&pool, 10).await.unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].reason, "test_player_fallback");
    }

    #[tokio::test]
    async fn message_logging_retention_and_report_pinning() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let now = chrono::Utc::now().timestamp_millis();
        let eight_days_ms = 8 * 24 * 60 * 60 * 1000;
        let seven_days_ms = 7 * 24 * 60 * 60 * 1000;

        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at) VALUES ('u_a', 'Alice', 'Alice', 'hash', ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, created_at) VALUES ('u_b', 'Bob', 'Bob', 'hash', ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();

        let (summary_a, _) = fetch_user_summary_with_admin(&pool, &cfg, "u_a", None)
            .await
            .unwrap()
            .unwrap();
        let (summary_b, _) = fetch_user_summary_with_admin(&pool, &cfg, "u_b", None)
            .await
            .unwrap()
            .unwrap();

        // Insert 45 messages in room_1 (older than 7d for first 5, recent for last 40)
        for i in 0..45 {
            let ts = if i < 5 {
                now - eight_days_ms + (i as i64) * 1000
            } else {
                now - 60_000 + (i as i64) * 1000
            };
            let msg = ChatMessage {
                id: format!("m-{i}"),
                room_id: "inst:1:room_1".to_string(),
                author: if i % 2 == 0 { summary_a.clone() } else { summary_b.clone() },
                text: format!("msg {i}"),
                kind: MessageKind::Normal,
                created_at: ts,
                from_web: false,
            };
            insert_chat_message(&pool, "ver1", &msg).await.unwrap();
        }

        // Old message in room_2 (with open report) and room_3 (no open report)
        let reported_msg = ChatMessage {
            id: "rep-msg-1".to_string(),
            room_id: "inst:1:room_reported".to_string(),
            author: summary_a.clone(),
            text: "bad spam".to_string(),
            kind: MessageKind::Normal,
            created_at: now - eight_days_ms,
            from_web: false,
        };
        insert_chat_message(&pool, "ver1", &reported_msg).await.unwrap();
        let unpinned_old = ChatMessage {
            id: "old-msg-1".to_string(),
            room_id: "inst:1:room_old".to_string(),
            author: summary_b.clone(),
            text: "old normal chat".to_string(),
            kind: MessageKind::Normal,
            created_at: now - eight_days_ms,
            from_web: false,
        };
        insert_chat_message(&pool, "ver1", &unpinned_old).await.unwrap();

        // Last 40 restore in chronological order
        let restored = load_recent_room_messages(&pool, &cfg, "ver1", "inst:1:room_1", 40)
            .await
            .unwrap();
        assert_eq!(restored.len(), 40);
        assert_eq!(restored.first().unwrap().id, "m-5");
        assert_eq!(restored.last().unwrap().id, "m-44");

        // File an open report on `inst:1:room_reported`
        let rep_id = create_report(
            &pool,
            "inst:1:room_reported",
            &reported_msg,
            std::slice::from_ref(&reported_msg),
            "u_b",
            "Bob",
            "Spam",
        )
        .await
        .unwrap();

        // Cleanup >7d removes `room_old` and old 5 from `room_1`, but KEEPS `room_reported`!
        let deleted = cleanup_expired_messages(&pool, seven_days_ms).await.unwrap();
        assert_eq!(deleted, 6);

        let transcript = load_report_chat_transcript(&pool, &cfg, &rep_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(transcript.messages[0].id, "rep-msg-1");

        // Once the report is dismissed, cleanup removes the >7d message
        dismiss_report(&pool, &rep_id).await.unwrap();
        let deleted_after = cleanup_expired_messages(&pool, seven_days_ms).await.unwrap();
        assert_eq!(deleted_after, 1);

        // Batch insert preserves `from_web` flag and `fetch_web_admin_sender` finds `kaip0v`
        sqlx::query("INSERT INTO users (id, username, display_name, password_hash, is_admin, created_at) VALUES ('u_kaip', 'kaip0v', 'kaip0v', '!hash', 1, ?1)")
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        let sender = fetch_web_admin_sender(&pool, &cfg).await.unwrap();
        assert_eq!(sender.username, "kaip0v");

        let web_msg = ChatMessage {
            id: "web-m-1".to_string(),
            room_id: "inst:1:room_web".to_string(),
            author: sender,
            text: "Hello from web!".to_string(),
            kind: MessageKind::Normal,
            created_at: now,
            from_web: true,
        };
        insert_chat_messages_batch(&pool, &[("ver1".to_string(), web_msg)])
            .await
            .unwrap();
        let web_restored = load_recent_room_messages(&pool, &cfg, "ver1", "inst:1:room_web", 10)
            .await
            .unwrap();
        assert_eq!(web_restored.len(), 1);
        assert!(web_restored[0].from_web);
        assert_eq!(web_restored[0].author.username, "kaip0v");

        let logged_rooms = list_recent_logged_rooms(&pool, 20).await.unwrap();
        assert!(logged_rooms.iter().any(|r| r.room_id == "inst:1:room_web"));
    }

    #[tokio::test]
    async fn recover_unverified_auto_account_and_chat_announcements() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let now = chrono::Utc::now().timestamp_millis();

        sqlx::query(
            "INSERT INTO users (id, username, display_name, password_hash, last_ip_hash, last_hwid_hash, device_key_hash, log_external_user_id, created_at)
             VALUES ('u_orig', 'FSTWING', 'FST', '!auto', 'ip:same', 'hwid:old', 'dev:old', '3695446023', ?1)",
        )
        .bind(now - 10_000)
        .execute(&pool)
        .await
        .unwrap();

        // Different HWID + device_key on same IP alone must NOT recover u_orig (prevents VPN/CGNAT hijack).
        let rec_ip = recover_unverified_auto_account(
            &pool,
            "3695446023",
            None,
            Some("ip:same"),
        )
        .await
        .unwrap();
        assert!(rec_ip.is_none());

        // Different IP + same HWID should also recover u_orig
        let rec_hwid = recover_unverified_auto_account(
            &pool,
            "3695446023",
            Some("hwid:old"),
            Some("ip:other"),
        )
        .await
        .unwrap();
        assert_eq!(rec_hwid.as_deref(), Some("u_orig"));

        // Different IP + different HWID should not recover blindly
        let rec_none = recover_unverified_auto_account(
            &pool,
            "3695446023",
            Some("hwid:other"),
            Some("ip:other"),
        )
        .await
        .unwrap();
        assert!(rec_none.is_none());

        // Announcements CRUD
        let created = create_chat_announcement(
            &pool,
            &AdminAnnouncementRequest {
                kind: chatoverlay_shared::AnnouncementKind::Ad,
                title: "Partner".to_string(),
                subtitle: "Sub".to_string(),
                url: Some("https://example.com".to_string()),
                every_n_messages: Some(5),
                send_now: false,
            },
            "u_admin",
        )
        .await
        .unwrap();
        assert!(created.enabled);
        assert_eq!(created.every_n_messages, 5);
        assert_eq!(list_chat_announcements(&pool).await.unwrap().len(), 1);
        let toggled = toggle_chat_announcement(&pool, &created.id).await.unwrap();
        assert!(!toggled);
        assert!(!get_chat_announcement_by_id(&pool, &created.id)
            .await
            .unwrap()
            .unwrap()
            .enabled);
        delete_chat_announcement(&pool, &created.id).await.unwrap();
        assert!(list_chat_announcements(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn web_accounts_and_multi_profile_linking() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let now = chrono::Utc::now().timestamp_millis();

        sqlx::query(
            "INSERT INTO users (id, username, display_name, role_color, password_hash, log_external_user_id, log_external_username, created_at)
             VALUES ('u_fst', 'FSTWING', 'FST', '#FF00BB', '!auto', '3695446023', 'FSTWING', ?1)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        let acc = create_email_web_account(&pool, "player@example.com", "pw_hash_1", "Player")
            .await
            .unwrap();
        assert_eq!(acc.email.as_deref(), Some("player@example.com"));

        // Google login with matching verified email links google_sub and clears password_hash
        let acc_g = upsert_google_web_account(&pool, "g-sub-99", Some("player@example.com"), "Player")
            .await
            .unwrap();
        assert_eq!(acc_g.id, acc.id);
        assert!(acc_g.has_google && !acc_g.has_password);

        // Link via overlay_to_web ticket preserves existing u_fst profile (#FF00BB)
        create_overlay_to_web_ticket(
            &pool,
            "u_fst",
            "3695446023",
            "FSTWING",
            "FST",
            "ticket_hash_1",
            "123-456",
            60_000,
            Some("ip_hash_1"),
            Some("203.0.113.x"),
            Some("hwid_hash_1"),
            Some("inst:123:job-1"),
        )
        .await
        .unwrap();
        let info = peek_overlay_to_web_ticket(&pool, "ticket_hash_1").await.unwrap().unwrap();
        assert_eq!(info.roblox_user_id, "3695446023");
        // Wrong confirmation code is rejected without consuming ticket
        assert!(consume_overlay_to_web_ticket(
            &pool,
            "ticket_hash_1",
            "000-000",
            &acc.id,
            Some("web_ip_hash_1"),
            Some("203.0.113.x"),
        )
        .await
        .is_err());
        let (bound_uid, _) = consume_overlay_to_web_ticket(
            &pool,
            "ticket_hash_1",
            "123-456",
            &acc.id,
            Some("web_ip_hash_1"),
            Some("203.0.113.x"),
        )
        .await
        .unwrap();
        assert_eq!(bound_uid, "u_fst");

        // Second profile linked via Bio (creates a new users row transparently)
        bind_roblox_profile_to_web_account(
            &pool,
            &acc.id,
            "999888777",
            "AltProfile",
            "Alt Display",
            "bio",
            None,
        )
        .await
        .unwrap();

        // Multi-profile list has 2 profiles
        let profiles = list_web_account_profiles(&pool, &cfg, &acc.id).await.unwrap();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].summary.role_color.as_deref(), Some("#FF00BB"));

        // Unrelated web account cannot hijack an already-linked Roblox profile
        let other = create_email_web_account(&pool, "other@example.com", "pw_hash_2", "Other")
            .await
            .unwrap();
        let conflict = bind_roblox_profile_to_web_account(
            &pool,
            &other.id,
            "3695446023",
            "FSTWING",
            "FST",
            "bio",
            None,
        )
        .await;
        assert!(matches!(conflict, Err(AppError::Conflict(_))));
    }

    #[tokio::test]
    async fn manual_link_requests_limit_approve_and_reject_without_verification() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();

        let acc = create_email_web_account(&pool, "manual@example.com", "pw_hash", "ManualUser")
            .await
            .unwrap();

        let req1 = create_manual_link_request(
            &pool,
            &acc.id,
            "PlayerOne",
            "apple bridge forest cloud maple lantern",
            Some("@playerone_tg"),
        )
        .await
        .unwrap();
        assert_eq!(req1.status, "pending");

        // Second concurrent pending request for the same cabinet is rejected
        let dup = create_manual_link_request(
            &pool,
            &acc.id,
            "PlayerTwo",
            "cedar brook stone lamp flame coral",
            None,
        )
        .await;
        assert!(matches!(dup, Err(AppError::Conflict(_))));

        let pending = list_pending_manual_link_requests(&pool).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].cabinet_email.as_deref(), Some("manual@example.com"));

        // Approve and bind with numeric Roblox ID; must NOT grant verified badge
        let (_web_id, linked_uid) = approve_manual_link_request(
            &pool,
            &req1.id,
            "12345678",
            Some("PlayerOne"),
            Some("Player One"),
            "admin-web",
        )
        .await
        .unwrap();

        let profiles = list_web_account_profiles(&pool, &cfg, &acc.id).await.unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].roblox_user_id, "12345678");
        assert_eq!(profiles[0].link_method, "manual");
        assert!(!profiles[0].summary.verified);
        assert_eq!(profiles[0].user_id, linked_uid);

        // After approval, cabinet can submit another request and admin can reject it
        let req2 = create_manual_link_request(
            &pool,
            &acc.id,
            "PlayerAlt",
            "river amber kettle meadow frost bread",
            None,
        )
        .await
        .unwrap();
        reject_manual_link_request(&pool, &req2.id, Some("Слова не найдены в Bio"), "admin-web")
            .await
            .unwrap();

        let history = list_user_manual_link_requests(&pool, &acc.id).await.unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].status, "rejected");
        assert_eq!(history[0].admin_note.as_deref(), Some("Слова не найдены в Bio"));
        assert_eq!(history[1].status, "approved");

        let online_set = HashSet::from([linked_uid.clone()]);
        let in_game_set = HashSet::new();
        let pres = OnlinePresenceSets {
            online_ids: online_set,
            in_game_ids: in_game_set,
            ..Default::default()
        };
        let page = list_web_accounts_paginated(&pool, "PlayerOne", "last_login", 1, 50, &pres)
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, acc.id);
        assert_eq!(page.items[0].linked_profiles.len(), 1);
        assert!(page.items[0].linked_profiles[0].is_online);

        let updated_name = update_web_account_display_name(&pool, &acc.id, "RenamedCabinet")
            .await
            .unwrap();
        assert_eq!(updated_name, "RenamedCabinet");

        let detail = fetch_web_account_detail(&pool, &acc.id, &pres)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.account.display_name, "RenamedCabinet");
        assert_eq!(detail.manual_requests.len(), 2);

        unlink_web_account_profile(&pool, &acc.id, "12345678")
            .await
            .unwrap();
        let detail_after = fetch_web_account_detail(&pool, &acc.id, &pres)
            .await
            .unwrap()
            .unwrap();
        assert!(detail_after.account.linked_profiles.is_empty());
    }

    #[tokio::test]
    async fn cabinet_custom_nick_and_dm_lookup_and_web_presence_work() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();

        let acc = upsert_google_web_account(&pool, "sub_nick", Some("nick@example.com"), "NickOwner")
            .await
            .unwrap();
        let req = create_manual_link_request(&pool, &acc.id, "kas1ya", "apple basket beach bench berry bird", None)
            .await
            .unwrap();
        let (_wid, kas_uid) = approve_manual_link_request(
            &pool,
            &req.id,
            "99887766",
            Some("kas1ya"),
            Some("kas1ya"),
            "admin-web",
        )
        .await
        .unwrap();

        // Newly approved web user must immediately appear in Users list with last_seen_at = 0
        let empty_pres = OnlinePresenceSets::default();
        let page = list_users_paginated(&pool, "", "last_seen", 1, 50, &empty_pres)
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, kas_uid);
        assert_eq!(page.items[0].last_seen_at, 0);

        // Reserved nick rejected
        let resv = validate_custom_nick_change_preconditions(&pool, &acc.id, "99887766", "Admin")
            .await;
        assert!(matches!(resv, Err(AppError::BadRequest(_))));

        // Valid custom nick passes and applies cooldown
        let uid = validate_custom_nick_change_preconditions(&pool, &acc.id, "99887766", "Shadow Wolf")
            .await
            .unwrap();
        assert_eq!(uid, kas_uid);
        let now_ms = chrono::Utc::now().timestamp_millis();
        apply_cabinet_custom_nick(&pool, &uid, "Shadow Wolf", now_ms)
            .await
            .unwrap();

        // Second change within 24h hits cooldown
        let cd = validate_custom_nick_change_preconditions(&pool, &acc.id, "99887766", "Night Owl")
            .await;
        assert!(matches!(cd, Err(AppError::TooManyRequests(_))));

        // Second user cannot take the exact same custom_nick or kas1ya's username
        let acc2 = upsert_google_web_account(&pool, "sub_nick2", Some("nick2@example.com"), "NickOwner2")
            .await
            .unwrap();
        let req2 = create_manual_link_request(&pool, &acc2.id, "other_player", "river amber kettle meadow frost bread", None)
            .await
            .unwrap();
        let (_wid2, _other_uid) = approve_manual_link_request(
            &pool,
            &req2.id,
            "11223344",
            Some("other_player"),
            Some("other_player"),
            "admin-web",
        )
        .await
        .unwrap();
        let dup_custom = validate_custom_nick_change_preconditions(&pool, &acc2.id, "11223344", "shadow wolf")
            .await;
        assert!(matches!(dup_custom, Err(AppError::Conflict(_))));
        let dup_username = validate_custom_nick_change_preconditions(&pool, &acc2.id, "11223344", "KAS1YA")
            .await;
        assert!(matches!(dup_username, Err(AppError::Conflict(_))));

        // Reset clears custom_nick cleanly
        reset_cabinet_custom_nick(&pool, &acc.id, "99887766")
            .await
            .unwrap();
        let summary = fetch_user_summary(&pool, &cfg, &kas_uid, None)
            .await
            .unwrap()
            .unwrap();
        assert!(summary.custom_nick.is_none());

        // Remote/offline DM lookup resolves kas1ya from another requester id
        let found = resolve_dm_target_user(&pool, &cfg, "kas1ya", "other-user")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.id, kas_uid);
        assert!(found.badges.is_empty());
        assert!(!found.can_hide_server);
    }

    #[tokio::test]
    async fn group_chats_lifecycle_and_dm_hide_with_seven_day_expiry() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let cfg = test_config();
        let now_base = chrono::Utc::now().timestamp_millis();

        for (uid, uname, dname, ext_id) in [
            ("u_owner", "owner_nick", "Owner", "1001"),
            ("u_alice", "alice_nick", "Alice", "1002"),
            ("u_bob", "bob_nick", "Bob", "1003"),
        ] {
            sqlx::query(
                "INSERT INTO users (id, username, display_name, password_hash, log_external_user_id, log_external_username, created_at)
                 VALUES (?1, ?2, ?3, '!auto', ?4, ?2, ?5)",
            )
            .bind(uid)
            .bind(uname)
            .bind(dname)
            .bind(ext_id)
            .bind(now_base)
            .execute(&pool)
            .await
            .unwrap();
        }
        let owner = fetch_user_summary(&pool, &cfg, "u_owner", None).await.unwrap().unwrap();
        let peer_a = fetch_user_summary(&pool, &cfg, "u_alice", None).await.unwrap().unwrap();
        let peer_b = fetch_user_summary(&pool, &cfg, "u_bob", None).await.unwrap().unwrap();

        let mut online = HashSet::new();
        online.insert(owner.id.clone());

        // Create group inviting offline user `alice_nick` + nonexistent `nobody_xyz`
        let (grp, sent_invites) = create_group_chat(
            &pool,
            &cfg,
            &owner.id,
            "My Squad",
            &["alice_nick".to_string(), "nobody_xyz".to_string()],
            &online,
        )
        .await
        .unwrap();
        assert_eq!(grp.title, "My Squad");
        assert_eq!(grp.owner_user_id, owner.id);
        assert_eq!(grp.members.len(), 1);
        assert_eq!(sent_invites.len(), 1);
        assert_eq!(sent_invites[0].0, peer_a.id);

        // Offline invite appears in `alice_nick` chat lists sync
        let (a_groups, a_invites, _) = list_user_chat_lists(
            &pool,
            &cfg,
            &peer_a.id,
            "inst",
            &online,
            7 * 24 * 60 * 60 * 1000,
        )
        .await
        .unwrap();
        assert!(a_groups.is_empty());
        assert_eq!(a_invites.len(), 1);
        assert_eq!(a_invites[0].group_id, grp.id);

        // Alice accepts invite
        online.insert(peer_a.id.clone());
        let updated = respond_group_invite(&pool, &cfg, &grp.id, &peer_a.id, true, &online)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.members.len(), 2);

        // Owner leaves -> ownership transfers cleanly to Alice
        let after_leave = leave_group_chat(&pool, &cfg, &grp.id, &owner.id, &online)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after_leave.owner_user_id, peer_a.id);
        assert_eq!(after_leave.members.len(), 1);

        // Non-owner cannot delete; new owner Alice can delete
        assert!(matches!(
            delete_group_chat(&pool, &grp.id, &owner.id).await,
            Err(AppError::Forbidden(_))
        ));
        let deleted_members = delete_group_chat(&pool, &grp.id, &peer_a.id).await.unwrap();
        assert_eq!(deleted_members, vec![peer_a.id.clone()]);

        // Group stays frozen even if its last_message_at is older than 7 days
        let (old_grp, _) = create_group_chat(&pool, &cfg, &owner.id, "Frozen", &[], &online)
            .await
            .unwrap();
        let old_ts = chrono::Utc::now().timestamp_millis() - 10 * 24 * 60 * 60 * 1000;
        sqlx::query("UPDATE group_chats SET last_message_at = ?2 WHERE id = ?1")
            .bind(&old_grp.id)
            .bind(old_ts)
            .execute(&pool)
            .await
            .unwrap();
        let (o_groups, _, _) = list_user_chat_lists(
            &pool,
            &cfg,
            &owner.id,
            "inst",
            &online,
            7 * 24 * 60 * 60 * 1000,
        )
        .await
        .unwrap();
        assert!(o_groups.iter().any(|g| g.id == old_grp.id));

        // DM threads: 7-day filter + Discord-style hide + reappear on newer message
        let dm_rid = chatoverlay_shared::dm_room_id(&owner.id, &peer_b.id);
        let now_ms = chrono::Utc::now().timestamp_millis();
        insert_chat_message(
            &pool,
            "inst",
            &ChatMessage {
                id: "m_recent".into(),
                room_id: dm_rid.clone(),
                author: owner.clone(),
                text: "recent hi".into(),
                kind: MessageKind::Normal,
                created_at: now_ms - 1000,
                from_web: false,
            },
        )
        .await
        .unwrap();
        let (_, _, dms_before) = list_user_chat_lists(
            &pool,
            &cfg,
            &owner.id,
            "inst",
            &online,
            7 * 24 * 60 * 60 * 1000,
        )
        .await
        .unwrap();
        assert_eq!(dms_before.len(), 1);
        assert_eq!(dms_before[0].room_id, dm_rid);

        // Hide DM for owner at `now_ms`
        hide_dm_thread_for_user(&pool, &owner.id, &dm_rid, now_ms).await.unwrap();
        let (_, _, dms_hidden) = list_user_chat_lists(
            &pool,
            &cfg,
            &owner.id,
            "inst",
            &online,
            7 * 24 * 60 * 60 * 1000,
        )
        .await
        .unwrap();
        assert!(dms_hidden.is_empty(), "hidden DM should stay hidden until a newer message");

        // Peer still sees DM!
        let (_, _, peer_dms) = list_user_chat_lists(
            &pool,
            &cfg,
            &peer_b.id,
            "inst",
            &online,
            7 * 24 * 60 * 60 * 1000,
        )
        .await
        .unwrap();
        assert_eq!(peer_dms.len(), 1);

        // New message arrives -> unhide restores thread with history for both users
        insert_chat_message(
            &pool,
            "inst",
            &ChatMessage {
                id: "m_wake".into(),
                room_id: dm_rid.clone(),
                author: peer_b.clone(),
                text: "wake up".into(),
                kind: MessageKind::Normal,
                created_at: now_ms + 500,
                from_web: false,
            },
        )
        .await
        .unwrap();
        unhide_dm_thread_all(&pool, &dm_rid).await.unwrap();
        let (_, _, dms_restored) = list_user_chat_lists(
            &pool,
            &cfg,
            &owner.id,
            "inst",
            &online,
            7 * 24 * 60 * 60 * 1000,
        )
        .await
        .unwrap();
        assert_eq!(dms_restored.len(), 1);

        // Old DM >7d with zero recent messages is omitted from list
        let stale_rid = chatoverlay_shared::dm_room_id(&peer_a.id, &peer_b.id);
        insert_chat_message(
            &pool,
            "inst",
            &ChatMessage {
                id: "m_stale".into(),
                room_id: stale_rid.clone(),
                author: peer_a.clone(),
                text: "stale".into(),
                kind: MessageKind::Normal,
                created_at: old_ts,
                from_web: false,
            },
        )
        .await
        .unwrap();
        let (_, _, stale_list) = list_user_chat_lists(
            &pool,
            &cfg,
            &peer_a.id,
            "inst",
            &online,
            7 * 24 * 60 * 60 * 1000,
        )
        .await
        .unwrap();
        assert!(!stale_list.iter().any(|d| d.room_id == stale_rid));
    }
}
