use crate::analytics::{
    parse_place_id, AnalyticsMinuteSnapshot, RoomPresenceSnapshot, YearlyCollector,
};
use crate::config::AppConfig;
use crate::rate_limit::{IpLockout, SlidingRateLimiter};
use chatoverlay_shared::{
    encode_server_packet, AdminAnnouncementView, ChatAnnouncement, ChatMessage, ServerPacket,
    UpdateManifest, UserSummary,
};
use sqlx::{Row, SqlitePool};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, RwLock};

pub const ROOM_RING_BUFFER_CAPACITY: usize = 40;
/// TTL for cached Roblox game titles & 512x512 icons so updates to a place propagate regularly.
pub const PLACE_META_CACHE_TTL_MS: i64 = 6 * 60 * 60 * 1000;
const MAX_PLACE_META_RAM_ENTRIES: usize = 4096;

fn insert_place_cache_bounded(
    cache: &mut HashMap<String, (String, i64)>,
    place_id: String,
    value: String,
    ts_ms: i64,
) {
    if cache.len() >= MAX_PLACE_META_RAM_ENTRIES && !cache.contains_key(&place_id) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        cache.retain(|_, (_, t)| now_ms.saturating_sub(*t) < PLACE_META_CACHE_TTL_MS);
        if cache.len() >= MAX_PLACE_META_RAM_ENTRIES {
            let remove_count = (cache.len() / 4).max(1);
            let mut keys: Vec<(String, i64)> =
                cache.iter().map(|(k, (_, t))| (k.clone(), *t)).collect();
            keys.sort_by_key(|(_, t)| *t);
            for (k, _) in keys.into_iter().take(remove_count) {
                cache.remove(&k);
            }
        }
    }
    cache.insert(place_id, (value, ts_ms));
}

#[derive(Debug, Clone)]
pub struct KickSignal {
    pub user_id: Option<String>,
    pub external_user_id: Option<String>,
    pub ip_hash: Option<String>,
    pub hwid_hash: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AdminLiveEvent {
    PresenceChanged { user_id: String, is_online: bool },
    UserChanged { user_id: Option<String> },
    ReportsChanged,
    AlertsChanged,
    BansChanged,
    RoomsChanged,
    AnnouncementsChanged,
    ManualLinksChanged,
    WebAccountsChanged { account_id: Option<String> },
    RoomMessage {
        scoped_key: String,
        message: ChatMessage,
    },
    RoomAnnouncement {
        scoped_key: Option<String>,
        announcement: ChatAnnouncement,
    },
    AnnouncementRemoved {
        announcement_id: String,
    },
    RoomTyping {
        scoped_key: String,
        user_id: String,
        username: String,
        display_name: String,
        custom_nick: Option<String>,
        external_username: Option<String>,
        from_web: bool,
        is_typing: bool,
    },
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LiveRoomSnapshot {
    pub scoped_key: String,
    pub version_tag: String,
    pub room_id: String,
    pub online_count: u32,
    pub member_ids: Vec<String>,
    pub in_game_member_ids: HashSet<String>,
    pub web_only_member_ids: HashSet<String>,
    pub last_message_at: Option<i64>,
    pub last_preview: Option<String>,
    pub recent_count: usize,
    pub hidden_on_site: bool,
}

#[derive(Debug, Clone)]
pub struct WebRoomDelta {
    pub scoped_key: String,
    pub room_id: String,
    pub online_count: u32,
    pub joined_user_ids: Vec<String>,
    pub left_user_ids: Vec<String>,
}

pub enum LogCmd {
    Message(String, ChatMessage),
    Flush(oneshot::Sender<()>),
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RpcPlaceInfo {
    pub game_name: Option<String>,
    pub icon_url: Option<String>,
}

async fn fetch_place_universe_id(client: &reqwest::Client, pid: &str) -> Option<(String, u64)> {
    let url = format!("https://apis.roblox.com/universes/v1/places/{pid}/universe");
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: serde_json::Value = resp.json().await.ok()?;
    let uid = val["universeId"].as_u64()?;
    Some((pid.to_string(), uid))
}

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub config: Arc<AppConfig>,
    pub hub: Arc<RoomHub>,
    pub msg_limiter: Arc<SlidingRateLimiter>,
    pub auth_limiter: Arc<SlidingRateLimiter>,
    pub ws_limiter: Arc<SlidingRateLimiter>,
    pub admin_lockout: Arc<IpLockout>,
    pub report_limiter: Arc<SlidingRateLimiter>,
    pub typing_limiter: Arc<SlidingRateLimiter>,
    pub latest_manifest: Arc<RwLock<Option<UpdateManifest>>>,
    pub kick_tx: broadcast::Sender<KickSignal>,
    pub admin_tx: broadcast::Sender<AdminLiveEvent>,
    pub log_tx: mpsc::UnboundedSender<LogCmd>,
    pub announcements_cache: Arc<RwLock<Vec<AdminAnnouncementView>>>,
    pub recent_room_announcements: Arc<RwLock<HashMap<String, VecDeque<ChatAnnouncement>>>>,
    pub recent_global_announcements: Arc<RwLock<VecDeque<ChatAnnouncement>>>,
    pub place_names_cache: Arc<RwLock<HashMap<String, (String, i64)>>>,
    pub place_icons_cache: Arc<RwLock<HashMap<String, (String, i64)>>>,
    pub analytics: Arc<YearlyCollector>,
}

async fn run_message_log_writer(
    pool: SqlitePool,
    mut rx: mpsc::UnboundedReceiver<LogCmd>,
) {
    let mut batch: Vec<(String, ChatMessage)> = Vec::with_capacity(64);
    while let Some(first) = rx.recv().await {
        let mut flush_ack: Option<oneshot::Sender<()>> = None;
        match first {
            LogCmd::Message(ver, msg) => batch.push((ver, msg)),
            LogCmd::Flush(ack) => flush_ack = Some(ack),
        }
        while batch.len() < 64 {
            match rx.try_recv() {
                Ok(LogCmd::Message(ver, msg)) => batch.push((ver, msg)),
                Ok(LogCmd::Flush(ack)) => {
                    if let Some(prev) = flush_ack.replace(ack) {
                        let _ = prev.send(());
                    }
                    break;
                }
                Err(_) => break,
            }
        }
        if !batch.is_empty() {
            if let Err(err) = crate::db::insert_chat_messages_batch(&pool, &batch).await {
                tracing::warn!(error = %err, count = batch.len(), "Failed to persist chat message batch");
            }
            batch.clear();
        }
        if let Some(ack) = flush_ack {
            let _ = ack.send(());
        }
    }
}

impl AppState {
    pub fn new(pool: SqlitePool, config: AppConfig) -> Self {
        let (kick_tx, _) = broadcast::channel(64);
        let (admin_tx, _) = broadcast::channel(256);
        let (log_tx, log_rx) = mpsc::unbounded_channel();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let log_pool = pool.clone();
            handle.spawn(async move {
                run_message_log_writer(log_pool, log_rx).await;
            });
        }
        Self {
            pool,
            config: Arc::new(config),
            hub: Arc::new(RoomHub::new()),
            msg_limiter: Arc::new(SlidingRateLimiter::new(Duration::from_secs(5), 5)),
            auth_limiter: Arc::new(SlidingRateLimiter::new(Duration::from_secs(60), 15)),
            ws_limiter: Arc::new(SlidingRateLimiter::new(Duration::from_secs(30), 20)),
            // 1 wrong admin key attempt -> 1 hour lockout for that IP
            admin_lockout: Arc::new(IpLockout::new(Duration::from_secs(3600))),
            report_limiter: Arc::new(SlidingRateLimiter::new(Duration::from_secs(60), 5)),
            typing_limiter: Arc::new(SlidingRateLimiter::new(Duration::from_secs(2), 4)),
            latest_manifest: Arc::new(RwLock::new(None)),
            kick_tx,
            admin_tx,
            log_tx,
            announcements_cache: Arc::new(RwLock::new(Vec::new())),
            recent_room_announcements: Arc::new(RwLock::new(HashMap::new())),
            recent_global_announcements: Arc::new(RwLock::new(VecDeque::new())),
            place_names_cache: Arc::new(RwLock::new(HashMap::new())),
            place_icons_cache: Arc::new(RwLock::new(HashMap::new())),
            analytics: Arc::new(YearlyCollector::new()),
        }
    }

    pub async fn resolve_place_names(&self, place_ids: &[String]) -> HashMap<String, String> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut out = HashMap::new();
        let mut stale_names: HashMap<String, String> = HashMap::new();
        let mut missing = Vec::new();
        {
            let cache = self.place_names_cache.read().await;
            for pid in place_ids {
                if pid.is_empty() || !pid.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if let Some((name, ts)) = cache.get(pid) {
                    if now_ms.saturating_sub(*ts) < PLACE_META_CACHE_TTL_MS {
                        out.insert(pid.clone(), name.clone());
                        continue;
                    }
                    stale_names.insert(pid.clone(), name.clone());
                }
                if !missing.contains(pid) {
                    missing.push(pid.clone());
                }
            }
        }
        if missing.is_empty() {
            return out;
        }

        // Check persistent SQLite cache before calling Roblox API.
        let mut still_missing = Vec::new();
        for pid in &missing {
            if let Ok(Some(row)) = sqlx::query(
                "SELECT game_name, icon_url, name_updated_at, icon_updated_at, updated_at FROM place_meta_cache WHERE place_id = ?1 LIMIT 1",
            )
            .bind(pid)
            .fetch_optional(&self.pool)
            .await
            {
                let gname: Option<String> = row.try_get("game_name").ok().flatten();
                let icon: Option<String> = row.try_get("icon_url").ok().flatten();
                let fallback_ts: i64 = row.try_get::<i64, _>("updated_at").unwrap_or(0);
                let name_ts: i64 = row
                    .try_get::<i64, _>("name_updated_at")
                    .ok()
                    .filter(|&v| v > 0)
                    .unwrap_or(fallback_ts);
                let icon_ts: i64 = row
                    .try_get::<i64, _>("icon_updated_at")
                    .ok()
                    .filter(|&v| v > 0)
                    .unwrap_or(fallback_ts);
                let name_fresh =
                    name_ts > 0 && now_ms.saturating_sub(name_ts) < PLACE_META_CACHE_TTL_MS;
                let icon_fresh =
                    icon_ts > 0 && now_ms.saturating_sub(icon_ts) < PLACE_META_CACHE_TTL_MS;

                if icon_fresh {
                    if let Some(ref ic) = icon {
                        let ic_trim = ic.trim();
                        if ic_trim.starts_with("https://") && ic_trim.len() <= 512 {
                            let mut icons_guard = self.place_icons_cache.write().await;
                            insert_place_cache_bounded(
                                &mut icons_guard,
                                pid.clone(),
                                ic_trim.to_string(),
                                icon_ts,
                            );
                        }
                    }
                }
                if let Some(name) = gname.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                    if name_fresh {
                        let mut names_guard = self.place_names_cache.write().await;
                        insert_place_cache_bounded(
                            &mut names_guard,
                            pid.clone(),
                            name.clone(),
                            name_ts,
                        );
                        out.insert(pid.clone(), name);
                        continue;
                    }
                    stale_names.entry(pid.clone()).or_insert(name);
                }
            }
            still_missing.push(pid.clone());
        }
        if still_missing.is_empty() {
            return out;
        }
        still_missing.truncate(8);

        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .user_agent("ChatOverlay/0.1 (+https://chatoverlay.online)")
            .build()
        else {
            for pid in &missing {
                if !out.contains_key(pid) {
                    if let Some(stale) = stale_names.remove(pid) {
                        out.insert(pid.clone(), stale);
                    }
                }
            }
            return out;
        };

