#![allow(dead_code)]

use super::{RobloxPaths, TargetWindowState, TrayAction};
use crate::i18n::Lang;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicIsize;
use std::sync::Arc;

pub struct OverlayPlatform {
    pub own_hwnd_shared: Arc<AtomicIsize>,
}

impl OverlayPlatform {
    pub fn new(_ctx: egui::Context, _target_exe: String, _only_when_game_active: bool) -> Self {
        Self {
            own_hwnd_shared: Arc::new(AtomicIsize::new(0)),
        }
    }

    pub fn attach_creation_context(&mut self, _cc: &eframe::CreationContext<'_>) {}

    pub fn mock() -> Self {
        Self {
            own_hwnd_shared: Arc::new(AtomicIsize::new(0)),
        }
    }

    pub fn sync_watch_settings(&self, _target_exe: &str, _only_when_game_active: bool) {}

    pub fn query_target_window(&mut self, _target_exe: &str) -> TargetWindowState {
        TargetWindowState {
            running_and_visible: true,
            foreground: true,
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        }
    }

    pub fn is_own_window_foreground(&self) -> bool {
        false
    }

    pub fn is_target_process_running(&self, _target_exe: &str) -> bool {
        true
    }

    pub fn is_target_game_foreground(&self, _target_exe: &str) -> bool {
        false
    }

    pub fn sync_lbutton_state(&mut self) {}

    pub fn poll_left_click_outside(&mut self, _pointer_over_ui: bool) -> bool {
        false
    }

    pub fn return_focus_to_game(&mut self) {}

    pub fn force_topmost_refresh(&mut self) {}

    pub fn set_overlay_visible_and_anchor(&mut self, _visible: bool, _anchor_xy: Option<(i32, i32)>) {}

    pub fn cursor_logical_pos(&self, _pixels_per_point: f32) -> Option<egui::Pos2> {
        None
    }

    pub fn update_hit_test(
        &mut self,
        _click_rects: &[egui::Rect],
        _hover_rects: &[egui::Rect],
        _pixels_per_point: f32,
        _allow_keyboard_focus: bool,
    ) -> (bool, bool) {
        (false, false)
    }

    pub fn focus_overlay(&mut self) {}

    pub fn poll_open_hotkey(&mut self, _allow_bare_slash: bool, _game_is_fg: bool) -> bool {
        false
    }
}

pub struct TrayHandle;

impl TrayHandle {
    pub fn spawn(_ctx: egui::Context, _own_overlay_hwnd: Arc<AtomicIsize>) -> Self {
        Self
    }

    pub fn try_recv(&self) -> Option<TrayAction> {
        None
    }

    pub fn cleanup_now(&self) {}

    pub fn mock() -> Self {
        Self
    }
}

pub fn list_roblox_processes() -> Vec<(u32, String)> {
    Vec::new()
}

pub fn read_machine_identifiers() -> (Option<String>, Option<String>) {
    (None, None)
}

pub fn detect_system_lang() -> Lang {
    Lang::Ru
}

pub fn set_autostart(_enabled: bool) -> Result<(), String> {
    Ok(())
}

pub fn open_external_url_native(_url: &str) {}

pub fn open_log_file_with_system_viewer(_path: &Path) {}

pub fn show_fatal_startup_dialog(_message: &str) {}

pub fn default_target_process_name() -> &'static str {
    ""
}

pub fn discover_roblox_paths() -> RobloxPaths {
    RobloxPaths::default()
}

pub fn redact_user_path(path: &Path) -> String {
    path.display().to_string()
}

pub fn discord_ipc_socket_paths() -> Vec<PathBuf> {
    Vec::new()
}

pub fn cleanup_old_update_artifacts() {}

pub fn apply_self_update_and_relaunch(_new_bytes: &[u8]) -> Result<(), String> {
    Err("Self-update is not supported on this platform".to_string())
}

pub fn uses_manual_browser_update() -> bool {
    false
}

pub fn platform_notice() -> Option<&'static str> {
    None
}
