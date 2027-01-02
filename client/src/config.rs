use crate::i18n::AppLanguage;
use directories::ProjectDirs;
use keyring::Entry;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const KEYRING_SERVICE: &str = "ChatOverlay";
const KEYRING_REFRESH_USER: &str = "refresh_token";
const KEYRING_USERNAME_KEY: &str = "saved_username";
const KEYRING_DEVICE_KEY: &str = "device_key";

mod build_secrets {
    include!(concat!(env!("OUT_DIR"), "/build_secrets.rs"));
}

pub fn embedded_build_code() -> String {
    build_secrets::embedded_build_code()
}

pub fn embedded_update_pubkey() -> [u8; 32] {
    build_secrets::embedded_update_pubkey()
}

pub fn embedded_discord_app_id() -> Option<String> {
    let raw = build_secrets::embedded_discord_app_id();
    let trimmed = raw.trim();
    if (17..=22).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_digit()) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn default_false() -> bool {
    false
}

fn default_bg_opacity() -> f32 {
    0.72
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatEra {
    #[default]
    Standard,
    Retro,
    Modern,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverlayTheme {
    #[default]
    Obsidian,
    Glass,
    Midnight,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WindowLayoutGeometry {
    pub chat_offset_x: f32,
    pub chat_offset_y: f32,
    pub chat_width_delta: f32,
    pub chat_height_delta: f32,
    pub pill_offset_x: f32,
    pub pill_offset_y: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PlaceLayoutPreset {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place_name: Option<String>,
    pub chat_offset_x: f32,
    pub chat_offset_y: f32,
    pub chat_width_delta: f32,
    pub chat_height_delta: f32,
    pub pill_offset_x: f32,
    pub pill_offset_y: f32,
    pub updated_at: i64,
}

impl From<&PlaceLayoutPreset> for WindowLayoutGeometry {
    fn from(p: &PlaceLayoutPreset) -> Self {
        Self {
            chat_offset_x: p.chat_offset_x,
            chat_offset_y: p.chat_offset_y,
            chat_width_delta: p.chat_width_delta,
            chat_height_delta: p.chat_height_delta,
            pill_offset_x: p.pill_offset_x,
            pill_offset_y: p.pill_offset_y,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Optional custom API base override; when `None`, uses build-embedded endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    /// Optional custom WS URL override; when `None`, uses build-embedded endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ws_url: Option<String>,
    pub rp_mode: bool,
    pub rp_color: String,
    pub only_when_game_active: bool,
    pub target_process_name: String,
    pub bare_slash_hotkey: bool,
    /// Display Roblox Username instead of DisplayName in general and DM chat (disabled by default).
    pub show_username: bool,
    /// Show "X печатает..." indicator at the bottom of the chat feed (disabled by default).
    pub show_typing_indicator: bool,
    /// Launch ChatOverlay automatically with Windows (disabled by default).
    pub autostart_windows: bool,
    /// Enable Discord Rich Presence via local Discord IPC / arRPC bridge (enabled by default, toggled in overlay Settings).
    pub discord_rpc_enabled: bool,
    /// One-time migration flag so existing installs get Discord RPC enabled by default once.
    #[serde(default = "default_false")]
    pub discord_rpc_default_enabled_v2: bool,
    /// Optional Discord Application ID override for Rich Presence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discord_app_id: Option<String>,
    /// UI language preference (Auto detects Windows system locale; Ru / En override).
    pub language: AppLanguage,
    /// Message text size multiplier inside chat feeds (0.75..=1.35, default 1.0).
    pub chat_font_scale: f32,
    /// 0.0 = Auto-scale based on game window height; 0.70..=1.40 = manual UI scale.
    pub ui_scale: f32,
    /// Visual theme preset for chat & modular settings window.
    #[serde(default)]
    pub overlay_theme: OverlayTheme,
    /// Visual chat era (Standard modern overlay vs classic corner-flush Retro Roblox chat).
    #[serde(default)]
    pub chat_era: ChatEra,
    /// Active background opacity (0.25..=0.95, default 0.72).
    #[serde(default = "default_bg_opacity")]
    pub bg_opacity: f32,
    /// User-customized window offset & size deltas (in logical pt relative to default layout).
    #[serde(default)]
    pub chat_offset_x: f32,
    #[serde(default)]
    pub chat_offset_y: f32,
    #[serde(default)]
    pub chat_width_delta: f32,
    #[serde(default)]
    pub chat_height_delta: f32,
    #[serde(default)]
    pub pill_offset_x: f32,
    #[serde(default)]
    pub pill_offset_y: f32,
    /// Per-place saved chat & pill geometry presets keyed by Roblox `place_id`.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub place_layouts: HashMap<String, PlaceLayoutPreset>,
    #[serde(default)]
    pub dms_section_collapsed: bool,
    #[serde(default)]
    pub groups_section_collapsed: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            api_base: None,
            ws_url: None,
            rp_mode: true,
            rp_color: "#C2A2DA".to_string(),
            only_when_game_active: true,
            target_process_name: crate::platform::default_target_process_name().to_string(),
            bare_slash_hotkey: true,
            show_username: false,
            show_typing_indicator: false,
            autostart_windows: false,
            discord_rpc_enabled: true,
            discord_rpc_default_enabled_v2: true,
            discord_app_id: None,
            language: AppLanguage::Auto,
            chat_font_scale: 1.0,
            ui_scale: 0.0,
            overlay_theme: OverlayTheme::Obsidian,
            chat_era: ChatEra::Standard,
            bg_opacity: 0.72,
            chat_offset_x: 0.0,
            chat_offset_y: 0.0,
            chat_width_delta: 0.0,
            chat_height_delta: 0.0,
            pill_offset_x: 0.0,
            pill_offset_y: 0.0,
            place_layouts: HashMap::new(),
            dms_section_collapsed: false,
            groups_section_collapsed: false,
        }
    }
}

fn is_safe_endpoint_override(raw: &str, allow_ws: bool) -> bool {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    let is_loopback_http = low.starts_with("http://127.0.0.1:")
        || low.starts_with("http://127.0.0.1/")
        || low == "http://127.0.0.1"
        || low.starts_with("http://localhost:")
        || low.starts_with("http://localhost/")
        || low == "http://localhost";
    let is_loopback_ws = low.starts_with("ws://127.0.0.1:")
        || low.starts_with("ws://127.0.0.1/")
        || low.starts_with("ws://localhost:")
        || low.starts_with("ws://localhost/");
    if allow_ws {
        low.starts_with("wss://") || is_loopback_ws
    } else {
        low.starts_with("https://") || is_loopback_http
    }
}

impl AppConfig {
    pub fn default_layout_geometry(&self) -> WindowLayoutGeometry {
        WindowLayoutGeometry {
            chat_offset_x: self.chat_offset_x,
            chat_offset_y: self.chat_offset_y,
            chat_width_delta: self.chat_width_delta,
            chat_height_delta: self.chat_height_delta,
            pill_offset_x: self.pill_offset_x,
            pill_offset_y: self.pill_offset_y,
        }
    }

    pub fn effective_layout_geometry(&self, place_id: Option<&str>) -> WindowLayoutGeometry {
        if let Some(pid) = place_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(preset) = self.place_layouts.get(pid) {
                return WindowLayoutGeometry::from(preset);
            }
        }
        self.default_layout_geometry()
    }

    pub fn layout_geometry_for_target(&self, target_place_id: Option<&str>) -> WindowLayoutGeometry {
        self.effective_layout_geometry(target_place_id)
    }

    pub fn set_layout_geometry_for_target(
        &mut self,
        target_place_id: Option<&str>,
        place_name: Option<&str>,
        geom: WindowLayoutGeometry,
    ) {
        let f = |v: f32| if v.is_finite() { v } else { 0.0 };
        let geom = WindowLayoutGeometry {
            chat_offset_x: f(geom.chat_offset_x),
            chat_offset_y: f(geom.chat_offset_y),
            chat_width_delta: f(geom.chat_width_delta),
            chat_height_delta: f(geom.chat_height_delta),
            pill_offset_x: f(geom.pill_offset_x),
            pill_offset_y: f(geom.pill_offset_y),
        };
        if let Some(pid) = target_place_id.map(str::trim).filter(|s| !s.is_empty()) {
            let clean_name = place_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let now_ms = chrono::Utc::now().timestamp_millis();
            let entry = self.place_layouts.entry(pid.to_string()).or_default();
            if clean_name.is_some() {
                entry.place_name = clean_name;
            }
            entry.chat_offset_x = geom.chat_offset_x;
            entry.chat_offset_y = geom.chat_offset_y;
            entry.chat_width_delta = geom.chat_width_delta;
            entry.chat_height_delta = geom.chat_height_delta;
            entry.pill_offset_x = geom.pill_offset_x;
            entry.pill_offset_y = geom.pill_offset_y;
            entry.updated_at = now_ms;
        } else {
            self.chat_offset_x = geom.chat_offset_x;
            self.chat_offset_y = geom.chat_offset_y;
            self.chat_width_delta = geom.chat_width_delta;
            self.chat_height_delta = geom.chat_height_delta;
            self.pill_offset_x = geom.pill_offset_x;
            self.pill_offset_y = geom.pill_offset_y;
        }
    }

    pub fn reset_layout_target(&mut self, target_place_id: Option<&str>) -> bool {
        if let Some(pid) = target_place_id.map(str::trim).filter(|s| !s.is_empty()) {
            self.place_layouts.remove(pid).is_some()
        } else {
            let had_any = self.chat_offset_x != 0.0
                || self.chat_offset_y != 0.0
                || self.chat_width_delta != 0.0
                || self.chat_height_delta != 0.0
                || self.pill_offset_x != 0.0
                || self.pill_offset_y != 0.0;
            self.chat_offset_x = 0.0;
            self.chat_offset_y = 0.0;
            self.chat_width_delta = 0.0;
            self.chat_height_delta = 0.0;
            self.pill_offset_x = 0.0;
            self.pill_offset_y = 0.0;
            had_any
        }
    }

    pub fn effective_api_base(&self) -> String {
        self.api_base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && is_safe_endpoint_override(s, false))
            .map(str::to_string)
            .unwrap_or_else(build_secrets::embedded_api_base)
    }

    pub fn effective_ws_url(&self) -> String {
        self.ws_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && is_safe_endpoint_override(s, true))
            .map(str::to_string)
            .unwrap_or_else(build_secrets::embedded_ws_url)
    }
    pub fn config_path() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("portable.flag").exists() {
                    return dir.join("config.json");
                }
            }
        }
        #[cfg(windows)]
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let dir = PathBuf::from(appdata)
                .join("ChatOverlay")
                .join("ChatOverlay")
                .join("config");
            let _ = fs::create_dir_all(&dir);
            return dir.join("config.json");
        }
        if let Some(dirs) = ProjectDirs::from("online", "ChatOverlay", "ChatOverlay") {
            let dir = dirs.config_dir();
            let _ = fs::create_dir_all(dir);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
            }
            return dir.join("config.json");
        }
        PathBuf::from("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
                // Migrate legacy config.json that persisted default embedded endpoints
                let emb_api = build_secrets::embedded_api_base();
                let emb_ws = build_secrets::embedded_ws_url();
                let mut migrated = false;
                if matches!(cfg.api_base.as_deref().map(str::trim), Some(v) if v == emb_api || v == "http://127.0.0.1:8080") {
                    if emb_api != "http://127.0.0.1:8080" || cfg.api_base.as_deref().map(str::trim) == Some(emb_api.as_str()) {
                        cfg.api_base = None;
                        migrated = true;
                    }
                }
                if matches!(cfg.ws_url.as_deref().map(str::trim), Some(v) if v == emb_ws || v == "ws://127.0.0.1:8080/ws") {
                    if emb_ws != "ws://127.0.0.1:8080/ws" || cfg.ws_url.as_deref().map(str::trim) == Some(emb_ws.as_str()) {
                        cfg.ws_url = None;
                        migrated = true;
                    }
                }
                if !cfg.discord_rpc_default_enabled_v2 {
                    cfg.discord_rpc_enabled = true;
                    cfg.discord_rpc_default_enabled_v2 = true;
                    migrated = true;
                }
                if migrated {
                    cfg.save();
                }
                return cfg;
            }
        }
        let cfg = Self::default();
        cfg.save();
        cfg
    }

    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        let path = Self::config_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            #[cfg(unix)]
            write_private_unix_file(&path, json.as_bytes());
            #[cfg(not(unix))]
            {
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(path, json);
            }
        }
    }
}

