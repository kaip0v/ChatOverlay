use chatoverlay_shared::{ChatMessage, MessageKind};
use chrono::{Datelike, FixedOffset, NaiveDate, TimeZone, Timelike, Utc};
use serde::Serialize;
use sqlx::{Row, SqlitePool};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const MSK_OFFSET_SECS: i32 = 3 * 3600;
const PAIR_MIN_MINUTES_THRESHOLD: u32 = 5;

fn msk_offset() -> FixedOffset {
    FixedOffset::east_opt(MSK_OFFSET_SECS).expect("valid UTC+3 offset")
}

/// Returns `(year, yyyymmdd, hour_0_23)` in Moscow time (`UTC+3`).
pub fn msk_date_parts(utc_ms: i64) -> (i32, i32, u32) {
    let dt = Utc
        .timestamp_millis_opt(utc_ms)
        .single()
        .unwrap_or_else(Utc::now)
        .with_timezone(&msk_offset());
    let y = dt.year();
    let ymd = y * 10_000 + (dt.month() as i32) * 100 + (dt.day() as i32);
    (y, ymd, dt.hour())
}

pub fn year_start_msk_ms(year: i32) -> i64 {
    let naive = NaiveDate::from_ymd_opt(year, 1, 1)
        .expect("valid Jan 1")
        .and_hms_opt(0, 0, 0)
        .expect("valid midnight");
    msk_offset()
        .from_local_datetime(&naive)
        .single()
        .expect("unambiguous fixed offset")
        .timestamp_millis()
}

/// Parses Roblox `place_id` from a room id like `inst:891852901:job-uuid`.
pub fn parse_place_id(room_id: &str) -> Option<&str> {
    let rest = room_id.strip_prefix("inst:")?;
    let place = rest.split(':').next()?.trim();
    if place.is_empty() || place.len() > 24 || !place.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(place)
}

#[derive(Debug, Default, Clone)]
struct DailyDelta {
    active_minutes: i64,
    sessions_count: i64,
    messages_count: i64,
    rp_messages_count: i64,
    hour_mask: i64,
}

#[derive(Debug, Default, Clone)]
struct PlaceDelta {
    active_minutes: i64,
    sessions_count: i64,
    messages_count: i64,
}

#[derive(Debug, Default, Clone)]
struct PairDelta {
    shared_minutes: i64,
    shared_sessions: i64,
}

#[derive(Debug, Default, Clone)]
struct GlobalDailyDelta {
    total_minutes: i64,
    total_messages: i64,
    peak_in_game: i64,
    peak_online: i64,
}

#[derive(Debug, Default)]
struct YearlyBuffer {
    daily: HashMap<(i32, String, i32), DailyDelta>,
    places: HashMap<(i32, String, String), PlaceDelta>,
    pairs: HashMap<(i32, String, String), PairDelta>,
    global_daily: HashMap<(i32, i32), GlobalDailyDelta>,
    /// Tracks continuous co-presence minutes per `(scoped_room_key, user_a, user_b)`.
    /// Pairs are only flushed into SQLite once they reach `PAIR_MIN_MINUTES_THRESHOLD`.
    active_pair_streaks: HashMap<(String, String, String), u32>,
    flush_count: u64,
    flush_errors: u64,
    last_flush_at: Option<i64>,
    last_error: Option<String>,
}

impl YearlyBuffer {
    fn pending_entries(&self) -> usize {
        self.daily.len() + self.places.len() + self.pairs.len() + self.global_daily.len()
    }

    fn take_batch(&mut self) -> YearlyBatch {
        YearlyBatch {
            daily: std::mem::take(&mut self.daily),
            places: std::mem::take(&mut self.places),
            pairs: std::mem::take(&mut self.pairs),
            global_daily: std::mem::take(&mut self.global_daily),
        }
    }

