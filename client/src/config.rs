use directories::ProjectDirs;
use keyring::Entry;
use serde::{Deserialize, Serialize};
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
    /// Message text size multiplier inside chat feeds (0.75..=1.35, default 1.0).
    pub chat_font_scale: f32,
    /// 0.0 = Auto-scale based on game window height; 0.70..=1.40 = manual UI scale.
    pub ui_scale: f32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            api_base: None,
            ws_url: None,
            rp_mode: true,
            rp_color: "#C2A2DA".to_string(),
            only_when_game_active: true,
            target_process_name: "RobloxPlayerBeta.exe".to_string(),
            bare_slash_hotkey: true,
            show_username: false,
            chat_font_scale: 1.0,
            ui_scale: 0.0,
        }
    }
}

impl AppConfig {
    pub fn effective_api_base(&self) -> String {
        self.api_base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(build_secrets::embedded_api_base)
    }

    pub fn effective_ws_url(&self) -> String {
        self.ws_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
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
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}

fn refresh_key_for(ext_id: Option<&str>) -> String {
    match ext_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => format!("{KEYRING_REFRESH_USER}:{id}"),
        None => KEYRING_REFRESH_USER.to_string(),
    }
}

pub fn save_session_credentials_for(ext_id: Option<&str>, username: &str, refresh_token: &str) {
    let key = refresh_key_for(ext_id);
    if let Ok(entry) = Entry::new(KEYRING_SERVICE, &key) {
        let _ = entry.set_password(refresh_token);
    }
    if ext_id.is_none() {
        if let Ok(entry) = Entry::new(KEYRING_SERVICE, KEYRING_USERNAME_KEY) {
            let _ = entry.set_password(username);
        }
    }
}

pub fn load_refresh_token_for(ext_id: Option<&str>) -> Option<(Option<String>, String)> {
    let key = refresh_key_for(ext_id);
    let token = Entry::new(KEYRING_SERVICE, &key)
        .ok()
        .and_then(|e| e.get_password().ok())
        .filter(|s| !s.is_empty())?;
    let username = if ext_id.is_none() {
        Entry::new(KEYRING_SERVICE, KEYRING_USERNAME_KEY)
            .ok()
            .and_then(|e| e.get_password().ok())
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    Some((username, token))
}

pub fn clear_session_credentials_for(ext_id: Option<&str>) {
    let key = refresh_key_for(ext_id);
    if let Ok(entry) = Entry::new(KEYRING_SERVICE, &key) {
        let _ = entry.delete_credential();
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
    if let Some(parent) = fallback_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&fallback_path, &generated);
    generated
}
