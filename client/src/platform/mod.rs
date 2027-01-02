use std::path::{Path, PathBuf};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleChat,
    ShowOverlay,
    OpenSettings,
    EnterIdle,
    OpenLog,
    Quit,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TargetWindowState {
    pub running_and_visible: bool,
    pub foreground: bool,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Default)]
pub struct RobloxPaths {
    pub logs_dir: Option<PathBuf>,
    pub app_storage_path: Option<PathBuf>,
    pub extra_log_dirs: Vec<PathBuf>,
    pub extra_app_storage_paths: Vec<PathBuf>,
}

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use self::windows as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use self::macos as imp;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use self::linux as imp;

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod stub;
#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
use self::stub as imp;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[allow(dead_code)]
pub mod stub;

pub use imp::{
    apply_self_update_and_relaunch, cleanup_old_update_artifacts, default_target_process_name,
    detect_system_lang, discord_ipc_socket_paths, discover_roblox_paths, list_roblox_processes,
    open_external_url_native, platform_notice, read_machine_identifiers, redact_user_path,
    set_autostart, show_fatal_startup_dialog, uses_manual_browser_update, OverlayPlatform,
    TrayHandle,
};

pub fn manual_update_download_page_url(api_base: &str) -> String {
    let base = api_base.trim().trim_end_matches('/');
    let candidate = format!("{base}/?download=macos");
    if is_safe_external_url(&candidate) {
        candidate
    } else {
        "https://chatoverlay.online/?download=macos".to_string()
    }
}

pub fn is_safe_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    !rest.is_empty() && !rest.starts_with('/') && !rest.starts_with('\\')
}

pub fn open_log_file_with_system_viewer(path: &Path) {
    imp::open_log_file_with_system_viewer(path);
}

#[cfg(target_os = "windows")]
pub fn notify_existing_instance_if_running(open_settings: bool, wake_idle: bool) -> bool {
    imp::notify_existing_instance_if_running(open_settings, wake_idle)
}

#[cfg(not(target_os = "windows"))]
pub fn notify_existing_instance_if_running(_open_settings: bool, _wake_idle: bool) -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn is_game_process_running_standalone(target_exe: &str) -> bool {
    imp::is_game_process_running_standalone(target_exe)
}

#[cfg(not(target_os = "windows"))]
pub fn is_game_process_running_standalone(_target_exe: &str) -> bool {
    true
}

#[cfg(target_os = "windows")]
pub fn run_idle_tray_until_wake(target_exe: &str) {
    imp::run_idle_tray_until_wake(target_exe);
}

#[cfg(not(target_os = "windows"))]
pub fn run_idle_tray_until_wake(_target_exe: &str) {}

#[cfg(target_os = "windows")]
pub fn spawn_idle_handoff() {
    imp::spawn_idle_handoff();
}

#[cfg(not(target_os = "windows"))]
pub fn spawn_idle_handoff() {}

#[cfg(target_os = "windows")]
pub fn ensure_autostart_cmd_up_to_date() {
    imp::ensure_autostart_cmd_up_to_date();
}

#[cfg(not(target_os = "windows"))]
pub fn ensure_autostart_cmd_up_to_date() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_external_url_allows_only_http_https_and_rejects_control_or_traversal() {
        assert!(is_safe_external_url("https://chatoverlay.online/cabinet"));
        assert!(is_safe_external_url("http://127.0.0.1:8080/health"));
        assert!(!is_safe_external_url(""));
        assert!(!is_safe_external_url("javascript:alert(1)"));
        assert!(!is_safe_external_url("file:///etc/passwd"));
        assert!(!is_safe_external_url("https:///evil"));
        assert!(!is_safe_external_url("https://\\evil"));
        assert!(!is_safe_external_url("https://chatoverlay.online\nopen"));
        assert!(!is_safe_external_url("https://chatoverlay.online/a b"));
    }

    #[test]
    fn stub_platform_has_safe_non_crashing_defaults() {
        let mut p = stub::OverlayPlatform::mock();
        let st = p.query_target_window("");
        assert!(st.running_and_visible);
        assert_eq!(p.update_hit_test(&[], &[], 1.0, false), (false, false));
        assert!(!p.poll_open_hotkey(true, true));
        assert!(!p.poll_left_click_outside(false));
        assert!(stub::list_roblox_processes().is_empty());
        assert!(stub::platform_notice().is_none());
    }

    #[test]
    fn stub_platform_full_surface_is_safe_and_consistent() {
        let ctx = egui::Context::default();
        let mut p = stub::OverlayPlatform::new(ctx.clone(), "RobloxPlayerBeta.exe".into(), true);
        p.sync_watch_settings("Roblox", false);
        assert!(!p.is_own_window_foreground());
        assert!(p.is_target_process_running("Roblox"));
        assert!(!p.is_target_game_foreground("Roblox"));
        p.sync_lbutton_state();
        p.return_focus_to_game();
        p.force_topmost_refresh();
        p.set_overlay_visible_and_anchor(true, Some((10, 20)));
        p.set_overlay_visible_and_anchor(false, None);
        assert!(p.cursor_logical_pos(1.0).is_none());
        p.focus_overlay();

        let tray = stub::TrayHandle::spawn(ctx, p.own_hwnd_shared.clone());
        assert!(tray.try_recv().is_none());
        tray.cleanup_now();
        let tray_mock = stub::TrayHandle::mock();
        assert!(tray_mock.try_recv().is_none());

        assert_eq!(stub::read_machine_identifiers(), (None, None));
        assert_eq!(stub::detect_system_lang(), crate::i18n::Lang::Ru);
        assert!(stub::set_autostart(true).is_ok());
        assert!(stub::set_autostart(false).is_ok());
        assert_eq!(stub::default_target_process_name(), "");
        let paths = stub::discover_roblox_paths();
        assert!(paths.logs_dir.is_none());
        assert!(paths.app_storage_path.is_none());
        assert!(paths.extra_log_dirs.is_empty());
        assert!(paths.extra_app_storage_paths.is_empty());
        assert_eq!(
            stub::redact_user_path(Path::new("/tmp/roblox/test.log")),
            "/tmp/roblox/test.log"
        );
        assert!(stub::discord_ipc_socket_paths().is_empty());
        stub::cleanup_old_update_artifacts();
        assert!(!stub::uses_manual_browser_update());
        assert!(stub::apply_self_update_and_relaunch(b"bytes").is_err());
        assert_eq!(
            manual_update_download_page_url("https://chatoverlay.online/"),
            "https://chatoverlay.online/?download=macos"
        );
        assert_eq!(
            manual_update_download_page_url("invalid-url"),
            "https://chatoverlay.online/?download=macos"
        );
    }

    #[test]
    fn platform_ipc_socket_paths_and_roblox_discovery_are_well_formed() {
        let ipc_paths = discord_ipc_socket_paths();
        #[cfg(windows)]
        {
            assert_eq!(ipc_paths.len(), 10);
            assert_eq!(ipc_paths[0], PathBuf::from(r"\\.\pipe\discord-ipc-0"));
            assert_eq!(ipc_paths[9], PathBuf::from(r"\\.\pipe\discord-ipc-9"));
            assert!(default_target_process_name().contains("RobloxPlayerBeta.exe"));
        }
        #[cfg(not(windows))]
        {
            assert!(!ipc_paths.is_empty());
        }

        let unredacted = PathBuf::from(r"Z:\nonexistent\ChatOverlay\sample.log");
        assert_eq!(
            redact_user_path(&unredacted),
            unredacted.display().to_string()
        );
    }
}
