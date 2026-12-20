use crate::i18n::AppLanguage;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverlayTheme {
    #[default]
    Obsidian,
    Glass,
    Midnight,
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
            target_process_name: "RobloxPlayerBeta.exe".to_string(),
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
            dms_section_collapsed: false,
            groups_section_collapsed: false,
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

#[cfg(windows)]
pub fn set_windows_autostart(enabled: bool) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "ChatOverlay\0".encode_utf16().collect();

    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status.is_err() {
            return Err(format!("RegOpenKeyExW failed: {:?}", status));
        }

        let res = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("current_exe failed: {e}"))?;
            let cmd = format!("\"{}\"", exe.display());
            let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let byte_slice = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            let st = RegSetValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                Some(0),
                REG_SZ,
                Some(byte_slice),
            );
            if st.is_err() {
                Err(format!("RegSetValueExW failed: {:?}", st))
            } else {
                Ok(())
            }
        } else {
            let st = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            if st.is_err() && st != ERROR_FILE_NOT_FOUND {
                Err(format!("RegDeleteValueW failed: {:?}", st))
            } else {
                Ok(())
            }
        };

        let _ = RegCloseKey(hkey);
        res
    }
}

#[cfg(not(windows))]
pub fn set_windows_autostart(_enabled: bool) -> Result<(), String> {
    Ok(())
}
