use crate::config::AppConfig;
use crate::rate_limit::{IpLockout, SlidingRateLimiter};
use chatoverlay_shared::{ChatMessage, UpdateManifest, UserSummary};
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, RwLock};

pub const ROOM_RING_BUFFER_CAPACITY: usize = 40;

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
}

impl AppState {
    pub fn new(pool: SqlitePool, config: AppConfig) -> Self {
        let (kick_tx, _) = broadcast::channel(64);
        let (admin_tx, _) = broadcast::channel(256);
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
        }
    }

    pub fn emit_admin_event(&self, event: AdminLiveEvent) {
        let _ = self.admin_tx.send(event);
    }
}

struct RoomChannel {
    tx: broadcast::Sender<Arc<Vec<u8>>>,
    /// Warm ring buffer of the latest 40 messages (restored from SQLite on room load).
    recent: VecDeque<ChatMessage>,
    /// Active WS connections in this room (`conn_id -> user_id`) for live online count.
    members: HashMap<u64, String>,
}

impl RoomChannel {
    fn unique_user_count(&self) -> u32 {
        let unique: HashSet<&str> = self.members.values().map(String::as_str).collect();
        unique.len() as u32
    }

    fn unique_user_ids(&self) -> Vec<String> {
        let unique: HashSet<&str> = self.members.values().map(String::as_str).collect();
        unique.into_iter().map(str::to_string).collect()
    }
}

pub fn scoped_room_key(version_tag: &str, room_id: &str) -> String {
    format!("ver:{version_tag}|{room_id}")
}

pub struct RoomHub {
    rooms: RwLock<HashMap<String, RoomChannel>>,
    online_users: RwLock<HashMap<String, Vec<(u64, String, mpsc::Sender<Arc<Vec<u8>>>)>>>,
}

impl RoomHub {
    pub fn new() -> Self {
        Self {
            rooms: RwLock::new(HashMap::new()),
            online_users: RwLock::new(HashMap::new()),
        }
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

    pub async fn unregister_online_user(&self, user_id: &str, conn_id: u64) -> bool {
        let mut guard = self.online_users.write().await;
        if let Some(list) = guard.get_mut(user_id) {
            list.retain(|(id, _, _)| *id != conn_id);
            if list.is_empty() {
                guard.remove(user_id);
                return true;
            }
        }
        false
    }

    pub async fn online_user_ids(&self) -> HashSet<String> {
        let guard = self.online_users.read().await;
        guard.keys().cloned().collect()
    }

    /// Returns `(online_user_ids, in_game_user_ids)` where `in_game` means the user
    /// currently has an active subscription to an `inst:` (Roblox server) room.
    pub async fn online_presence(&self) -> (HashSet<String>, HashSet<String>) {
        let online_ids = self.online_user_ids().await;
        let mut in_game_ids = HashSet::new();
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
        (online_ids, in_game_ids)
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
            let _ = tx.send(Arc::clone(&payload)).await;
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
            let _ = tx.send(Arc::clone(&payload)).await;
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
            let _ = tx.send(Arc::clone(&payload)).await;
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
        bool,
    ) {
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
            }
        });
        let already_present = ch.members.values().any(|uid| uid == user_id);
        ch.members.insert(conn_id, user_id.to_string());
        let count = ch.unique_user_count();
        let user_ids = ch.unique_user_ids();
        (
            ch.tx.subscribe(),
            ch.recent.iter().cloned().collect(),
            count,
            user_ids,
            !already_present,
        )
    }

    pub async fn unsubscribe(&self, room_id: &str, conn_id: u64) -> Option<(u32, Option<String>)> {
        let mut guard = self.rooms.write().await;
        if let Some(ch) = guard.get_mut(room_id) {
            let removed_uid = ch.members.remove(&conn_id);
            if ch.members.is_empty() && ch.tx.receiver_count() == 0 {
                guard.remove(room_id);
                return None;
            }
            let left_uid = removed_uid.filter(|uid| !ch.members.values().any(|other| other == uid));
            return Some((ch.unique_user_count(), left_uid));
        }
        None
    }

    pub async fn broadcast_bytes(&self, room_id: &str, payload: Arc<Vec<u8>>) {
        let guard = self.rooms.read().await;
        if let Some(ch) = guard.get(room_id) {
            if ch.tx.receiver_count() > 0 {
                let _ = ch.tx.send(payload);
            }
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
