use crate::i18n::{tr, Lang};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
#[cfg(windows)]
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcSnapshot {
    pub enabled: bool,
    pub roblox_running: bool,
    pub place_id: Option<String>,
    pub job_id: Option<String>,
    pub room_site_visible: bool,
    pub room_online_count: u32,
    pub lang: Lang,
}

impl Default for RpcSnapshot {
    fn default() -> Self {
        Self {
            enabled: false,
            roblox_running: false,
            place_id: None,
            job_id: None,
            room_site_visible: false,
            room_online_count: 0,
            lang: Lang::Ru,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RpcPlaceMetadata {
    pub discord_app_id: Option<String>,
    pub game_name: Option<String>,
    pub icon_url: Option<String>,
}

enum RpcWorkerMsg {
    Update(RpcSnapshot),
    Shutdown,
}

pub struct DiscordRpcHandle {
    tx: Sender<RpcWorkerMsg>,
    last_sent: Option<RpcSnapshot>,
}

impl DiscordRpcHandle {
    pub fn spawn(api_base: String, override_app_id: Option<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("chatoverlay-discord-rpc".to_string())
            .spawn(move || {
                run_worker(rx, api_base, override_app_id);
            })
            .expect("Failed to spawn Discord RPC worker thread");
        Self {
            tx,
            last_sent: None,
        }
    }

    #[cfg(test)]
    pub fn mock() -> Self {
        let (tx, _rx) = mpsc::channel();
        Self {
            tx,
            last_sent: None,
        }
    }

    pub fn update_state(&mut self, snapshot: RpcSnapshot) {
        if self.last_sent.as_ref() == Some(&snapshot) {
            return;
        }
        self.last_sent = Some(snapshot.clone());
        let _ = self.tx.send(RpcWorkerMsg::Update(snapshot));
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(RpcWorkerMsg::Shutdown);
    }
}

impl Drop for DiscordRpcHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(RpcWorkerMsg::Shutdown);
    }
}

pub fn validate_discord_app_id(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if (17..=22).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_digit()) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn validate_https_icon_url(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.len() <= 512
        && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        && trimmed.starts_with("https://")
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn clamp_rpc_text(raw: &str, max_bytes: usize) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    let mut out = String::new();
    for ch in clean.chars() {
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    if out.chars().count() < 2 {
        "Roblox".to_string()
    } else {
        out
    }
}

const ROBLOX_FALLBACK_ICON_DEFAULT: &str = "https://chatoverlay.online/roblox-icon.png";

fn fallback_roblox_icon_url(public_base_url: &str) -> String {
    let trimmed = public_base_url.trim().trim_end_matches('/');
    if trimmed.starts_with("https://") {
        format!("{trimmed}/roblox-icon.png")
    } else {
        ROBLOX_FALLBACK_ICON_DEFAULT.to_string()
    }
}

/// Builds the Discord `activity` JSON object, returning `None` when presence should be cleared.
pub fn build_activity_payload(
    snap: &RpcSnapshot,
    meta: Option<&RpcPlaceMetadata>,
    started_at_secs: Option<i64>,
    public_base_url: &str,
) -> Option<Value> {
    if !snap.enabled || !snap.roblox_running {
        return None;
    }

    let lang = snap.lang;
    let base = public_base_url.trim_end_matches('/');
    let buttons = vec![json!({
        "label": tr(lang, "Подробнее про ChatOverlay", "More about ChatOverlay"),
        "url": base
    })];

    let (details, state, large_image, large_text): (
        Option<String>,
        Option<String>,
        Option<String>,
        String,
    ) = if let Some(pid) = snap
        .place_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let resolved_title = meta
            .and_then(|m| m.game_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let large_image = meta.and_then(|m| validate_https_icon_url(m.icon_url.as_deref()));

        if !snap.room_site_visible {
            let details = clamp_rpc_text(
                resolved_title.unwrap_or(tr(lang, "В игре Roblox", "Playing Roblox")),
                120,
            );
            let state = tr(
                lang,
                "Использует ChatOverlay поверх игры",
                "Using ChatOverlay over the game",
            )
            .to_string();
            (Some(details), Some(state), large_image, "Roblox".to_string())
        } else {
            let details = clamp_rpc_text(
                resolved_title.unwrap_or(&format!("Roblox (Place {pid})")),
                120,
            );
            let count = snap.room_online_count.max(1);
            let state = match lang {
                Lang::Ru => format!("Используют ChatOverlay на сервере: {count}"),
                Lang::En => format!("Using ChatOverlay on server: {count}"),
            };
            let large_text = details.clone();
            (Some(details), Some(state), large_image, large_text)
        }
    } else {
        (None, None, None, "ROBLOX".to_string())
    };

    let mut activity = json!({
        "buttons": buttons,
        "instance": false
    });
    if let Some(d) = details {
        activity["details"] = json!(d);
    }
    if let Some(s) = state {
        activity["state"] = json!(s);
    }
    let resolved_large_image = large_image.unwrap_or_else(|| fallback_roblox_icon_url(public_base_url));
    activity["assets"] = json!({
        "large_image": resolved_large_image,
        "large_text": clamp_rpc_text(&large_text, 120)
    });
    if let Some(ts) = started_at_secs.filter(|&t| t > 0) {
        activity["timestamps"] = json!({ "start": ts });
    }
    Some(activity)
}

#[derive(Deserialize)]
struct ServerRpcConfigResp {
    discord_app_id: Option<String>,
}

#[derive(Deserialize)]
struct ServerRpcPlaceResp {
    discord_app_id: Option<String>,
    game_name: Option<String>,
    icon_url: Option<String>,
}

/// Transport abstraction supporting native Windows Named Pipes (`\\.\pipe\discord-ipc-N`),
/// Unix domain sockets on macOS/Linux (`discord-ipc-N`), as well as loopback WebSocket RPC bridges.
enum RpcTransport {
    #[cfg(windows)]
    Pipe(File),
    #[cfg(unix)]
    UnixPipe(std::os::unix::net::UnixStream),
    LoopbackWs(
        Box<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>>,
    ),
}

impl RpcTransport {
    fn connect(app_id: &str, rt: &tokio::runtime::Runtime) -> Result<Self, String> {
        let paths = crate::platform::discord_ipc_socket_paths();

        #[cfg(windows)]
        for path in &paths {
            if let Ok(mut file) = OpenOptions::new().read(true).write(true).open(path) {
                let handshake = json!({
                    "v": 1,
                    "client_id": app_id
                });
                if write_pipe_frame(&mut file, 0, &handshake.to_string()).is_err() {
                    continue;
                }
                if let Ok((op, reply)) = read_pipe_frame(&mut file) {
                    if op == 1 {
                        let parsed: Value = serde_json::from_str(&reply).unwrap_or(Value::Null);
                        if parsed["evt"].as_str() == Some("READY") {
                            tracing::info!(path = %path.display(), "Connected to Discord Rich Presence IPC pipe");
                            return Ok(Self::Pipe(file));
                        }
                        if let Some(msg) = parsed["data"]["message"].as_str() {
                            return Err(format!("Discord IPC handshake rejected: {msg}"));
                        }
                    }
                }
            }
        }

        #[cfg(unix)]
        for path in &paths {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(path) {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let handshake = json!({
                    "v": 1,
                    "client_id": app_id
                });
                if write_pipe_frame(&mut stream, 0, &handshake.to_string()).is_err() {
                    continue;
                }
                if let Ok((op, reply)) = read_pipe_frame(&mut stream) {
                    if op == 1 {
                        let parsed: Value = serde_json::from_str(&reply).unwrap_or(Value::Null);
                        if parsed["evt"].as_str() == Some("READY") {
                            tracing::info!(path = %path.display(), "Connected to Discord Rich Presence Unix socket");
                            return Ok(Self::UnixPipe(stream));
                        }
                        if let Some(msg) = parsed["data"]["message"].as_str() {
                            return Err(format!("Discord IPC handshake rejected: {msg}"));
                        }
                    }
                }
            }
        }

        // 2) Fallback: local arRPC / browser-bridge WebSocket (127.0.0.1:6463..=6472)
        // Used in RF when desktop Discord is unavailable and browser Discord + bridge is running.
        for port in 6463..=6472 {
            let addr: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
            if TcpStream::connect_timeout(&addr, Duration::from_millis(90)).is_err() {
                continue;
            }
            let ws_url = format!("ws://127.0.0.1:{port}/?v=1&encoding=json&client_id={app_id}");
            let connect_res = rt.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(2),
                    tokio_tungstenite::connect_async(&ws_url),
                )
                .await
            });
            if let Ok(Ok((mut ws, _))) = connect_res {
                let ready_ok = rt.block_on(async {
                    matches!(
                        tokio::time::timeout(Duration::from_secs(2), ws.next()).await,
                        Ok(Some(Ok(WsMessage::Text(_))))
                    )
                });
                if ready_ok {
                    tracing::info!(port, "Connected to local Discord RPC WebSocket bridge");
                    return Ok(Self::LoopbackWs(Box::new(ws)));
                }
            }
        }