fn refresh_key_for(ext_id: Option<&str>) -> String {
    match ext_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => format!("{KEYRING_REFRESH_USER}:{id}"),
        None => KEYRING_REFRESH_USER.to_string(),
    }
}

#[cfg(unix)]
pub(crate) fn write_private_unix_file(path: &PathBuf, content: &[u8]) {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(path)
    {
        let _ = f.write_all(content);
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}

#[cfg(unix)]
fn unix_credentials_fallback_path() -> PathBuf {
    AppConfig::config_path()
        .parent()
        .map(|p| p.join("credentials.json"))
        .unwrap_or_else(|| PathBuf::from("credentials.json"))
}

#[cfg(unix)]
fn load_unix_credentials_map() -> std::collections::BTreeMap<String, String> {
    let path = unix_credentials_fallback_path();
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[cfg(unix)]
fn save_unix_credentials_map(map: &std::collections::BTreeMap<String, String>) {
    if let Ok(json) = serde_json::to_string(map) {
        write_private_unix_file(&unix_credentials_fallback_path(), json.as_bytes());
    }
}

pub fn save_session_credentials_for(ext_id: Option<&str>, username: &str, refresh_token: &str) {
    let clean_ext = ext_id.map(str::trim).filter(|s| !s.is_empty());
    let key = refresh_key_for(clean_ext);
    let mut stored_in_keyring = false;
    if let Ok(entry) = Entry::new(KEYRING_SERVICE, &key) {
        if entry.set_password(refresh_token).is_ok() {
            stored_in_keyring = true;
        }
    }
    if clean_ext.is_none() {
        if let Ok(entry) = Entry::new(KEYRING_SERVICE, KEYRING_USERNAME_KEY) {
            let _ = entry.set_password(username);
        }
    }
    #[cfg(unix)]
    if !stored_in_keyring {
        let mut map = load_unix_credentials_map();
        map.insert(key, refresh_token.to_string());
        if clean_ext.is_none() && !username.is_empty() {
            map.insert(KEYRING_USERNAME_KEY.to_string(), username.to_string());
        }
        save_unix_credentials_map(&map);
    }
    #[cfg(not(unix))]
    let _ = stored_in_keyring;
}

pub fn load_refresh_token_for(ext_id: Option<&str>) -> Option<(Option<String>, String)> {
    let key = refresh_key_for(ext_id);
    if let Some(token) = Entry::new(KEYRING_SERVICE, &key)
        .ok()
        .and_then(|e| e.get_password().ok())
        .filter(|s| !s.is_empty())
    {
        let username = if ext_id.is_none() {
            Entry::new(KEYRING_SERVICE, KEYRING_USERNAME_KEY)
                .ok()
                .and_then(|e| e.get_password().ok())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        return Some((username, token));
    }
    #[cfg(unix)]
    {
        let map = load_unix_credentials_map();
        if let Some(token) = map.get(&key).filter(|s| !s.is_empty()).cloned() {
            let username = if ext_id.is_none() {
                map.get(KEYRING_USERNAME_KEY).filter(|s| !s.is_empty()).cloned()
            } else {
                None
            };
            return Some((username, token));
        }
    }
    None
}

pub fn clear_session_credentials_for(ext_id: Option<&str>) {
    let key = refresh_key_for(ext_id);
    if let Ok(entry) = Entry::new(KEYRING_SERVICE, &key) {
        let _ = entry.delete_credential();
    }
    #[cfg(unix)]
    {
        let mut map = load_unix_credentials_map();
        if map.remove(&key).is_some() {
            save_unix_credentials_map(&map);
        }
    }
}

pub fn load_or_create_device_key() -> String {
    if let Ok(entry) = Entry::new(KEYRING_SERVICE, KEYRING_DEVICE_KEY) {
        if let Ok(existing) = entry.get_password() {
            if existing.len() >= 32 {
                return existing;
            }
        }
    }

    let fallback_path = AppConfig::config_path()
        .parent()
        .map(|p| p.join("device.key"))
        .unwrap_or_else(|| PathBuf::from("device.key"));
    if let Ok(existing) = fs::read_to_string(&fallback_path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 {
            return trimmed.to_string();
        }
    }

    let generated = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    if let Ok(entry) = Entry::new(KEYRING_SERVICE, KEYRING_DEVICE_KEY) {
        let _ = entry.set_password(&generated);
    }
    #[cfg(unix)]
    {
        write_private_unix_file(&fallback_path, generated.as_bytes());
    }
    #[cfg(not(unix))]
    {
        if let Some(parent) = fallback_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&fallback_path, &generated);
    }
    generated
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    crate::platform::set_autostart(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_config_backwards_compatible_with_legacy_and_unknown_fields() {
        let legacy_json = r##"{
            "rp_mode": false,
            "rp_color": "#ABCDEF",
            "only_when_game_active": false,
            "target_process_name": "RobloxPlayerBeta.exe",
            "bare_slash_hotkey": false,
            "show_username": true,
            "autostart_windows": true,
            "discord_rpc_enabled": false,
            "unknown_future_setting": 42
        }"##;

        let parsed: AppConfig = serde_json::from_str(legacy_json).expect("legacy config must deserialize");
        assert!(!parsed.rp_mode);
        assert_eq!(parsed.rp_color, "#ABCDEF");
        assert!(!parsed.only_when_game_active);
        assert_eq!(parsed.target_process_name, "RobloxPlayerBeta.exe");
        assert!(!parsed.bare_slash_hotkey);
        assert!(parsed.show_username);
        assert!(parsed.autostart_windows);
        assert!(!parsed.discord_rpc_enabled);
        // Legacy configs missing `discord_rpc_default_enabled_v2` deserialize it as false so migration triggers on load
        assert!(!parsed.discord_rpc_default_enabled_v2);
        // New layout/theme fields fall back to defaults
        assert_eq!(parsed.overlay_theme, OverlayTheme::Obsidian);
        assert_eq!(parsed.chat_era, ChatEra::Standard);
        assert!((parsed.bg_opacity - 0.72).abs() < f32::EPSILON);
        assert_eq!(parsed.language, AppLanguage::Auto);
    }

    #[test]
    fn app_config_defaults_and_effective_endpoints() {
        let mut cfg = AppConfig::default();
        assert!(cfg.rp_mode);
        assert!(cfg.only_when_game_active);
        assert!(cfg.discord_rpc_enabled);
        assert!(cfg.discord_rpc_default_enabled_v2);
        assert!(!cfg.autostart_windows);
        assert_eq!(
            cfg.target_process_name,
            crate::platform::default_target_process_name()
        );

        let default_api = cfg.effective_api_base();
        let default_ws = cfg.effective_ws_url();
        assert!(!default_api.is_empty());
        assert!(!default_ws.is_empty());

        cfg.api_base = Some("   ".to_string());
        cfg.ws_url = Some("".to_string());
        assert_eq!(cfg.effective_api_base(), default_api);
        assert_eq!(cfg.effective_ws_url(), default_ws);

        cfg.api_base = Some(" https://custom.example ".to_string());
        cfg.ws_url = Some(" wss://custom.example/ws ".to_string());
        assert_eq!(cfg.effective_api_base(), "https://custom.example");
        assert_eq!(cfg.effective_ws_url(), "wss://custom.example/ws");
    }

    #[test]
    fn refresh_key_and_config_path_are_well_formed() {
        assert_eq!(refresh_key_for(None), "refresh_token");
        assert_eq!(refresh_key_for(Some("")), "refresh_token");
        assert_eq!(refresh_key_for(Some("  ")), "refresh_token");
        assert_eq!(refresh_key_for(Some(" 847679495 ")), "refresh_token:847679495");

        let cfg_path = AppConfig::config_path();
        assert_eq!(cfg_path.file_name().and_then(|s| s.to_str()), Some("config.json"));
    }

    #[test]
    fn place_layout_presets_switch_persist_and_reset_cleanly() {
        let mut cfg = AppConfig::default();
        cfg.set_layout_geometry_for_target(
            None,
            None,
            WindowLayoutGeometry {
                chat_offset_x: 12.0,
                chat_offset_y: 8.0,
                chat_width_delta: 20.0,
                chat_height_delta: 0.0,
                pill_offset_x: 4.0,
                pill_offset_y: 2.0,
            },
        );
        // Any unknown place uses default geometry
        assert_eq!(cfg.effective_layout_geometry(Some("999")).chat_offset_x, 12.0);
        assert_eq!(cfg.effective_layout_geometry(None).chat_offset_x, 12.0);

        // Save custom geometry for place 891852901
        cfg.set_layout_geometry_for_target(
            Some("891852901"),
            Some("Greenville RP"),
            WindowLayoutGeometry {
                chat_offset_x: 240.0,
                chat_offset_y: 110.0,
                chat_width_delta: 80.0,
                chat_height_delta: 40.0,
                pill_offset_x: 150.0,
                pill_offset_y: 0.0,
            },
        );
        assert_eq!(cfg.effective_layout_geometry(Some("891852901")).chat_offset_x, 240.0);
        // Global default and other places remain unchanged
        assert_eq!(cfg.effective_layout_geometry(Some("123456")).chat_offset_x, 12.0);
        assert_eq!(cfg.effective_layout_geometry(None).chat_offset_x, 12.0);

        // JSON round-trip preserves presets
        let json = serde_json::to_string(&cfg).unwrap();
        let reloaded: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(reloaded.effective_layout_geometry(Some("891852901")).chat_offset_x, 240.0);
        assert_eq!(
            reloaded.place_layouts.get("891852901").and_then(|p| p.place_name.as_deref()),
            Some("Greenville RP")
        );

        // Resetting place preset falls back to standard without altering default offsets
        assert!(cfg.reset_layout_target(Some("891852901")));
        assert!(!cfg.reset_layout_target(Some("891852901")));
        assert_eq!(cfg.effective_layout_geometry(Some("891852901")).chat_offset_x, 12.0);
        assert_eq!(cfg.chat_offset_x, 12.0);
    }
}