    fn restore_batch(&mut self, batch: YearlyBatch) {
        for (k, d) in batch.daily {
            let e = self.daily.entry(k).or_default();
            e.active_minutes += d.active_minutes;
            e.sessions_count += d.sessions_count;
            e.messages_count += d.messages_count;
            e.rp_messages_count += d.rp_messages_count;
            e.hour_mask |= d.hour_mask;
        }
        for (k, d) in batch.places {
            let e = self.places.entry(k).or_default();
            e.active_minutes += d.active_minutes;
            e.sessions_count += d.sessions_count;
            e.messages_count += d.messages_count;
        }
        for (k, d) in batch.pairs {
            let e = self.pairs.entry(k).or_default();
            e.shared_minutes += d.shared_minutes;
            e.shared_sessions += d.shared_sessions;
        }
        for (k, d) in batch.global_daily {
            let e = self.global_daily.entry(k).or_default();
            e.total_minutes += d.total_minutes;
            e.total_messages += d.total_messages;
            e.peak_in_game = e.peak_in_game.max(d.peak_in_game);
            e.peak_online = e.peak_online.max(d.peak_online);
        }
    }
}

struct YearlyBatch {
    daily: HashMap<(i32, String, i32), DailyDelta>,
    places: HashMap<(i32, String, String), PlaceDelta>,
    pairs: HashMap<(i32, String, String), PairDelta>,
    global_daily: HashMap<(i32, i32), GlobalDailyDelta>,
}

