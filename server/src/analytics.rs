use chatoverlay_shared::{ChatMessage, MessageKind};
use chrono::{Datelike, FixedOffset, NaiveDate, TimeZone, Timelike, Utc};
use serde::Serialize;
use sqlx::{Row, SqlitePool};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const MSK_OFFSET_SECS: i32 = 3 * 3600;
const PAIR_MIN_MINUTES_THRESHOLD: u32 = 5;
const RECONNECT_SESSION_DEDUP_MS: i64 = 5 * 60 * 1000;
const JOIN_DEDUP_TTL_MS: i64 = 10 * 60 * 1000;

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
    ooc_messages_count: i64,
    dm_messages_count: i64,
    public_messages_count: i64,
    inline_rp_messages_count: i64,
    emoji_count: i64,
    mentions_sent_count: i64,
    max_session_minutes: i64,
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
    /// Tracks continuous in-game active minutes per `external_user_id` for `max_session_minutes`.
    active_user_streaks: HashMap<String, u32>,
    /// Deduplicates rapid WS reconnects to the same `room_id` within `RECONNECT_SESSION_DEDUP_MS`.
    recent_room_joins: HashMap<(String, String), i64>,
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
        let now_ms = Utc::now().timestamp_millis();
        self.recent_room_joins
            .retain(|_, ts| now_ms.saturating_sub(*ts) < JOIN_DEDUP_TTL_MS);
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
            e.ooc_messages_count += d.ooc_messages_count;
            e.dm_messages_count += d.dm_messages_count;
            e.public_messages_count += d.public_messages_count;
            e.inline_rp_messages_count += d.inline_rp_messages_count;
            e.emoji_count += d.emoji_count;
            e.mentions_sent_count += d.mentions_sent_count;
            e.max_session_minutes = e.max_session_minutes.max(d.max_session_minutes);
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
    pub collection_started_ymd: Option<i32>,
    pub combined_stats: YearlyYearStats,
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

    #[allow(dead_code)]
    pub fn record_place_join(&self, ext_id: &str, place_id: &str) {
        self.record_place_join_at(ext_id, place_id, Utc::now().timestamp_millis());
    }

    #[allow(dead_code)]
    pub fn record_place_join_at(&self, ext_id: &str, place_id: &str, utc_ms: i64) {
        self.record_place_join_in_room_at(ext_id, place_id, place_id, utc_ms);
    }

    pub fn record_place_join_in_room(&self, ext_id: &str, room_id: &str, place_id: &str) {
        self.record_place_join_in_room_at(ext_id, room_id, place_id, Utc::now().timestamp_millis());
    }

    pub fn record_place_join_in_room_at(
        &self,
        ext_id: &str,
        room_id: &str,
        place_id: &str,
        utc_ms: i64,
    ) {
        let clean_ext = ext_id.trim();
        let clean_room = room_id.trim();
        let clean_place = place_id.trim();
        if clean_ext.is_empty() || clean_room.is_empty() || clean_place.is_empty() {
            return;
        }
        let (year, day_ymd, hour) = msk_date_parts(utc_ms);
        let mut guard = self.buf.lock().expect("yearly analytics mutex poisoned");
        let dedup_key = (clean_ext.to_string(), clean_room.to_string());
        if let Some(prev_ms) = guard.recent_room_joins.get_mut(&dedup_key) {
            if utc_ms.saturating_sub(*prev_ms) < RECONNECT_SESSION_DEDUP_MS {
                *prev_ms = utc_ms;
                let daily = guard
                    .daily
                    .entry((year, clean_ext.to_string(), day_ymd))
                    .or_default();
                daily.hour_mask |= 1i64 << hour;
                return;
            }
        }
        guard.recent_room_joins.insert(dedup_key, utc_ms);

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
        let is_ooc = msg.kind == MessageKind::Ooc;
        let is_dm = msg.room_id.starts_with("dm:");
        let is_public = msg.room_id.starts_with("inst:")
            || msg.room_id.starts_with("world:")
            || msg.room_id.starts_with("chan:");
        let has_inline_rp = msg.kind == MessageKind::Normal && contains_inline_rp(&msg.text);
        let emojis = count_emojis(&msg.text);
        let mentions = count_mentions(&msg.text);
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
        if is_ooc {
            daily.ooc_messages_count += 1;
        }
        if is_dm {
            daily.dm_messages_count += 1;
        }
        if is_public {
            daily.public_messages_count += 1;
        }
        if has_inline_rp {
            daily.inline_rp_messages_count += 1;
        }
        daily.emoji_count += emojis;
        daily.mentions_sent_count += mentions;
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

        // Drop streaks for any user or pair no longer present in game rooms.
        guard
            .active_user_streaks
            .retain(|ext_id, _| distinct_in_game.contains(ext_id));
        guard
            .active_pair_streaks
            .retain(|k, _| touched_streaks.contains(k));

        for ext_id in &distinct_in_game {
            let streak = {
                let entry = guard.active_user_streaks.entry(ext_id.clone()).or_insert(0);
                *entry = entry.saturating_add(1);
                *entry
            };
            let daily = guard.daily.entry((year, ext_id.clone(), day_ymd)).or_default();
            daily.active_minutes += 1;
            daily.max_session_minutes = daily.max_session_minutes.max(i64::from(streak));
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

        let stats_2026 = query_year_stats_range(pool, 2026, 2026, 2026)
            .await
            .unwrap_or(YearlyYearStats {
                year: 2026,
                ..Default::default()
            });
        let stats_2027 = query_year_stats_range(pool, 2027, 2027, 2027)
            .await
            .unwrap_or(YearlyYearStats {
                year: 2027,
                ..Default::default()
            });
        let combined_stats = query_year_stats_range(pool, 2027, 2026, 2027)
            .await
            .unwrap_or(YearlyYearStats {
                year: 2027,
                ..Default::default()
            });
        let collection_started_ymd = sqlx::query_scalar::<_, Option<i32>>(
            "SELECT MIN(day_ymd) FROM yearly_user_daily WHERE year BETWEEN 2026 AND 2027",
        )
        .fetch_one(pool)
        .await
        .ok()
        .flatten();
        let db_size_bytes = query_sqlite_size_bytes(pool).await.unwrap_or(0);

        let guard = self.buf.lock().expect("yearly analytics mutex poisoned");
        AdminYearlyAnalyticsStatus {
            server_now_ms: now_ms,
            target_year: 2027,
            target_start_ms: start_2027,
            target_end_ms: end_2027,
            is_active_2027: now_ms >= start_2027,
            collection_started_ymd,
            combined_stats,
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
            INSERT INTO yearly_user_daily (
                year, roblox_user_id, day_ymd, active_minutes, sessions_count,
                messages_count, rp_messages_count, ooc_messages_count, dm_messages_count,
                public_messages_count, inline_rp_messages_count, emoji_count,
                mentions_sent_count, max_session_minutes, hour_mask
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
            ON CONFLICT(year, roblox_user_id, day_ymd) DO UPDATE SET
                active_minutes = yearly_user_daily.active_minutes + excluded.active_minutes,
                sessions_count = yearly_user_daily.sessions_count + excluded.sessions_count,
                messages_count = yearly_user_daily.messages_count + excluded.messages_count,
                rp_messages_count = yearly_user_daily.rp_messages_count + excluded.rp_messages_count,
                ooc_messages_count = yearly_user_daily.ooc_messages_count + excluded.ooc_messages_count,
                dm_messages_count = yearly_user_daily.dm_messages_count + excluded.dm_messages_count,
                public_messages_count = yearly_user_daily.public_messages_count + excluded.public_messages_count,
                inline_rp_messages_count = yearly_user_daily.inline_rp_messages_count + excluded.inline_rp_messages_count,
                emoji_count = yearly_user_daily.emoji_count + excluded.emoji_count,
                mentions_sent_count = yearly_user_daily.mentions_sent_count + excluded.mentions_sent_count,
                max_session_minutes = MAX(yearly_user_daily.max_session_minutes, excluded.max_session_minutes),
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
        .bind(d.ooc_messages_count)
        .bind(d.dm_messages_count)
        .bind(d.public_messages_count)
        .bind(d.inline_rp_messages_count)
        .bind(d.emoji_count)
        .bind(d.mentions_sent_count)
        .bind(d.max_session_minutes)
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

async fn query_year_stats_range(
    pool: &SqlitePool,
    label_year: i32,
    from_year: i32,
    to_year: i32,
) -> Result<YearlyYearStats, sqlx::Error> {
    let daily_row = sqlx::query(
        r#"
        SELECT
            COUNT(DISTINCT roblox_user_id) AS unique_users,
            COUNT(*) AS daily_rows,
            COALESCE(SUM(active_minutes), 0) AS total_minutes,
            COALESCE(SUM(messages_count), 0) AS total_messages,
            COALESCE(SUM(sessions_count), 0) AS total_sessions
        FROM yearly_user_daily
        WHERE year BETWEEN ?1 AND ?2
        "#,
    )
    .bind(from_year)
    .bind(to_year)
    .fetch_one(pool)
    .await?;

    let place_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM (SELECT DISTINCT roblox_user_id, place_id FROM yearly_user_places WHERE year BETWEEN ?1 AND ?2)",
    )
    .bind(from_year)
    .bind(to_year)
    .fetch_one(pool)
    .await?;

    let pair_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM (SELECT DISTINCT user_a, user_b FROM yearly_user_pairs WHERE year BETWEEN ?1 AND ?2)",
    )
    .bind(from_year)
    .bind(to_year)
    .fetch_one(pool)
    .await?;

    let peak_in_game: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(peak_in_game), 0) FROM yearly_global_daily WHERE year BETWEEN ?1 AND ?2",
    )
    .bind(from_year)
    .bind(to_year)
    .fetch_one(pool)
    .await?;

    Ok(YearlyYearStats {
        year: label_year,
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

fn contains_inline_rp(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            let is_double = i + 1 < bytes.len() && bytes[i + 1] == b'*';
            let delim = if is_double { "**" } else { "*" };
            let start = i + delim.len();
            if let Some(rel) = text[start..].find(delim) {
                let inner = &text[start..start + rel];
                if !inner.is_empty() && !inner.contains('\n') && inner.chars().any(|c| !c.is_whitespace() && c != '*') {
                    return true;
                }
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }
    false
}

fn is_emoji_base(cp: u32) -> bool {
    matches!(
        cp,
        0x1F300..=0x1FAFF
            | 0x2600..=0x27BF
            | 0x2300..=0x23FF
            | 0x1F000..=0x1F0FF
            | 0x1F1E6..=0x1F1FF
    ) && !(0x1F3FB..=0x1F3FF).contains(&cp)
}

fn count_emojis(text: &str) -> i64 {
    let mut count = 0i64;
    let mut in_zwj = false;
    for ch in text.chars() {
        let cp = ch as u32;
        if cp == 0x200D {
            in_zwj = true;
            continue;
        }
        if cp == 0xFE0F || cp == 0xFE0E || (0x1F3FB..=0x1F3FF).contains(&cp) {
            continue;
        }
        if is_emoji_base(cp) {
            if !in_zwj {
                count += 1;
            }
            in_zwj = false;
        } else {
            in_zwj = false;
        }
    }
    count
}

fn is_mention_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || ch == '_'
        || ('\u{0400}'..='\u{04FF}').contains(&ch)
}

fn count_mentions(text: &str) -> i64 {
    let mut count = 0i64;
    let mut prev_word = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '@' && !prev_word {
            let mut len = 0usize;
            while let Some(&next) = chars.peek() {
                if is_mention_char(next) {
                    len += 1;
                    chars.next();
                } else {
                    break;
                }
            }
            if len >= 2 {
                count += 1;
            }
            prev_word = len > 0;
        } else {
            prev_word = is_mention_char(ch);
        }
    }
    count
}

/// Internal cross-year recap summary ready for future December/annual report UIs.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct YearlyRecapRangeSummary {
    pub active_days: i64,
    pub active_minutes: i64,
    pub max_session_minutes: i64,
    pub sessions_count: i64,
    pub messages_count: i64,
    pub rp_messages_count: i64,
    pub inline_rp_messages_count: i64,
    pub ooc_messages_count: i64,
    pub dm_messages_count: i64,
    pub public_messages_count: i64,
    pub emoji_count: i64,
    pub mentions_sent_count: i64,
    pub combined_hour_mask: i64,
}