        let futs = still_missing
            .iter()
            .map(|pid| fetch_place_universe_id(&client, pid));
        let pairs: Vec<(String, u64)> = futures_util::future::join_all(futs)
            .await
            .into_iter()
            .flatten()
            .collect();

        let mut uid_to_places: HashMap<u64, Vec<String>> = HashMap::new();
        for (pid, uid) in pairs {
            uid_to_places.entry(uid).or_default().push(pid);
        }
        let mut resolved_pairs: Vec<(String, String)> = Vec::new();
        if !uid_to_places.is_empty() {
            let uids_csv = uid_to_places
                .keys()
                .map(|u| u.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let games_url = format!("https://games.roblox.com/v1/games?universeIds={uids_csv}");
            if let Ok(resp) = client.get(games_url).send().await {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<serde_json::Value>().await {
                        if let Some(arr) = val["data"].as_array() {
                            let refreshed_at = chrono::Utc::now().timestamp_millis();
                            let mut cache = self.place_names_cache.write().await;
                            for g in arr {
                                let Some(uid) = g["id"].as_u64() else {
                                    continue;
                                };
                                let Some(name) = g["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                                    continue;
                                };
                                if let Some(pids) = uid_to_places.get(&uid) {
                                    for pid in pids {
                                        insert_place_cache_bounded(
                                            &mut cache,
                                            pid.clone(),
                                            name.to_string(),
                                            refreshed_at,
                                        );
                                        out.insert(pid.clone(), name.to_string());
                                        resolved_pairs.push((pid.clone(), name.to_string()));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !resolved_pairs.is_empty() {
            let refreshed_at = chrono::Utc::now().timestamp_millis();
            for (pid, name) in resolved_pairs {
                let _ = sqlx::query(
                    r#"
                    INSERT INTO place_meta_cache (place_id, game_name, icon_url, updated_at, name_updated_at, icon_updated_at)
                    VALUES (?1, ?2, NULL, ?3, ?3, 0)
                    ON CONFLICT(place_id) DO UPDATE SET
                        game_name = COALESCE(excluded.game_name, place_meta_cache.game_name),
                        updated_at = excluded.updated_at,
                        name_updated_at = excluded.name_updated_at
                    "#,
                )
                .bind(pid)
                .bind(name)
                .bind(refreshed_at)
                .execute(&self.pool)
                .await;
            }
        }
        for pid in &missing {
            if !out.contains_key(pid) {
                if let Some(stale) = stale_names.remove(pid) {
                    out.insert(pid.clone(), stale);
                }
            }
        }
        out
    }

    /// Resolves and caches both Roblox game title and 512x512 PNG icon URL for Discord RPC.
    pub async fn resolve_place_rpc_info(&self, place_id: &str) -> RpcPlaceInfo {
        let pid = place_id.trim();
        if pid.is_empty() || pid.len() > 24 || !pid.chars().all(|c| c.is_ascii_digit()) {
            return RpcPlaceInfo::default();
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut cached_name: Option<String> = None;
        let mut stale_name: Option<String> = None;
        if let Some((name, ts)) = self.place_names_cache.read().await.get(pid).cloned() {
            if now_ms.saturating_sub(ts) < PLACE_META_CACHE_TTL_MS {
                cached_name = Some(name);
            } else {
                stale_name = Some(name);
            }
        }
        let mut cached_icon: Option<String> = None;
        let mut stale_icon: Option<String> = None;
        if let Some((icon, ts)) = self.place_icons_cache.read().await.get(pid).cloned() {
            if now_ms.saturating_sub(ts) < PLACE_META_CACHE_TTL_MS {
                cached_icon = Some(icon);
            } else {
                stale_icon = Some(icon);
            }
        }

        if cached_name.is_none() || cached_icon.is_none() {
            if let Ok(Some(row)) = sqlx::query(
                "SELECT game_name, icon_url, name_updated_at, icon_updated_at, updated_at FROM place_meta_cache WHERE place_id = ?1 LIMIT 1",
            )
            .bind(pid)
            .fetch_optional(&self.pool)
            .await
            {
                let fallback_ts: i64 = row.try_get::<i64, _>("updated_at").unwrap_or(0);
                let name_ts: i64 = row
                    .try_get::<i64, _>("name_updated_at")
                    .ok()
                    .filter(|&v| v > 0)
                    .unwrap_or(fallback_ts);
                let icon_ts: i64 = row
                    .try_get::<i64, _>("icon_updated_at")
                    .ok()
                    .filter(|&v| v > 0)
                    .unwrap_or(fallback_ts);
                let name_fresh =
                    name_ts > 0 && now_ms.saturating_sub(name_ts) < PLACE_META_CACHE_TTL_MS;
                let icon_fresh =
                    icon_ts > 0 && now_ms.saturating_sub(icon_ts) < PLACE_META_CACHE_TTL_MS;

                if cached_name.is_none() {
                    if let Some(name) = row
                        .try_get::<Option<String>, _>("game_name")
                        .ok()
                        .flatten()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                    {
                        if name_fresh {
                            let mut names_guard = self.place_names_cache.write().await;
                            insert_place_cache_bounded(
                                &mut names_guard,
                                pid.to_string(),
                                name.clone(),
                                name_ts,
                            );
                            cached_name = Some(name);
                        } else if stale_name.is_none() {
                            stale_name = Some(name);
                        }
                    }
                }
                if cached_icon.is_none() {
                    if let Some(icon) = row
                        .try_get::<Option<String>, _>("icon_url")
                        .ok()
                        .flatten()
                        .map(|s| s.trim().to_string())
                        .filter(|s| s.starts_with("https://") && s.len() <= 512)
                    {
                        if icon_fresh {
                            let mut icons_guard = self.place_icons_cache.write().await;
                            insert_place_cache_bounded(
                                &mut icons_guard,
                                pid.to_string(),
                                icon.clone(),
                                icon_ts,
                            );
                            cached_icon = Some(icon);
                        } else if stale_icon.is_none() {
                            stale_icon = Some(icon);
                        }
                    }
                }
            }
        }
        if cached_name.is_some() && cached_icon.is_some() {
            return RpcPlaceInfo {
                game_name: cached_name,
                icon_url: cached_icon,
            };
        }

        let mut info = RpcPlaceInfo {
            game_name: cached_name,
            icon_url: cached_icon,
        };
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .user_agent("ChatOverlay/0.1 (+https://chatoverlay.online)")
            .build()
        else {
            return RpcPlaceInfo {
                game_name: info.game_name.or(stale_name),
                icon_url: info.icon_url.or(stale_icon),
            };
        };

        let Some((_, uid)) = fetch_place_universe_id(&client, pid).await else {
            return RpcPlaceInfo {
                game_name: info.game_name.or(stale_name),
                icon_url: info.icon_url.or(stale_icon),
            };
        };

        let mut fetched_name: Option<String> = None;
        let mut fetched_icon: Option<String> = None;
        let refreshed_at = chrono::Utc::now().timestamp_millis();
        if info.game_name.is_none() {
            let games_url = format!("https://games.roblox.com/v1/games?universeIds={uid}");
            if let Ok(resp) = client.get(games_url).send().await {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<serde_json::Value>().await {
                        if let Some(name) = val["data"][0]["name"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let mut names_guard = self.place_names_cache.write().await;
                            insert_place_cache_bounded(
                                &mut names_guard,
                                pid.to_string(),
                                name.to_string(),
                                refreshed_at,
                            );
                            info.game_name = Some(name.to_string());
                            fetched_name = Some(name.to_string());
                        }
                    }
                }
            }
        }

        if info.icon_url.is_none() {
            let thumb_url = format!(
                "https://thumbnails.roblox.com/v1/games/icons?universeIds={uid}&returnPolicy=PlaceHolder&size=512x512&format=Png&isCircular=false"
            );
            if let Ok(resp) = client.get(thumb_url).send().await {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<serde_json::Value>().await {
                        if let Some(img) = val["data"][0]["imageUrl"]
                            .as_str()
                            .map(str::trim)
                            .filter(|u| u.starts_with("https://") && u.len() <= 512)
                        {
                            let mut icons_guard = self.place_icons_cache.write().await;
                            insert_place_cache_bounded(
                                &mut icons_guard,
                                pid.to_string(),
                                img.to_string(),
                                refreshed_at,
                            );
                            info.icon_url = Some(img.to_string());
                            fetched_icon = Some(img.to_string());
                        }
                    }
                }
            }
        }

        if fetched_name.is_some() || fetched_icon.is_some() {
            let new_name_ts = if fetched_name.is_some() {
                refreshed_at
            } else {
                0
            };
            let new_icon_ts = if fetched_icon.is_some() {
                refreshed_at
            } else {
                0
            };
            let _ = sqlx::query(
                r#"
                INSERT INTO place_meta_cache (place_id, game_name, icon_url, updated_at, name_updated_at, icon_updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                ON CONFLICT(place_id) DO UPDATE SET
                    game_name = COALESCE(excluded.game_name, place_meta_cache.game_name),
                    icon_url = COALESCE(excluded.icon_url, place_meta_cache.icon_url),
                    updated_at = excluded.updated_at,
                    name_updated_at = CASE WHEN excluded.name_updated_at > 0 THEN excluded.name_updated_at ELSE place_meta_cache.name_updated_at END,
                    icon_updated_at = CASE WHEN excluded.icon_updated_at > 0 THEN excluded.icon_updated_at ELSE place_meta_cache.icon_updated_at END
                "#,
            )
            .bind(pid)
            .bind(fetched_name.as_deref())
            .bind(fetched_icon.as_deref())
            .bind(refreshed_at)
            .bind(new_name_ts)
            .bind(new_icon_ts)
            .execute(&self.pool)
            .await;
        }

        RpcPlaceInfo {
            game_name: info.game_name.or(stale_name),
            icon_url: info.icon_url.or(stale_icon),
        }
    }

    /// Queries Roblox public Users API (`users.roblox.com/v1/users/{id}`) to verify the
    /// account exists, is not banned on Roblox, and retrieve its authoritative username/displayName.
    /// Returns `Ok(None)` on transient network/rate-limit errors so real users are not blocked.
    pub async fn resolve_roblox_user_identity(
        &self,
        roblox_user_id: &str,
    ) -> Result<Option<(String, String)>, crate::error::AppError> {
        let rbx_id = roblox_user_id.trim();
        if rbx_id.is_empty() || rbx_id.len() > 24 || !rbx_id.chars().all(|c| c.is_ascii_digit()) {
            return Err(crate::error::AppError::BadRequest(
                "Некорректный Roblox ID".to_string(),
            ));
        }
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .user_agent("ChatOverlay/0.1 (+https://chatoverlay.online)")
            .build()
        else {
            return Ok(None);
        };
        let url = format!("https://users.roblox.com/v1/users/{rbx_id}");
        let Ok(resp) = client.get(url).send().await else {
            return Ok(None);
        };
        if resp.status() == reqwest::StatusCode::NOT_FOUND
            || resp.status() == reqwest::StatusCode::BAD_REQUEST
        {
            return Err(crate::error::AppError::BadRequest(
                "Профиль Roblox с таким ID не найден".to_string(),
            ));
        }
        if !resp.status().is_success() {
            return Ok(None);
        }
        let Ok(val) = resp.json::<serde_json::Value>().await else {
            return Ok(None);
        };
        if val["isBanned"].as_bool().unwrap_or(false) {
            return Err(crate::error::AppError::Forbidden(
                "Этот профиль заблокирован в Roblox".to_string(),
            ));
        }
        let name = val["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let display = val["displayName"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| name.clone());
        match (name, display) {
            (Some(n), Some(d)) => Ok(Some((n, d))),
            _ => Ok(None),
        }
    }

    pub async fn refresh_announcements_cache(&self) {
        if let Ok(list) = crate::db::list_chat_announcements(&self.pool).await {
            let enabled: Vec<_> = list.into_iter().filter(|a| a.enabled && a.every_n_messages > 0).collect();
            let mut guard = self.announcements_cache.write().await;
            *guard = enabled;
        }
    }

    pub async fn record_room_announcement(
        &self,
        scoped_key: Option<&str>,
        ann: ChatAnnouncement,
    ) {
        if let Some(key) = scoped_key {
            let mut guard = self.recent_room_announcements.write().await;
            let queue = guard.entry(key.to_string()).or_insert_with(VecDeque::new);
            queue.push_back(ann);
            while queue.len() > 15 {
                queue.pop_front();
            }
        } else {
            let mut guard = self.recent_global_announcements.write().await;
            guard.push_back(ann);
            while guard.len() > 15 {
                guard.pop_front();
            }
        }
    }

    pub async fn get_room_announcements(&self, scoped_key: &str) -> Vec<ChatAnnouncement> {
        let mut combined = Vec::new();
        let mut seen = HashSet::new();
        {
            let global = self.recent_global_announcements.read().await;
            for a in global.iter() {
                if seen.insert(a.id.clone()) {
                    combined.push(a.clone());
                }
            }
        }
        {
            let rooms = self.recent_room_announcements.read().await;
            if let Some(queue) = rooms.get(scoped_key) {
                for a in queue.iter() {
                    if seen.insert(a.id.clone()) {
                        combined.push(a.clone());
                    }
                }
            }
        }
        combined.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        combined
    }

    pub async fn remove_announcement_by_id(&self, ann_id: &str) {
        let prefix = format!("{ann_id}:");
        let matches = |id: &str| id == ann_id || id.starts_with(&prefix);
        {
            let mut global = self.recent_global_announcements.write().await;
            global.retain(|a| !matches(&a.id));
        }
        {
            let mut rooms = self.recent_room_announcements.write().await;
            for queue in rooms.values_mut() {
                queue.retain(|a| !matches(&a.id));
            }
        }
    }

    pub async fn clear_room_announcements(&self, scoped_key: &str) {
        let mut rooms = self.recent_room_announcements.write().await;
        rooms.remove(scoped_key);
    }

    /// Checks whether periodic ads or admin notices should be injected after a message
    /// in `scoped_key` (`raw_room` must not be a private DM or group room).
    pub async fn maybe_inject_room_announcement(&self, scoped_key: &str, raw_room: &str) {
        if raw_room.starts_with("dm:") || raw_room.starts_with("group:") {
            return;
        }
        let count = self.hub.increment_room_msg_counter(scoped_key).await;
        if count == 0 {
            return;
        }
        let matched: Vec<_> = {
            let guard = self.announcements_cache.read().await;
            guard
                .iter()
                .filter(|a| a.every_n_messages > 0 && count % (a.every_n_messages as u64) == 0)
                .cloned()
                .collect()
        };
        let now = chrono::Utc::now().timestamp_millis();
        for (idx, a) in matched.into_iter().enumerate() {
            let ann = ChatAnnouncement {
                id: format!("{}:{}", a.id, count),
                kind: a.kind,
                title: a.title,
                subtitle: a.subtitle,
                url: a.url,
                created_at: now + idx as i64,
            };
            if let Ok(encoded) = encode_server_packet(&ServerPacket::ChatAnnouncement {
                room_id: Some(raw_room.to_string()),
                announcement: ann.clone(),
            }) {
                self.hub.broadcast_bytes(scoped_key, Arc::new(encoded)).await;
            }
            self.record_room_announcement(Some(scoped_key), ann.clone()).await;
            self.emit_admin_event(AdminLiveEvent::RoomAnnouncement {
                scoped_key: Some(scoped_key.to_string()),
                announcement: ann,
            });
        }
    }

    pub fn emit_admin_event(&self, event: AdminLiveEvent) {
        let _ = self.admin_tx.send(event);
    }

    pub fn enqueue_message_log(&self, version_tag: String, msg: ChatMessage) {
        self.analytics.record_message(&msg);
        if let Err(mpsc::error::SendError(cmd)) = self.log_tx.send(LogCmd::Message(version_tag, msg)) {
            if let LogCmd::Message(ver, m) = cmd {
                let pool = self.pool.clone();
                tokio::spawn(async move {
                    if let Err(err) = crate::db::insert_chat_message(&pool, &ver, &m).await {
                        tracing::warn!(error = %err, "Fallback message persistence failed");
                    }
                });
            }
        }
    }

    pub async fn flush_message_logs(&self) {
        let (tx, rx) = oneshot::channel();
        if self.log_tx.send(LogCmd::Flush(tx)).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(3), rx).await;
        }
    }

    pub async fn flush_yearly_analytics(&self) {
        if let Err(err) = self.analytics.flush_to_db(&self.pool).await {
            tracing::warn!(error = %err, "Failed to flush yearly analytics buffer");
        }
    }
}

struct RoomChannel {
    tx: broadcast::Sender<Arc<Vec<u8>>>,
    /// Warm ring buffer of the latest 40 messages for the current live session.
    recent: VecDeque<ChatMessage>,
    /// Active WS connections in this room (`conn_id -> user_id`) for live online count.
    members: HashMap<u64, String>,
    /// Active authenticated website viewers/participants (`web_account_id -> (user_id, expires_at_ms)`).
    web_members: HashMap<String, (String, i64)>,
    /// Whether an authorized user explicitly hid this live room from the public website.
    /// Remains true until toggled back off or until every client leaves the room.
    hidden_on_site: bool,
    msg_counter: u64,
}

impl RoomChannel {
    fn unique_user_count(&self, now_ms: i64) -> u32 {
        let mut unique: HashSet<&str> = self.members.values().map(String::as_str).collect();
        for (uid, exp) in self.web_members.values() {
            if *exp > now_ms {
                unique.insert(uid.as_str());
            }
        }
        unique.len() as u32
    }

    fn unique_user_ids(&self, now_ms: i64) -> Vec<String> {
        let mut unique: HashSet<&str> = self.members.values().map(String::as_str).collect();
        for (uid, exp) in self.web_members.values() {
            if *exp > now_ms {
                unique.insert(uid.as_str());
            }
        }
        unique.into_iter().map(str::to_string).collect()
    }

    fn web_only_user_ids(&self, now_ms: i64) -> HashSet<String> {
        let in_game: HashSet<&str> = self.members.values().map(String::as_str).collect();
        self.web_members
            .values()
            .filter(|(uid, exp)| *exp > now_ms && !in_game.contains(uid.as_str()))
            .map(|(uid, _)| uid.clone())
            .collect()
    }

    fn has_in_game_user(&self, user_id: &str) -> bool {
        self.members.values().any(|uid| uid == user_id)
    }

    fn has_active_web_user(&self, user_id: &str, now_ms: i64) -> bool {
        self.web_members
            .values()
            .any(|(uid, exp)| *exp > now_ms && uid == user_id)
    }

    fn has_user(&self, user_id: &str, now_ms: i64) -> bool {
        self.has_in_game_user(user_id) || self.has_active_web_user(user_id, now_ms)
    }

    fn is_hidden_on_site(&self) -> bool {
        self.hidden_on_site
    }
}

pub fn scoped_room_key(version_tag: &str, room_id: &str) -> String {
    format!("ver:{version_tag}|{room_id}")
}

#[derive(Debug, Clone, Default)]
pub struct OnlinePresenceSets {
    pub online_ids: HashSet<String>,
    pub in_game_ids: HashSet<String>,
    pub web_online_user_ids: HashSet<String>,
    pub web_online_account_ids: HashSet<String>,
}

pub struct RoomHub {
    rooms: RwLock<HashMap<String, RoomChannel>>,
    online_users: RwLock<HashMap<String, Vec<(u64, String, mpsc::Sender<Arc<Vec<u8>>>)>>>,
    conn_protocols: RwLock<HashMap<u64, u16>>,
    user_cache: RwLock<HashMap<String, UserSummary>>,
    /// Active authenticated website SSE connections: `web_account_id -> Vec<(sse_conn_id, linked_user_ids)>`.
    web_sse_accounts: RwLock<HashMap<String, Vec<(u64, Vec<String>)>>>,
    /// Website chat activity TTL: `user_id -> (expires_at_ms, Option<web_account_id>)`.
    web_chat_recent: RwLock<HashMap<String, (i64, Option<String>)>>,
    next_web_sse_id: AtomicU64,
}

impl RoomHub {
    pub fn new() -> Self {
        Self {
            rooms: RwLock::new(HashMap::new()),
            online_users: RwLock::new(HashMap::new()),
            conn_protocols: RwLock::new(HashMap::new()),
            user_cache: RwLock::new(HashMap::new()),
            web_sse_accounts: RwLock::new(HashMap::new()),
            web_chat_recent: RwLock::new(HashMap::new()),
            next_web_sse_id: AtomicU64::new(1),
        }
    }

    pub fn alloc_web_sse_id(&self) -> u64 {
        self.next_web_sse_id.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn register_web_sse(
        &self,
        account_id: &str,
        conn_id: u64,
        linked_user_ids: Vec<String>,
    ) -> bool {
        let mut guard = self.web_sse_accounts.write().await;
        let list = guard.entry(account_id.to_string()).or_default();
        let became_online = list.is_empty();
        list.push((conn_id, linked_user_ids));
        became_online
    }

    pub async fn unregister_web_sse(&self, account_id: &str, conn_id: u64) -> bool {
        let mut guard = self.web_sse_accounts.write().await;
        let mut became_offline = false;
        if let Some(list) = guard.get_mut(account_id) {
            list.retain(|(id, _)| *id != conn_id);
            if list.is_empty() {
                guard.remove(account_id);
                became_offline = true;
            }
        }
        became_offline
    }

    pub async fn mark_web_chat_active(
        &self,
        user_id: &str,
        web_account_id: Option<&str>,
        ttl_ms: i64,
    ) {
        let expires_at = chrono::Utc::now().timestamp_millis() + ttl_ms;
        let mut guard = self.web_chat_recent.write().await;
        guard.insert(
            user_id.to_string(),
            (expires_at, web_account_id.map(str::to_string)),
        );
    }

    pub async fn prune_expired_web_chat(&self) -> bool {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.web_chat_recent.write().await;
        let before = guard.len();
        guard.retain(|_, (exp, _)| *exp > now_ms);
        guard.len() != before
    }

    pub async fn get_cached_user_summary(&self, user_id: &str) -> Option<UserSummary> {
        let guard = self.user_cache.read().await;
        guard.get(user_id).cloned()
    }

    pub async fn set_cached_user_summary(&self, user: &UserSummary) {
        let mut guard = self.user_cache.write().await;
        let mut stripped = user.clone();
        stripped.badges.clear();
        stripped.can_hide_server = false;
        guard.insert(stripped.id.clone(), stripped);
    }

    pub async fn invalidate_cached_user(&self, user_id: &str) {
        let mut guard = self.user_cache.write().await;
        guard.remove(user_id);
    }

    pub async fn register_online_user(
        &self,
        user_id: &str,
        conn_id: u64,
        version_tag: String,
        tx: mpsc::Sender<Arc<Vec<u8>>>,
    ) -> bool {
        let mut guard = self.online_users.write().await;
        let list = guard.entry(user_id.to_string()).or_default();
        let became_online = list.is_empty();
        list.push((conn_id, version_tag, tx));
        became_online
    }

    pub async fn set_conn_protocol(&self, conn_id: u64, proto: u16) {
        self.conn_protocols.write().await.insert(conn_id, proto);
    }

    pub async fn unregister_online_user(&self, user_id: &str, conn_id: u64) -> bool {
        self.conn_protocols.write().await.remove(&conn_id);
        let became_offline = {
            let mut guard = self.online_users.write().await;
            let mut offline = false;
            if let Some(list) = guard.get_mut(user_id) {
                list.retain(|(id, _, _)| *id != conn_id);
                if list.is_empty() {
                    guard.remove(user_id);
                    offline = true;
                }
            }
            offline
        };
        if became_offline {
            let mut cache = self.user_cache.write().await;
            cache.remove(user_id);
        }
        became_offline
    }

    pub async fn online_user_ids(&self) -> HashSet<String> {
        let guard = self.online_users.read().await;
        guard.keys().cloned().collect()
    }

    /// Returns the raw game room ID (`inst:{place_id}:{job_id}`) if `user_id` has an active
    /// WebSocket session inside a real Roblox game server right now.
    pub async fn active_game_room_for_user(&self, user_id: &str) -> Option<String> {
        {
            let online = self.online_users.read().await;
            if !online.contains_key(user_id) {
                return None;
            }
        }
        let rooms = self.rooms.read().await;
        for (scoped_key, ch) in rooms.iter() {
            let raw_room = scoped_key.split_once('|').map(|(_, r)| r).unwrap_or(scoped_key);
            if raw_room.starts_with("inst:") && ch.members.values().any(|uid| uid == user_id) {
                return Some(raw_room.to_string());
            }
        }
        None
    }

    pub async fn online_in_game_user_ids(&self) -> HashSet<String> {
        let online_ids = self.online_user_ids().await;
        let mut in_game = HashSet::new();
        let rooms = self.rooms.read().await;
        for (scoped_key, ch) in rooms.iter() {
            let raw_room = scoped_key.split_once('|').map(|(_, r)| r).unwrap_or(scoped_key);
            if raw_room.starts_with("inst:") {
                for uid in ch.members.values() {
                    if online_ids.contains(uid) {
                        in_game.insert(uid.clone());
                    }
                }
            }
        }
        in_game
    }

    pub async fn online_presence_full(&self) -> OnlinePresenceSets {
        let online_ids = self.online_user_ids().await;
        let mut in_game_ids = HashSet::new();
        {
            let rooms = self.rooms.read().await;
            for (scoped_key, ch) in rooms.iter() {
                let raw_room = scoped_key.split_once('|').map(|(_, r)| r).unwrap_or(scoped_key);
                if raw_room.starts_with("inst:") {
                    for uid in ch.members.values() {
                        if online_ids.contains(uid) {
                            in_game_ids.insert(uid.clone());
                        }
                    }
                }
            }
        }
        let web_online_account_ids: HashSet<String> = {
            let guard = self.web_sse_accounts.read().await;
            guard.keys().cloned().collect()
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let web_online_user_ids: HashSet<String> = {
            let guard = self.web_chat_recent.read().await;
            guard
                .iter()
                .filter(|(_, (exp, _))| *exp > now_ms)
                .map(|(uid, _)| uid.clone())
                .collect()
        };
        OnlinePresenceSets {
            online_ids,
            in_game_ids,
            web_online_user_ids,
            web_online_account_ids,
        }
    }

    /// Returns `(total_online_users, in_game_users, active_inst_rooms)`.
    /// Deduplicates website-online users/cabinets against active WS overlay sessions.
    pub async fn presence_counts(&self) -> (usize, usize, usize) {
        let online_ids = self.online_user_ids().await;
        let mut in_game_ids = HashSet::new();
        let mut active_inst_rooms = 0usize;
        {
            let rooms = self.rooms.read().await;
            for (scoped_key, ch) in rooms.iter() {
                let raw_room = scoped_key.split_once('|').map(|(_, r)| r).unwrap_or(scoped_key);
                if raw_room.starts_with("inst:") && !ch.members.is_empty() {
                    active_inst_rooms += 1;
                    for uid in ch.members.values() {
                        if online_ids.contains(uid) {
                            in_game_ids.insert(uid.clone());
                        }
                    }
                }
            }
        }

        let mut extra_web_count = 0usize;
        let mut counted_web_accounts: HashSet<String> = HashSet::new();
        {
            let sse_guard = self.web_sse_accounts.read().await;
            for (acc_id, conns) in sse_guard.iter() {
                let any_ws_online = conns
                    .iter()
                    .flat_map(|(_, uids)| uids.iter())
                    .any(|uid| online_ids.contains(uid));
                counted_web_accounts.insert(acc_id.clone());
                if !any_ws_online {
                    extra_web_count += 1;
                }
            }
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        {
            let recent_guard = self.web_chat_recent.read().await;
            for (uid, (exp, acc_opt)) in recent_guard.iter() {
                if *exp <= now_ms {
                    continue;
                }
                if online_ids.contains(uid) {
                    continue;
                }
                if let Some(acc_id) = acc_opt {
                    if !counted_web_accounts.insert(acc_id.clone()) {
                        continue;
                    }
                }
                extra_web_count += 1;
            }
        }

        (
            online_ids.len() + extra_web_count,
            in_game_ids.len(),
            active_inst_rooms,
        )
    }

    pub async fn analytics_minute_snapshot(&self) -> AnalyticsMinuteSnapshot {
        let online_ids = self.online_user_ids().await;
        let total_online = online_ids.len();
        let user_cache = self.user_cache.read().await;
        let rooms = self.rooms.read().await;

        let mut active_rooms = Vec::new();
        for (scoped_key, ch) in rooms.iter() {
            let raw_room = scoped_key.split_once('|').map(|(_, r)| r).unwrap_or(scoped_key);
            let Some(place_id) = parse_place_id(raw_room) else {
                continue;
            };
            let mut ext_set: HashSet<String> = HashSet::new();
            for uid in ch.members.values() {
                if !online_ids.contains(uid) {
                    continue;
                }
                if let Some(ext_id) = user_cache
                    .get(uid)
                    .and_then(|u| u.external_user_id.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    ext_set.insert(ext_id.to_string());
                }
            }
            if ext_set.is_empty() {
                continue;
            }
            let mut sorted_ext_ids: Vec<String> = ext_set.into_iter().collect();
            sorted_ext_ids.sort();
            active_rooms.push(RoomPresenceSnapshot {
                scoped_key: scoped_key.clone(),
                place_id: place_id.to_string(),
                sorted_ext_ids,
            });
        }

        AnalyticsMinuteSnapshot {
            total_online,
            active_rooms,
        }
    }

    pub async fn list_active_rooms(&self) -> Vec<LiveRoomSnapshot> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let rooms = self.rooms.read().await;
        let mut out = Vec::with_capacity(rooms.len());
        for (scoped_key, ch) in rooms.iter() {
            if ch.members.is_empty() {
                continue;
            }
            let online_count = ch.unique_user_count(now_ms);
            if online_count == 0 {
                continue;
            }
            let (version_tag, room_id) = scoped_key
                .strip_prefix("ver:")
                .and_then(|rest| rest.split_once('|'))
                .map(|(v, r)| (v.to_string(), r.to_string()))
                .unwrap_or_else(|| (String::new(), scoped_key.clone()));
            let last_msg = ch.recent.back();
            out.push(LiveRoomSnapshot {
                scoped_key: scoped_key.clone(),
                version_tag,
                room_id,
                online_count,
                member_ids: ch.unique_user_ids(now_ms),
                in_game_member_ids: ch.members.values().cloned().collect(),
                web_only_member_ids: ch.web_only_user_ids(now_ms),
                last_message_at: last_msg.map(|m| m.created_at),
                last_preview: last_msg.map(|m| format!("{}: {}", m.author.display_name, m.text)),
                recent_count: ch.recent.len(),
                hidden_on_site: ch.is_hidden_on_site(),
            });
        }
        out.sort_by(|a, b| {
            b.online_count
                .cmp(&a.online_count)
                .then_with(|| b.last_message_at.cmp(&a.last_message_at))
                .then_with(|| a.room_id.cmp(&b.room_id))
        });
        out
    }

    pub async fn get_room_recent_messages(&self, scoped_key: &str) -> Option<Vec<ChatMessage>> {
        let rooms = self.rooms.read().await;
        rooms
            .get(scoped_key)
            .map(|ch| ch.recent.iter().cloned().collect())
    }

    pub async fn broadcast_to_all_online(&self, payload: Arc<Vec<u8>>) {
        let senders: Vec<mpsc::Sender<Arc<Vec<u8>>>> = {
            let guard = self.online_users.read().await;
            guard
                .values()
                .flat_map(|v| v.iter().map(|(_, _, tx)| tx.clone()))
                .collect()
        };
        for tx in senders {
            // Non-blocking fan-out: one stalled client socket must not hang admin HTTP requests.
            let _ = tx.try_send(Arc::clone(&payload));
        }
    }

    pub async fn notify_user(&self, user_id: &str, payload: Arc<Vec<u8>>) {
        let senders: Vec<mpsc::Sender<Arc<Vec<u8>>>> = {
            let guard = self.online_users.read().await;
            guard
                .get(user_id)
                .map(|v| v.iter().map(|(_, _, tx)| tx.clone()).collect())
                .unwrap_or_default()
        };
        for tx in senders {
            // Non-blocking fan-out: one stalled client socket must not hang admin HTTP requests.
            let _ = tx.try_send(Arc::clone(&payload));
        }
    }

    pub async fn notify_user_in_version(
        &self,
        user_id: &str,
        version_tag: &str,
        payload: Arc<Vec<u8>>,
    ) {
        let senders: Vec<mpsc::Sender<Arc<Vec<u8>>>> = {
            let guard = self.online_users.read().await;
            guard
                .get(user_id)
                .map(|v| {
                    v.iter()
                        .filter(|(_, ver, _)| ver == version_tag)
                        .map(|(_, _, tx)| tx.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        for tx in senders {
            // Non-blocking fan-out: one stalled client socket must not hang admin HTTP requests.
            let _ = tx.try_send(Arc::clone(&payload));
        }
    }

    pub async fn notify_user_min_proto(
        &self,
        user_id: &str,
        version_tag: &str,
        min_proto: u16,
        payload: Arc<Vec<u8>>,
    ) {
        let protos = self.conn_protocols.read().await;
        let senders: Vec<mpsc::Sender<Arc<Vec<u8>>>> = {
            let guard = self.online_users.read().await;
            guard
                .get(user_id)
                .map(|v| {
                    v.iter()
                        .filter(|(cid, ver, _)| {
                            ver == version_tag && protos.get(cid).copied().unwrap_or(0) >= min_proto
                        })
                        .map(|(_, _, tx)| tx.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        drop(protos);
        for tx in senders {
            let _ = tx.try_send(Arc::clone(&payload));
        }
    }

    pub async fn has_room(&self, room_id: &str) -> bool {
        let guard = self.rooms.read().await;
        guard.contains_key(room_id)
    }

    pub async fn subscribe(
        &self,
        room_id: &str,
        conn_id: u64,
        user_id: &str,
        initial_history: Vec<ChatMessage>,
    ) -> (
        broadcast::Receiver<Arc<Vec<u8>>>,
        Vec<ChatMessage>,
        u32,
        Vec<String>,
        HashSet<String>,
        bool,
        bool,
        bool,
    ) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.rooms.write().await;
        let ch = guard.entry(room_id.to_string()).or_insert_with(|| {
            let mut recent = VecDeque::with_capacity(ROOM_RING_BUFFER_CAPACITY);
            let skip = initial_history.len().saturating_sub(ROOM_RING_BUFFER_CAPACITY);
            for msg in initial_history.into_iter().skip(skip) {
                recent.push_back(msg);
            }
            RoomChannel {
                tx: broadcast::channel(256).0,
                recent,
                members: HashMap::new(),
                web_members: HashMap::new(),
                hidden_on_site: false,
                msg_counter: 0,
            }
        });
        let was_present_any = ch.has_user(user_id, now_ms);
        let was_in_game = ch.has_in_game_user(user_id);
        ch.members.insert(conn_id, user_id.to_string());
        let count = ch.unique_user_count(now_ms);
        let user_ids = ch.unique_user_ids(now_ms);
        let web_only_ids = ch.web_only_user_ids(now_ms);
        let visible_on_site = !ch.is_hidden_on_site();
        (
            ch.tx.subscribe(),
            ch.recent.iter().cloned().collect(),
            count,
            user_ids,
            web_only_ids,
            !was_present_any,
            was_present_any && !was_in_game,
            visible_on_site,
        )
    }

    pub async fn unsubscribe(
        &self,
        room_id: &str,
        conn_id: u64,
    ) -> Option<(u32, Option<String>, Option<String>)> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.rooms.write().await;
        if let Some(ch) = guard.get_mut(room_id) {
            let removed_uid = ch.members.remove(&conn_id);
            if ch.members.is_empty() {
                guard.remove(room_id);
                return None;
            }
            let still_in_game = removed_uid
                .as_deref()
                .map(|uid| ch.has_in_game_user(uid))
                .unwrap_or(false);
            let left_uid = removed_uid.as_ref().and_then(|uid| {
                if !still_in_game && !ch.has_active_web_user(uid, now_ms) {
                    Some(uid.clone())
                } else {
                    None
                }
            });
            let transitioned_to_web_uid = removed_uid.and_then(|uid| {
                if !still_in_game && ch.has_active_web_user(&uid, now_ms) {
                    Some(uid)
                } else {
                    None
                }
            });
            return Some((
                ch.unique_user_count(now_ms),
                left_uid,
                transitioned_to_web_uid,
            ));
        }
        None
    }

    pub async fn set_web_room_presence(
        &self,
        target_scoped_key: &str,
        account_id: &str,
        user_id: Option<&str>,
        active: bool,
        allow_hidden: bool,
        ttl_ms: i64,
    ) -> Vec<WebRoomDelta> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.rooms.write().await;
        let mut deltas = Vec::new();

        for (scoped_key, ch) in guard.iter_mut() {
            let raw_room = scoped_key
                .split_once('|')
                .map(|(_, r)| r)
                .unwrap_or(scoped_key.as_str())
                .to_string();

            if active && scoped_key == target_scoped_key {
                if ch.members.is_empty() || (ch.hidden_on_site && !allow_hidden) {
                    continue;
                }
                let Some(uid) = user_id else {
                    continue;
                };
                let mut joined_user_ids = Vec::new();
                let mut left_user_ids = Vec::new();

                let prev_entry = ch.web_members.get(account_id).cloned();
                let prev_valid_uid = prev_entry.and_then(|(old_uid, exp)| {
                    if exp > now_ms {
                        Some(old_uid)
                    } else {
                        None
                    }
                });

                let switched_profile = prev_valid_uid
                    .as_deref()
                    .map(|old| old != uid)
                    .unwrap_or(false);
                if switched_profile {
                    if let Some(old_uid) = prev_valid_uid.as_ref() {
                        ch.web_members.remove(account_id);
                        if !ch.has_user(old_uid, now_ms) {
                            left_user_ids.push(old_uid.clone());
                        }
                    }
                }

                let was_present_before = ch.has_user(uid, now_ms);
                ch.web_members
                    .insert(account_id.to_string(), (uid.to_string(), now_ms + ttl_ms));
                if !was_present_before {
                    joined_user_ids.push(uid.to_string());
                }

                if !joined_user_ids.is_empty() || !left_user_ids.is_empty() {
                    deltas.push(WebRoomDelta {
                        scoped_key: scoped_key.clone(),
                        room_id: raw_room,
                        online_count: ch.unique_user_count(now_ms),
                        joined_user_ids,
                        left_user_ids,
                    });
                }
            } else if (!active && scoped_key == target_scoped_key) || (active && scoped_key != target_scoped_key) {
                if let Some((old_uid, exp)) = ch.web_members.remove(account_id) {
                    if exp > now_ms && !ch.has_user(&old_uid, now_ms) {
                        deltas.push(WebRoomDelta {
                            scoped_key: scoped_key.clone(),
                            room_id: raw_room,
                            online_count: ch.unique_user_count(now_ms),
                            joined_user_ids: Vec::new(),
                            left_user_ids: vec![old_uid],
                        });
                    }
                }
            }
        }
        deltas
    }

    pub async fn clear_web_room_presence_for_account(&self, account_id: &str) -> Vec<WebRoomDelta> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.rooms.write().await;
        let mut deltas = Vec::new();
        for (scoped_key, ch) in guard.iter_mut() {
            if let Some((old_uid, exp)) = ch.web_members.remove(account_id) {
                if exp > now_ms && !ch.has_user(&old_uid, now_ms) {
                    let raw_room = scoped_key
                        .split_once('|')
                        .map(|(_, r)| r)
                        .unwrap_or(scoped_key.as_str())
                        .to_string();
                    deltas.push(WebRoomDelta {
                        scoped_key: scoped_key.clone(),
                        room_id: raw_room,
                        online_count: ch.unique_user_count(now_ms),
                        joined_user_ids: Vec::new(),
                        left_user_ids: vec![old_uid],
                    });
                }
            }
        }
        deltas
    }

    pub async fn prune_expired_web_rooms(&self) -> Vec<WebRoomDelta> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.rooms.write().await;
        let mut deltas = Vec::new();
        for (scoped_key, ch) in guard.iter_mut() {
            let mut expired_uids = Vec::new();
            ch.web_members.retain(|_, (uid, exp)| {
                if *exp > now_ms {
                    true
                } else {
                    expired_uids.push(uid.clone());
                    false
                }
            });
            if expired_uids.is_empty() {
                continue;
            }
            let mut left_user_ids = Vec::new();
            for uid in expired_uids {
                if !ch.has_user(&uid, now_ms) && !left_user_ids.contains(&uid) {
                    left_user_ids.push(uid);
                }
            }
            if !left_user_ids.is_empty() {
                let raw_room = scoped_key
                    .split_once('|')
                    .map(|(_, r)| r)
                    .unwrap_or(scoped_key.as_str())
                    .to_string();
                deltas.push(WebRoomDelta {
                    scoped_key: scoped_key.clone(),
                    room_id: raw_room,
                    online_count: ch.unique_user_count(now_ms),
                    joined_user_ids: Vec::new(),
                    left_user_ids,
                });
            }
        }
        deltas
    }

    pub async fn set_room_site_visibility(&self, room_id: &str, visible: bool) -> bool {
        let mut guard = self.rooms.write().await;
        if let Some(ch) = guard.get_mut(room_id) {
            ch.hidden_on_site = !visible;
            true
        } else {
            false
        }
    }

    pub async fn is_any_user_in_game_room(&self, scoped_key: &str, user_ids: &[String]) -> bool {
        if user_ids.is_empty() {
            return false;
        }
        let guard = self.rooms.read().await;
        let Some(ch) = guard.get(scoped_key) else {
            return false;
        };
        ch.members
            .values()
            .any(|m| user_ids.iter().any(|u| u == m))
    }

    pub async fn list_web_member_accounts_in_room(&self, scoped_key: &str) -> Vec<String> {
        let guard = self.rooms.read().await;
        guard
            .get(scoped_key)
            .map(|ch| ch.web_members.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub async fn evict_web_accounts_in_room(
        &self,
        scoped_key: &str,
        account_ids: &[String],
    ) -> Vec<WebRoomDelta> {
        if account_ids.is_empty() {
            return Vec::new();
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.rooms.write().await;
        let Some(ch) = guard.get_mut(scoped_key) else {
            return Vec::new();
        };
        let mut left_user_ids = Vec::new();
        for acc_id in account_ids {
            if let Some((uid, exp)) = ch.web_members.remove(acc_id) {
                if exp > now_ms && !ch.has_user(&uid, now_ms) && !left_user_ids.contains(&uid) {
                    left_user_ids.push(uid);
                }
            }
        }
        if left_user_ids.is_empty() {
            return Vec::new();
        }
        let raw_room = scoped_key
            .split_once('|')
            .map(|(_, r)| r)
            .unwrap_or(scoped_key)
            .to_string();
        vec![WebRoomDelta {
            scoped_key: scoped_key.to_string(),
            room_id: raw_room,
            online_count: ch.unique_user_count(now_ms),
            joined_user_ids: Vec::new(),
            left_user_ids,
        }]
    }

    pub async fn evict_web_members_in_room(&self, scoped_key: &str) -> Vec<WebRoomDelta> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut guard = self.rooms.write().await;
        let Some(ch) = guard.get_mut(scoped_key) else {
            return Vec::new();
        };
        if ch.web_members.is_empty() {
            return Vec::new();
        }
        let drained: Vec<_> = ch.web_members.drain().collect();
        let mut left_user_ids = Vec::new();
        for (_, (uid, exp)) in drained {
            if exp > now_ms && !ch.has_in_game_user(&uid) && !left_user_ids.contains(&uid) {
                left_user_ids.push(uid);
            }
        }
        if left_user_ids.is_empty() {
            return Vec::new();
        }
        let raw_room = scoped_key
            .split_once('|')
            .map(|(_, r)| r)
            .unwrap_or(scoped_key)
            .to_string();
        vec![WebRoomDelta {
            scoped_key: scoped_key.to_string(),
            room_id: raw_room,
            online_count: ch.unique_user_count(now_ms),
            joined_user_ids: Vec::new(),
            left_user_ids,
        }]
    }

    pub async fn is_room_hidden_on_site(&self, room_id: &str) -> bool {
        let guard = self.rooms.read().await;
        guard
            .get(room_id)
            .map(RoomChannel::is_hidden_on_site)
            .unwrap_or(false)
    }

    pub async fn broadcast_bytes(&self, room_id: &str, payload: Arc<Vec<u8>>) {
        let guard = self.rooms.read().await;
        if let Some(ch) = guard.get(room_id) {
            if ch.tx.receiver_count() > 0 {
                let _ = ch.tx.send(payload);
            }
        }
    }

    pub async fn increment_room_msg_counter(&self, room_id: &str) -> u64 {
        let mut guard = self.rooms.write().await;
        if let Some(ch) = guard.get_mut(room_id) {
            ch.msg_counter = ch.msg_counter.saturating_add(1);
            ch.msg_counter
        } else {
            0
        }
    }

    pub async fn push_and_broadcast(
        &self,
        room_id: &str,
        message: ChatMessage,
        payload: Arc<Vec<u8>>,
    ) {
        let mut guard = self.rooms.write().await;
        let Some(ch) = guard.get_mut(room_id) else {
            return;
        };
        if ch.recent.len() >= ROOM_RING_BUFFER_CAPACITY {
            ch.recent.pop_front();
        }
        ch.recent.push_back(message);

        if ch.tx.receiver_count() == 0 {
            guard.remove(room_id);
        } else {
            let _ = ch.tx.send(payload);
        }
    }

    /// Snapshots the reported message and up to 10 surrounding messages from the room's RAM buffer.
    pub async fn snapshot_report_context(
        &self,
        room_id: &str,
        message_id: &str,
    ) -> Option<(ChatMessage, Vec<ChatMessage>)> {
        let guard = self.rooms.read().await;
        let ch = guard.get(room_id)?;
        let pos = ch.recent.iter().position(|m| m.id == message_id)?;
        let target = ch.recent[pos].clone();
        let start = pos.saturating_sub(5);
        let end = (pos + 6).min(ch.recent.len());
        let ctx = ch.recent.range(start..end).cloned().collect();
        Some((target, ctx))
    }

    pub async fn cleanup_empty(&self, room_id: &str) {
        let mut guard = self.rooms.write().await;
        if let Some(ch) = guard.get(room_id) {
            if ch.tx.receiver_count() == 0 {
                guard.remove(room_id);
            }
        }
    }

    /// Updates cached author metadata in every room's ring buffer and broadcasts
    /// `UserUpdated` to any room that currently holds messages from `user.id`
    /// (or any DM room involving `user.id`).
    pub async fn update_user_and_broadcast(&self, user: &UserSummary, payload: Arc<Vec<u8>>) {
        let mut guard = self.rooms.write().await;
        for (room_id, ch) in guard.iter_mut() {
            let mut touched = false;
            for msg in ch.recent.iter_mut() {
                if msg.author.id == user.id {
                    msg.author.display_name = user.display_name.clone();
                    msg.author.verified = user.verified;
                    msg.author.hide_verification = user.hide_verification;
                    msg.author.active_badge = user.active_badge.clone();
                    msg.author.role_color = user.role_color.clone();
                    msg.author.external_user_id = user.external_user_id.clone();
                    msg.author.external_username = user.external_username.clone();
                    msg.author.custom_prefix = user.custom_prefix.clone();
                    msg.author.custom_prefix_color = user.custom_prefix_color.clone();
                    msg.author.custom_nick = user.custom_nick.clone();
                    msg.author.custom_suffix = user.custom_suffix.clone();
                    msg.author.custom_suffix_color = user.custom_suffix_color.clone();
                    touched = true;
                }
            }
            let raw_room = room_id.split_once('|').map(|(_, r)| r).unwrap_or(room_id);
            let is_dm_participant = raw_room
                .strip_prefix("dm:")
                .map(|rest| rest.split(':').any(|part| part == user.id))
                .unwrap_or(false);
            if (touched || is_dm_participant) && ch.tx.receiver_count() > 0 {
                let _ = ch.tx.send(Arc::clone(&payload));
            }
        }
    }

    /// Removes all messages authored by `user_ids` (or `external_user_id`) from every room's
    /// RAM buffer and broadcasts `PurgeUserMessages` to active rooms.
    pub async fn purge_user_messages(
        &self,
        user_ids: &[String],
        external_user_id: Option<&str>,
        payload: Arc<Vec<u8>>,
    ) {
        let mut guard = self.rooms.write().await;
        for ch in guard.values_mut() {
            ch.recent.retain(|m| {
                let match_uid = user_ids.iter().any(|uid| uid == &m.author.id);
                let match_ext = external_user_id
                    .map(|eid| m.author.external_user_id.as_deref() == Some(eid))
                    .unwrap_or(false);
                !(match_uid || match_ext)
            });
            if ch.tx.receiver_count() > 0 {
                let _ = ch.tx.send(Arc::clone(&payload));
            }
        }
    }
}