        Err("Discord client or RPC bridge not running".to_string())
    }

    fn set_activity(
        &mut self,
        activity: Option<Value>,
        rt: &tokio::runtime::Runtime,
    ) -> Result<(), String> {
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": activity
            },
            "nonce": Uuid::new_v4().to_string()
        });
        self.send_json(&payload.to_string(), rt)
    }

    fn send_json(&mut self, json_str: &str, rt: &tokio::runtime::Runtime) -> Result<(), String> {
        match self {
            #[cfg(windows)]
            Self::Pipe(file) => {
                write_pipe_frame(file, 1, json_str)?;
                let (op, reply) = read_pipe_frame(file)?;
                if op == 2 {
                    return Err(format!("Discord closed IPC pipe: {reply}"));
                }
                Ok(())
            }
            #[cfg(unix)]
            Self::UnixPipe(stream) => {
                write_pipe_frame(stream, 1, json_str)?;
                let (op, reply) = read_pipe_frame(stream)?;
                if op == 2 {
                    return Err(format!("Discord closed IPC socket: {reply}"));
                }
                Ok(())
            }
            Self::LoopbackWs(ws) => rt.block_on(async {
                ws.send(WsMessage::Text(json_str.to_string().into()))
                    .await
                    .map_err(|e| format!("WS send failed: {e}"))?;
                let _ = tokio::time::timeout(Duration::from_millis(500), ws.next()).await;
                Ok(())
            }),
        }
    }

    fn close(mut self, rt: &tokio::runtime::Runtime) {
        let _ = self.set_activity(None, rt);
        match self {
            #[cfg(windows)]
            Self::Pipe(mut file) => {
                let _ = write_pipe_frame(&mut file, 2, "{}");
            }
            #[cfg(unix)]
            Self::UnixPipe(mut stream) => {
                let _ = write_pipe_frame(&mut stream, 2, "{}");
            }
            Self::LoopbackWs(mut ws) => {
                let _ = rt.block_on(tokio_tungstenite::WebSocketStream::close(&mut ws, None));
            }
        }
    }
}