impl YearlyBatch {
    fn is_empty(&self) -> bool {
        self.daily.is_empty()
            && self.places.is_empty()
            && self.pairs.is_empty()
            && self.global_daily.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct RoomPresenceSnapshot {
    pub scoped_key: String,
    pub place_id: String,
    pub sorted_ext_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AnalyticsMinuteSnapshot {
    pub total_online: usize,
    pub active_rooms: Vec<RoomPresenceSnapshot>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct YearlyYearStats {
    pub year: i32,
    pub unique_users: i64,
    pub daily_rows: i64,
    pub place_rows: i64,
    pub pair_rows: i64,
    pub total_minutes: i64,
    pub total_messages: i64,
    pub total_sessions: i64,
    pub peak_in_game: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminYearlyAnalyticsStatus {
    pub server_now_ms: i64,
    pub target_year: i32,
    pub target_start_ms: i64,
    pub target_end_ms: i64,
    pub is_active_2027: bool,
    pub stats_2026: YearlyYearStats,
    pub stats_2027: YearlyYearStats,
    pub db_size_bytes: i64,
    pub pending_ram_entries: usize,
    pub active_pair_streaks: usize,
    pub flush_count: u64,
    pub flush_errors: u64,
    pub last_flush_at: Option<i64>,
    pub last_error: Option<String>,
}

pub struct YearlyCollector {
    buf: Mutex<YearlyBuffer>,
}

impl YearlyCollector {
    pub fn new() -> Self {
        Self {
            buf: Mutex::new(YearlyBuffer::default()),
        }
    }

    pub fn record_place_join(&self, ext_id: &str, place_id: &str) {
        self.record_place_join_at(ext_id, place_id, Utc::now().timestamp_millis());
    }

    pub fn record_place_join_at(&self, ext_id: &str, place_id: &str, utc_ms: i64) {
        let clean_ext = ext_id.trim();
        let clean_place = place_id.trim();
        if clean_ext.is_empty() || clean_place.is_empty() {
            return;
        }
        let (year, day_ymd, hour) = msk_date_parts(utc_ms);
        let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");
        let daily = guard
            .daily
            .entry((year, clean_ext.to_string(), day_ymd))
            .or_default();
        daily.sessions_count += 1;
        daily.hour_mask |= 1i64 << hour;

        let place = guard
            .places
            .entry((year, clean_ext.to_string(), clean_place.to_string()))
            .or_default();
        place.sessions_count += 1;
    }

    pub fn record_message(&self, msg: &ChatMessage) {
        self.record_message_at(msg, Utc::now().timestamp_millis());
    }

    pub fn record_message_at(&self, msg: &ChatMessage, utc_ms: i64) {
        let Some(ext_id) = msg
            .author
            .external_user_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        let (year, day_ymd, hour) = msk_date_parts(utc_ms);
        let is_rp = msg.kind == MessageKind::RpAction;
        let place_id = parse_place_id(&msg.room_id).map(str::to_string);

        let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");
        let daily = guard
            .daily
            .entry((year, ext_id.to_string(), day_ymd))
            .or_default();
        daily.messages_count += 1;
        if is_rp {
            daily.rp_messages_count += 1;
        }
        daily.hour_mask |= 1i64 << hour;

        if let Some(pid) = place_id {
            let place = guard
                .places
                .entry((year, ext_id.to_string(), pid))
                .or_default();
            place.messages_count += 1;
        }

        let global = guard.global_daily.entry((year, day_ymd)).or_default();
        global.total_messages += 1;
    }

    pub fn sample_online_minute(&self, snapshot: AnalyticsMinuteSnapshot) {
        self.sample_online_minute_at(snapshot, Utc::now().timestamp_millis());
    }

    pub fn sample_online_minute_at(&self, snapshot: AnalyticsMinuteSnapshot, utc_ms: i64) {
        let (year, day_ymd, hour) = msk_date_parts(utc_ms);
        let hour_bit = 1i64 << hour;

        let mut distinct_in_game: HashSet<String> = HashSet::new();
        let mut distinct_user_places: HashSet<(String, String)> = HashSet::new();
        let mut touched_streaks: HashSet<(String, String, String)> = HashSet::new();

        for room in &snapshot.active_rooms {
            for ext in &room.sorted_ext_ids {
                distinct_in_game.insert(ext.clone());
                distinct_user_places.insert((ext.clone(), room.place_id.clone()));
            }
            if room.sorted_ext_ids.len() >= 2 {
                for i in 0..room.sorted_ext_ids.len() {
                    for j in (i + 1)..room.sorted_ext_ids.len() {
                        let a = &room.sorted_ext_ids[i];
                        let b = &room.sorted_ext_ids[j];
                        let (lo, hi) = if a <= b {
                            (a.clone(), b.clone())
                        } else {
                            (b.clone(), a.clone())
                        };
                        touched_streaks.insert((room.scoped_key.clone(), lo, hi));
                    }
                }
            }
        }

        let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");

        // Drop streaks for any pair no longer together in the same room.
        guard
            .active_pair_streaks
            .retain(|k, _| touched_streaks.contains(k));

        for ext_id in &distinct_in_game {
            let daily = guard.daily.entry((year, ext_id.clone(), day_ymd)).or_default();
            daily.active_minutes += 1;
            daily.hour_mask |= hour_bit;
        }

        for (ext_id, place_id) in distinct_user_places {
            let place = guard
                .places
                .entry((year, ext_id, place_id))
                .or_default();
            place.active_minutes += 1;
        }

        for key in touched_streaks {
            let next_streak = {
                let entry = guard.active_pair_streaks.entry(key.clone()).or_insert(0);
                *entry = entry.saturating_add(1);
                *entry
            };
            if next_streak == PAIR_MIN_MINUTES_THRESHOLD {
                let pair = guard
                    .pairs
                    .entry((year, key.1, key.2))
                    .or_default();
                pair.shared_minutes += i64::from(PAIR_MIN_MINUTES_THRESHOLD);
                pair.shared_sessions += 1;
            } else if next_streak > PAIR_MIN_MINUTES_THRESHOLD {
                let pair = guard
                    .pairs
                    .entry((year, key.1, key.2))
                    .or_default();
                pair.shared_minutes += 1;
            }
        }

        if snapshot.total_online > 0 || !distinct_in_game.is_empty() {
            let global = guard.global_daily.entry((year, day_ymd)).or_default();
            global.total_minutes += distinct_in_game.len() as i64;
            global.peak_in_game = global.peak_in_game.max(distinct_in_game.len() as i64);
            global.peak_online = global.peak_online.max(snapshot.total_online as i64);
        }
    }

    pub async fn flush_to_db(&self, pool: &SqlitePool) -> Result<(), sqlx::Error> {
        let batch = {
            let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");
            guard.take_batch()
        };

        if batch.is_empty() {
            let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");
            guard.last_flush_at = Some(Utc::now().timestamp_millis());
            return Ok(());
        }

        match persist_batch(pool, &batch).await {
            Ok(()) => {
                let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");
                guard.flush_count = guard.flush_count.saturating_add(1);
                guard.last_flush_at = Some(Utc::now().timestamp_millis());
                guard.last_error = None;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");
                guard.restore_batch(batch);
                guard.flush_errors = guard.flush_errors.saturating_add(1);
                guard.last_error = Some(msg);
                Err(err)
            }
        }
    }

    pub async fn query_admin_status(&self, pool: &SqlitePool) -> AdminYearlyAnalyticsStatus {
        let now_ms = Utc::now().timestamp_millis();
        let start_2027 = year_start_msk_ms(2027);
        let end_2027 = year_start_msk_ms(2028);

        let stats_2026 = query_year_stats(pool, 2026).await.unwrap_or(YearlyYearStats {
            year: 2026,
            ..Default::default()
        });
        let stats_2027 = query_year_stats(pool, 2027).await.unwrap_or(YearlyYearStats {
            year: 2027,
            ..Default::default()
        });
        let db_size_bytes = query_sqlite_size_bytes(pool).await.unwrap_or(0);

        let guard = self.buf.lock().expect("yearly analytics mutex poisoned");
        AdminYearlyAnalyticsStatus {
            server_now_ms: now_ms,
            target_year: 2027,
            target_start_ms: start_2027,
            target_end_ms: end_2027,
            is_active_2027: now_ms >= start_2027,
            stats_2026,
            stats_2027,
            db_size_bytes,
            pending_ram_entries: guard.pending_entries(),
            active_pair_streaks: guard.active_pair_streaks.len(),
            flush_count: guard.flush_count,
            flush_errors: guard.flush_errors,
            last_flush_at: guard.last_flush_at,
            last_error: guard.last_error.clone(),
        }
    }
}

async fn persist_batch(pool: &SqlitePool, batch: &YearlyBatch) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;

    for ((year, ext_id, day_ymd), d) in &batch.daily {
        sqlx::query(
            r#"
            INSERT INTO yearly_user_daily
                (year, roblox_user_id, day_ymd, active_minutes, sessions_count, messages_count, rp_messages_count, hour_mask)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(year, roblox_user_id, day_ymd) DO UPDATE SET
                active_minutes = yearly_user_daily.active_minutes + excluded.active_minutes,
                sessions_count = yearly_user_daily.sessions_count + excluded.sessions_count,
                messages_count = yearly_user_daily.messages_count + excluded.messages_count,
                rp_messages_count = yearly_user_daily.rp_messages_count + excluded.rp_messages_count,
                hour_mask = yearly_user_daily.hour_mask | excluded.hour_mask
            "#,
        )
        .bind(year)
        .bind(ext_id)
        .bind(day_ymd)
        .bind(d.active_minutes)
        .bind(d.sessions_count)
        .bind(d.messages_count)
        .bind(d.rp_messages_count)
        .bind(d.hour_mask)
        .execute(&mut *tx)
        .await?;
    }

    for ((year, ext_id, place_id), d) in &batch.places {
        sqlx::query(
            r#"
            INSERT INTO yearly_user_places
                (year, roblox_user_id, place_id, active_minutes, sessions_count, messages_count)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(year, roblox_user_id, place_id) DO UPDATE SET
                active_minutes = yearly_user_places.active_minutes + excluded.active_minutes,
                sessions_count = yearly_user_places.sessions_count + excluded.sessions_count,
                messages_count = yearly_user_places.messages_count + excluded.messages_count
            "#,
        )
        .bind(year)
        .bind(ext_id)
        .bind(place_id)
        .bind(d.active_minutes)
        .bind(d.sessions_count)
        .bind(d.messages_count)
        .execute(&mut *tx)
        .await?;
    }

    for ((year, user_a, user_b), d) in &batch.pairs {
        sqlx::query(
            r#"
            INSERT INTO yearly_user_pairs
                (year, user_a, user_b, shared_minutes, shared_sessions)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(year, user_a, user_b) DO UPDATE SET
                shared_minutes = yearly_user_pairs.shared_minutes + excluded.shared_minutes,
                shared_sessions = yearly_user_pairs.shared_sessions + excluded.shared_sessions
            "#,
        )
        .bind(year)
        .bind(user_a)
        .bind(user_b)
        .bind(d.shared_minutes)
        .bind(d.shared_sessions)
        .execute(&mut *tx)
        .await?;
    }

    for ((year, day_ymd), d) in &batch.global_daily {
        sqlx::query(
            r#"
            INSERT INTO yearly_global_daily
                (year, day_ymd, total_minutes, total_messages, peak_in_game, peak_online)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(year, day_ymd) DO UPDATE SET
                total_minutes = yearly_global_daily.total_minutes + excluded.total_minutes,
                total_messages = yearly_global_daily.total_messages + excluded.total_messages,
                peak_in_game = MAX(yearly_global_daily.peak_in_game, excluded.peak_in_game),
                peak_online = MAX(yearly_global_daily.peak_online, excluded.peak_online)
            "#,
        )
        .bind(year)
        .bind(day_ymd)
        .bind(d.total_minutes)
        .bind(d.total_messages)
        .bind(d.peak_in_game)
        .bind(d.peak_online)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

async fn query_year_stats(pool: &SqlitePool, year: i32) -> Result<YearlyYearStats, sqlx::Error> {
    let daily_row = sqlx::query(
        r#"
        SELECT
            COUNT(DISTINCT roblox_user_id) AS unique_users,
            COUNT(*) AS daily_rows,
            COALESCE(SUM(active_minutes), 0) AS total_minutes,
            COALESCE(SUM(messages_count), 0) AS total_messages,
            COALESCE(SUM(sessions_count), 0) AS total_sessions
        FROM yearly_user_daily
        WHERE year = ?1
        "#,
    )
    .bind(year)
    .fetch_one(pool)
    .await?;

    let place_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM yearly_user_places WHERE year = ?1",
    )
    .bind(year)
    .fetch_one(pool)
    .await?;

    let pair_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM yearly_user_pairs WHERE year = ?1",
    )
    .bind(year)
    .fetch_one(pool)
    .await?;

    let peak_in_game: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(peak_in_game), 0) FROM yearly_global_daily WHERE year = ?1",
    )
    .bind(year)
    .fetch_one(pool)
    .await?;

    Ok(YearlyYearStats {
        year,
        unique_users: daily_row.get::<i64, _>("unique_users"),
        daily_rows: daily_row.get::<i64, _>("daily_rows"),
        place_rows,
        pair_rows,
        total_minutes: daily_row.get::<i64, _>("total_minutes"),
        total_messages: daily_row.get::<i64, _>("total_messages"),
        total_sessions: daily_row.get::<i64, _>("total_sessions"),
        peak_in_game,
    })
}

async fn query_sqlite_size_bytes(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
    let page_count: i64 = sqlx::query_scalar("PRAGMA page_count").fetch_one(pool).await?;
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size").fetch_one(pool).await?;
    Ok(page_count.saturating_mul(page_size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_pool;
    use chatoverlay_shared::UserSummary;

    fn make_msg(ext_id: &str, room_id: &str, kind: MessageKind) -> ChatMessage {
        ChatMessage {
            id: "m1".to_string(),
            room_id: room_id.to_string(),
            author: UserSummary {
                id: "u1".to_string(),
                username: "player1".to_string(),
                display_name: "PlayerOne".to_string(),
                verified: false,
                verified_note: None,
                hide_verification: false,
                active_badge: None,
                badges: Vec::new(),
                role_color: None,
                role_name: None,
                external_user_id: Some(ext_id.to_string()),
                external_username: Some("player1".to_string()),
                custom_prefix: None,
                custom_prefix_color: None,
                custom_nick: None,
                custom_suffix: None,
                custom_suffix_color: None,
                web_linked: false,
                can_hide_server: false,
            },
            text: "hello".to_string(),
            kind,
            created_at: 0,
            from_web: false,
        }
    }

    #[test]
    fn msk_boundary_switches_to_2027_at_21_00_utc_dec_31() {
        let before_midnight_msk = year_start_msk_ms(2027) - 1000; // 2026-12-31 23:59:59 MSK
        assert_eq!(msk_date_parts(before_midnight_msk), (2026, 20261231, 23));

        let exact_midnight_msk = year_start_msk_ms(2027); // 2027-01-01 00:00:00 MSK
        assert_eq!(msk_date_parts(exact_midnight_msk), (2027, 20270101, 0));
    }

    #[tokio::test]
    async fn collector_buffers_threshold_pairs_and_flushes_to_sqlite() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let collector = YearlyCollector::new();
        let ts_2027 = year_start_msk_ms(2027) + 3600_000; // 2027-01-01 01:00 MSK

        collector.record_place_join_at("1001", "891852901", ts_2027);
        collector.record_message_at(
            &make_msg("1001", "inst:891852901:job1", MessageKind::RpAction),
            ts_2027,
        );

        // 4 minutes together -> below 5-min threshold, must NOT persist pair
        for min in 0..4 {
            collector.sample_online_minute_at(
                AnalyticsMinuteSnapshot {
                    total_online: 3,
                    active_rooms: vec![RoomPresenceSnapshot {
                        scoped_key: "ver1|inst:891852901:job1".to_string(),
                        place_id: "891852901".to_string(),
                        sorted_ext_ids: vec!["1001".to_string(), "1002".to_string()],
                    }],
                },
                ts_2027 + min * 60_000,
            );
        }
        // Leave before minute 5 -> streak cleared
        collector.sample_online_minute_at(
            AnalyticsMinuteSnapshot {
                total_online: 1,
                active_rooms: vec![],
            },
            ts_2027 + 4 * 60_000,
        );

        // Now 1001 + 1003 stay together for 6 minutes -> emits 6 shared minutes & 1 shared session
        for min in 5..11 {
            collector.sample_online_minute_at(
                AnalyticsMinuteSnapshot {
                    total_online: 2,
                    active_rooms: vec![RoomPresenceSnapshot {
                        scoped_key: "ver1|inst:891852901:job2".to_string(),
                        place_id: "891852901".to_string(),
                        sorted_ext_ids: vec!["1001".to_string(), "1003".to_string()],
                    }],
                },
                ts_2027 + min * 60_000,
            );
        }

        collector.flush_to_db(&pool).await.unwrap();
        let status = collector.query_admin_status(&pool).await;
        assert_eq!(status.stats_2027.unique_users, 3);
        assert_eq!(status.stats_2027.total_messages, 1);
        assert_eq!(status.stats_2027.total_sessions, 1);
        assert_eq!(status.stats_2027.pair_rows, 1);
        assert_eq!(status.flush_errors, 0);

        let pair_mins: i64 = sqlx::query_scalar(
            "SELECT shared_minutes FROM yearly_user_pairs WHERE year = 2027 AND user_a = '1001' AND user_b = '1003'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(pair_mins, 6);
    }
}