#[allow(dead_code)]
pub async fn query_user_recap_range(
    pool: &SqlitePool,
    roblox_user_ids: &[String],
    from_ymd: i32,
    to_ymd: i32,
) -> Result<YearlyRecapRangeSummary, sqlx::Error> {
    if roblox_user_ids.is_empty() || from_ymd > to_ymd {
        return Ok(YearlyRecapRangeSummary::default());
    }
    let placeholders = (0..roblox_user_ids.len())
        .map(|i| format!("?{}", i + 3))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        r#"
        SELECT
            day_ymd,
            active_minutes,
            sessions_count,
            messages_count,
            rp_messages_count,
            ooc_messages_count,
            dm_messages_count,
            public_messages_count,
            inline_rp_messages_count,
            emoji_count,
            mentions_sent_count,
            max_session_minutes,
            hour_mask
        FROM yearly_user_daily
        WHERE day_ymd BETWEEN ?1 AND ?2
          AND roblox_user_id IN ({placeholders})
        "#
    );
    let mut q = sqlx::query(&sql).bind(from_ymd).bind(to_ymd);
    for id in roblox_user_ids {
        q = q.bind(id);
    }
    let rows = q.fetch_all(pool).await?;
    let mut out = YearlyRecapRangeSummary::default();
    let mut active_days_set = HashSet::new();
    for r in rows {
        let day: i32 = r.try_get("day_ymd")?;
        let mins: i64 = r.try_get("active_minutes")?;
        let msgs: i64 = r.try_get("messages_count")?;
        if mins > 0 || msgs > 0 {
            active_days_set.insert(day);
        }
        out.active_minutes += mins;
        out.sessions_count += r.try_get::<i64, _>("sessions_count")?;
        out.messages_count += msgs;
        out.rp_messages_count += r.try_get::<i64, _>("rp_messages_count")?;
        out.ooc_messages_count += r.try_get::<i64, _>("ooc_messages_count")?;
        out.dm_messages_count += r.try_get::<i64, _>("dm_messages_count")?;
        out.public_messages_count += r.try_get::<i64, _>("public_messages_count")?;
        out.inline_rp_messages_count += r.try_get::<i64, _>("inline_rp_messages_count")?;
        out.emoji_count += r.try_get::<i64, _>("emoji_count")?;
        out.mentions_sent_count += r.try_get::<i64, _>("mentions_sent_count")?;
        out.max_session_minutes = out
            .max_session_minutes
            .max(r.try_get::<i64, _>("max_session_minutes")?);
        out.combined_hour_mask |= r.try_get::<i64, _>("hour_mask")?;
    }
    out.active_days = active_days_set.len() as i64;
    Ok(out)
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
                from_web: false,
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

    #[tokio::test]
    async fn reconnect_dedup_extended_counters_and_december_cross_year_range() {
        let pool = init_pool("sqlite::memory:").await.unwrap();
        let collector = YearlyCollector::new();
        let ts_dec_2026 = year_start_msk_ms(2027) - 24 * 3600_000; // 2026-12-31 00:00 MSK
        let ts_jan_2027 = year_start_msk_ms(2027) + 3600_000; // 2027-01-01 01:00 MSK

        // Rapid WS reconnect to same room within 5 min must NOT inflate sessions_count.
        collector.record_place_join_in_room_at("1001", "inst:891852901:job1", "891852901", ts_dec_2026);
        collector.record_place_join_in_room_at("1001", "inst:891852901:job1", "891852901", ts_dec_2026 + 60_000);
        // Switching to a different server job DOES count as a new session.
        collector.record_place_join_in_room_at("1001", "inst:891852901:job2", "891852901", ts_dec_2026 + 90_000);

        // Rich message types: inline RP + emoji + mention, OOC, DM.
        let mut m1 = make_msg("1001", "inst:891852901:job1", MessageKind::Normal);
        m1.text = "Привет @Vega *махнул рукой* 😄🔥".to_string();
        collector.record_message_at(&m1, ts_dec_2026);

        let mut m2 = make_msg("1001", "inst:891852901:job1", MessageKind::Ooc);
        m2.text = "// погнали".to_string();
        collector.record_message_at(&m2, ts_jan_2027);

        let mut m3 = make_msg("1001", "dm:u1:u2", MessageKind::Normal);
        m3.text = "в лс".to_string();
        collector.record_message_at(&m3, ts_jan_2027);

        // 3 consecutive minutes online in 2027 -> max_session_minutes = 3
        for min in 0..3 {
            collector.sample_online_minute_at(
                AnalyticsMinuteSnapshot {
                    total_online: 1,
                    active_rooms: vec![RoomPresenceSnapshot {
                        scoped_key: "ver1|inst:891852901:job1".to_string(),
                        place_id: "891852901".to_string(),
                        sorted_ext_ids: vec!["1001".to_string()],
                    }],
                },
                ts_jan_2027 + min * 60_000,
            );
        }

        collector.flush_to_db(&pool).await.unwrap();

        let range = query_user_recap_range(
            &pool,
            &["1001".to_string()],
            20261218,
            20271220,
        )
        .await
        .unwrap();
        assert_eq!(range.active_days, 2);
        assert_eq!(range.sessions_count, 2);
        assert_eq!(range.messages_count, 3);
        assert_eq!(range.public_messages_count, 2);
        assert_eq!(range.dm_messages_count, 1);
        assert_eq!(range.ooc_messages_count, 1);
        assert_eq!(range.inline_rp_messages_count, 1);
        assert_eq!(range.emoji_count, 2);
        assert_eq!(range.mentions_sent_count, 1);
        assert_eq!(range.max_session_minutes, 3);

        let admin_status = collector.query_admin_status(&pool).await;
        assert_eq!(admin_status.collection_started_ymd, Some(20261231));
        assert_eq!(admin_status.combined_stats.unique_users, 1);
        assert_eq!(admin_status.combined_stats.total_messages, 3);
        assert_eq!(admin_status.combined_stats.total_sessions, 2);
    }
}