fn write_pipe_frame<W: Write>(stream: &mut W, opcode: u32, payload: &str) -> Result<(), String> {
    let bytes = payload.as_bytes();
    let len = u32::try_from(bytes.len()).map_err(|_| "RPC payload too large".to_string())?;
    let mut frame = Vec::with_capacity(8 + bytes.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(bytes);
    stream
        .write_all(&frame)
        .map_err(|e| format!("Pipe write failed: {e}"))
}

fn read_pipe_frame<R: Read>(stream: &mut R) -> Result<(u32, String), String> {
    let mut header = [0u8; 8];
    stream
        .read_exact(&mut header)
        .map_err(|e| format!("Pipe header read failed: {e}"))?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > 1024 * 1024 {
        return Err("RPC response frame too large".to_string());
    }
    let mut body = vec![0u8; len];
    stream
        .read_exact(&mut body)
        .map_err(|e| format!("Pipe body read failed: {e}"))?;
    Ok((opcode, String::from_utf8_lossy(&body).into_owned()))
}

async fn fetch_rpc_config(http: &reqwest::Client, api_base: &str) -> Option<String> {
    let url = format!("{}/api/rpc/config", api_base.trim_end_matches('/'));
    let resp = http.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: ServerRpcConfigResp = resp.json().await.ok()?;
    validate_discord_app_id(parsed.discord_app_id.as_deref())
}

async fn fetch_place_metadata(
    http: &reqwest::Client,
    api_base: &str,
    place_id: &str,
) -> Option<RpcPlaceMetadata> {
    if place_id.is_empty() || place_id.len() > 24 || !place_id.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let url = format!("{}/api/rpc/place/{place_id}", api_base.trim_end_matches('/'));
    let resp = http.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: ServerRpcPlaceResp = resp.json().await.ok()?;
    Some(RpcPlaceMetadata {
        discord_app_id: validate_discord_app_id(parsed.discord_app_id.as_deref()),
        game_name: parsed.game_name.filter(|s| !s.trim().is_empty()),
        icon_url: validate_https_icon_url(parsed.icon_url.as_deref()),
    })
}

fn run_worker(
    rx: Receiver<RpcWorkerMsg>,
    api_base: String,
    override_app_id: Option<String>,
) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        tracing::warn!("Failed to create tokio runtime for Discord RPC");
        return;
    };
    let http = match reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            tracing::warn!(error = %err, "Failed to initialize HTTP client for Discord RPC");
            return;
        }
    };

    let public_base = if api_base.trim().is_empty() {
        "https://chatoverlay.online".to_string()
    } else {
        api_base.trim_end_matches('/').to_string()
    };

    let local_override = validate_discord_app_id(override_app_id.as_deref())
        .or_else(crate::config::embedded_discord_app_id);
    let mut server_app_id: Option<String> = None;
    let mut fetched_server_cfg = false;

    let mut place_cache: HashMap<String, (RpcPlaceMetadata, Instant)> = HashMap::new();
    let mut current_snap = RpcSnapshot::default();
    let mut transport: Option<RpcTransport> = None;
    let mut active_app_id: Option<String> = None;
    let mut session_started_at: Option<i64> = None;
    let mut prev_session_key: (bool, Option<String>) = (false, None);
    let mut last_unavailable_log: Option<Instant> = None;
    let mut last_sent_activity: Option<Value> = None;
    let mut dirty = false;

    loop {
        let wait_dur = if current_snap.enabled && current_snap.roblox_running && transport.is_none()
        {
            Duration::from_secs(12)
        } else {
            Duration::from_secs(60)
        };

        match rx.recv_timeout(wait_dur) {
            Ok(RpcWorkerMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(tr) = transport.take() {
                    tr.close(&rt);
                }
                return;
            }
            Ok(RpcWorkerMsg::Update(mut next_snap)) => {
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        RpcWorkerMsg::Shutdown => {
                            if let Some(tr) = transport.take() {
                                tr.close(&rt);
                            }
                            return;
                        }
                        RpcWorkerMsg::Update(newer) => next_snap = newer,
                    }
                }
                if next_snap != current_snap {
                    current_snap = next_snap;
                    dirty = true;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if current_snap.enabled && current_snap.roblox_running {
                    if transport.is_none() {
                        dirty = true;
                    } else if let Some(pid) = current_snap.place_id.as_deref().filter(|s| !s.is_empty()) {
                        let cache_stale = place_cache
                            .get(pid)
                            .map(|(_, ts)| ts.elapsed() >= Duration::from_secs(600))
                            .unwrap_or(true);
                        if cache_stale {
                            dirty = true;
                        }
                    }
                }
            }
        }

        if !dirty {
            continue;
        }
        dirty = false;

        if !current_snap.enabled || !current_snap.roblox_running {
            session_started_at = None;
            prev_session_key = (false, None);
            last_sent_activity = None;
            if let Some(tr) = transport.take() {
                tr.close(&rt);
            }
            active_app_id = None;
            continue;
        }

        let session_key = (current_snap.roblox_running, current_snap.place_id.clone());
        if session_key != prev_session_key {
            prev_session_key = session_key;
            session_started_at = Some(chrono::Utc::now().timestamp());
        }

        let place_meta = current_snap
            .place_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|pid| {
                let cached = place_cache.get(pid);
                if let Some((m, ts)) = cached {
                    if ts.elapsed() < Duration::from_secs(600) {
                        return Some(m.clone());
                    }
                }
                let stale_fallback = cached.map(|(m, _)| m.clone());
                let fetched = rt.block_on(fetch_place_metadata(&http, &public_base, pid));
                if let Some(ref m) = fetched {
                    if server_app_id.is_none() {
                        server_app_id = m.discord_app_id.clone();
                    }
                    place_cache.insert(pid.to_string(), (m.clone(), Instant::now()));
                }
                fetched.or(stale_fallback)
            });

        if local_override.is_none() && server_app_id.is_none() && !fetched_server_cfg {
            fetched_server_cfg = true;
            server_app_id = rt.block_on(fetch_rpc_config(&http, &public_base));
        }

        let resolved_app_id = local_override
            .clone()
            .or_else(|| {
                place_meta
                    .as_ref()
                    .and_then(|m| m.discord_app_id.clone())
            })
            .or_else(|| server_app_id.clone());

        let Some(app_id) = resolved_app_id else {
            if last_unavailable_log
                .map(|t| t.elapsed() > Duration::from_secs(120))
                .unwrap_or(true)
            {
                tracing::info!("Discord Rich Presence enabled, waiting for Discord Application ID configuration");
                last_unavailable_log = Some(Instant::now());
            }
            continue;
        };

        if active_app_id.as_deref() != Some(app_id.as_str()) {
            if let Some(tr) = transport.take() {
                tr.close(&rt);
            }
            last_sent_activity = None;
            active_app_id = Some(app_id.clone());
        }

        if transport.is_none() {
            match RpcTransport::connect(&app_id, &rt) {
                Ok(tr) => {
                    transport = Some(tr);
                    last_sent_activity = None;
                    last_unavailable_log = None;
                }
                Err(reason) => {
                    if last_unavailable_log
                        .map(|t| t.elapsed() > Duration::from_secs(60))
                        .unwrap_or(true)
                    {
                        tracing::debug!(reason = %reason, "Discord RPC unavailable on this machine (not installed, closed, or blocked)");
                        last_unavailable_log = Some(Instant::now());
                    }
                    continue;
                }
            }
        }

        let activity = build_activity_payload(
            &current_snap,
            place_meta.as_ref(),
            session_started_at,
            &public_base,
        );
        if last_sent_activity.as_ref() == activity.as_ref() {
            continue;
        }
        if let Some(ref mut tr) = transport {
            if let Err(err) = tr.set_activity(activity.clone(), &rt) {
                tracing::debug!(error = %err, "Discord RPC activity update failed; resetting pipe");
                transport = None;
                last_sent_activity = None;
            } else {
                last_sent_activity = activity;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_payload_disabled_or_not_running_clears_presence() {
        let mut snap = RpcSnapshot::default();
        assert!(build_activity_payload(&snap, None, Some(100), "https://chatoverlay.online").is_none());

        snap.enabled = true;
        snap.roblox_running = false;
        assert!(build_activity_payload(&snap, None, Some(100), "https://chatoverlay.online").is_none());
    }

    #[test]
    fn activity_payload_hides_private_server_details_and_formats_public() {
        let meta = RpcPlaceMetadata {
            discord_app_id: Some("123456789012345678".into()),
            game_name: Some("Greenville".into()),
            icon_url: Some("https://tr.rbxcdn.com/icon.png".into()),
        };

        let public_snap = RpcSnapshot {
            enabled: true,
            roblox_running: true,
            place_id: Some("891852901".into()),
            job_id: Some("job-1".into()),
            room_site_visible: true,
            room_online_count: 5,
            lang: Lang::Ru,
        };
        let pub_act = build_activity_payload(
            &public_snap,
            Some(&meta),
            Some(1700000000),
            "https://chatoverlay.online",
        )
        .unwrap();
        assert_eq!(pub_act["details"], "Greenville");
        assert_eq!(pub_act["state"], "Используют ChatOverlay на сервере: 5");
        assert_eq!(pub_act["assets"]["large_image"], "https://tr.rbxcdn.com/icon.png");
        assert!(pub_act["assets"]["small_image"].is_null());
        assert_eq!(pub_act["buttons"].as_array().unwrap().len(), 1);
        assert_eq!(pub_act["buttons"][0]["label"], "Подробнее про ChatOverlay");
        assert_eq!(pub_act["buttons"][0]["url"], "https://chatoverlay.online");

        let solo_snap = RpcSnapshot {
            room_online_count: 1,
            ..public_snap.clone()
        };
        let solo_act = build_activity_payload(
            &solo_snap,
            Some(&meta),
            Some(1700000000),
            "https://chatoverlay.online",
        )
        .unwrap();
        assert_eq!(solo_act["state"], "Используют ChatOverlay на сервере: 1");

        let solo_en_snap = RpcSnapshot {
            lang: Lang::En,
            ..solo_snap
        };
        let solo_en_act = build_activity_payload(
            &solo_en_snap,
            Some(&meta),
            Some(1700000000),
            "https://chatoverlay.online",
        )
        .unwrap();
        assert_eq!(solo_en_act["state"], "Using ChatOverlay on server: 1");
        assert_eq!(solo_en_act["buttons"][0]["label"], "More about ChatOverlay");

        let hidden_snap = RpcSnapshot {
            room_site_visible: false,
            ..public_snap
        };
        let priv_act = build_activity_payload(
            &hidden_snap,
            Some(&meta),
            Some(1700000000),
            "https://chatoverlay.online",
        )
        .unwrap();
        assert_eq!(priv_act["state"], "Использует ChatOverlay поверх игры");
        assert_eq!(priv_act["buttons"].as_array().unwrap().len(), 1);

        let lobby_snap = RpcSnapshot {
            enabled: true,
            roblox_running: true,
            place_id: None,
            job_id: None,
            room_site_visible: false,
            room_online_count: 0,
            lang: Lang::Ru,
        };
        let lobby_act =
            build_activity_payload(&lobby_snap, None, Some(1700000000), "https://chatoverlay.online")
                .unwrap();
        assert_eq!(
            lobby_act["assets"]["large_image"],
            "https://chatoverlay.online/roblox-icon.png"
        );
        assert_eq!(lobby_act["assets"]["large_text"], "ROBLOX");
        assert!(lobby_act.get("details").is_none());
        assert!(lobby_act.get("state").is_none());
    }

    #[test]
    fn validates_discord_app_id_and_icon_url_strictly() {
        assert_eq!(
            validate_discord_app_id(Some("123456789012345678")).as_deref(),
            Some("123456789012345678")
        );
        assert!(validate_discord_app_id(Some("12345")).is_none());
        assert!(validate_discord_app_id(Some("not-digits-123456789")).is_none());
        assert!(validate_https_icon_url(Some("https://tr.rbxcdn.com/a.png")).is_some());
        assert!(validate_https_icon_url(Some("http://insecure.example/a.png")).is_none());
        assert!(validate_https_icon_url(Some("javascript:alert(1)")).is_none());
    }

    #[test]
    fn pipe_frame_roundtrip_and_oversized_rejection() {
        let mut buf = Vec::new();
        write_pipe_frame(&mut buf, 1, r#"{"cmd":"SET_ACTIVITY"}"#).unwrap();
        let mut cursor = std::io::Cursor::new(buf);
        let (op, body) = read_pipe_frame(&mut cursor).unwrap();
        assert_eq!(op, 1);
        assert_eq!(body, r#"{"cmd":"SET_ACTIVITY"}"#);

        // Reject > 1 MiB response frames before allocating
        let mut bad_header = Vec::new();
        bad_header.extend_from_slice(&1u32.to_le_bytes());
        bad_header.extend_from_slice(&(2u32 * 1024 * 1024).to_le_bytes());
        let mut bad_cursor = std::io::Cursor::new(bad_header);
        assert!(read_pipe_frame(&mut bad_cursor).is_err());
    }

    #[test]
    fn clamp_rpc_text_and_fallback_icon_handle_edge_cases() {
        assert_eq!(clamp_rpc_text("a", 120), "Roblox");
        assert_eq!(clamp_rpc_text("  \n\t ", 120), "Roblox");
        assert_eq!(clamp_rpc_text("Привет\nМир", 8), "Прив");
        assert_eq!(
            fallback_roblox_icon_url("https://chatoverlay.online/"),
            "https://chatoverlay.online/roblox-icon.png"
        );
        assert_eq!(
            fallback_roblox_icon_url("http://127.0.0.1:8080"),
            ROBLOX_FALLBACK_ICON_DEFAULT
        );

        let mut rpc = DiscordRpcHandle::mock();
        let snap = RpcSnapshot {
            enabled: true,
            roblox_running: true,
            ..RpcSnapshot::default()
        };
        rpc.update_state(snap.clone());
        rpc.update_state(snap);
        rpc.shutdown();
    }

    #[test]
    fn discord_ipc_socket_paths_matches_target_platform() {
        let paths = crate::platform::discord_ipc_socket_paths();
        #[cfg(windows)]
        {
            assert_eq!(paths.len(), 10);
            assert!(paths
                .iter()
                .enumerate()
                .all(|(i, p)| p == std::path::Path::new(&format!(r"\\.\pipe\discord-ipc-{i}"))));
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            assert!(paths.len() >= 10);
            assert!(paths.iter().any(|p| p.ends_with("discord-ipc-0")));
        }
    }
}
