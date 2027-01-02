#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod blur;
mod config;
mod discord_rpc;
mod emoji;
mod game_adapter;
mod hwid;
mod i18n;
mod logger;
mod net;
mod platform;
mod ui;
mod updater;

use ui::ChatOverlayApp;

#[derive(Default)]
struct LaunchFlags {
    idle: bool,
    overlay: bool,
    autostart: bool,
    open_settings: bool,
    handoff: bool,
}

impl LaunchFlags {
    fn parse() -> Self {
        let mut flags = Self::default();
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--idle" | "--sleep" => flags.idle = true,
                "--overlay" | "--wake" => flags.overlay = true,
                "--autostart" => flags.autostart = true,
                "--open-settings" => flags.open_settings = true,
                "--handoff" => flags.handoff = true,
                _ => {}
            }
        }
        flags
    }
}

fn main() -> eframe::Result<()> {
    let flags = LaunchFlags::parse();
    let e2e_mode = std::env::var_os("CHATOVERLAY_E2E_DIR").is_some();

    if !e2e_mode && !flags.handoff {
        let wake_idle = !flags.idle;
        if platform::notify_existing_instance_if_running(flags.open_settings, wake_idle) {
            return Ok(());
        }
    }

    let _log_path = logger::init_logging();
    logger::install_panic_hook();
    updater::cleanup_old_update_artifacts();
    let startup_cfg = config::AppConfig::load();
    i18n::apply_language_pref(startup_cfg.language);
    if !e2e_mode && startup_cfg.autostart_windows {
        platform::ensure_autostart_cmd_up_to_date();
    }

    let can_start_idle = !e2e_mode
        && !flags.overlay
        && !flags.open_settings
        && (flags.idle
            || (flags.autostart
                && startup_cfg.only_when_game_active
                && !startup_cfg.target_process_name.trim().is_empty()
                && !platform::is_game_process_running_standalone(
                    &startup_cfg.target_process_name,
                )));

    if can_start_idle {
        tracing::info!(
            autostart = flags.autostart,
            forced = flags.idle,
            "Starting ChatOverlay in lightweight idle tray mode"
        );
        platform::run_idle_tray_until_wake(&startup_cfg.target_process_name);
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ChatOverlay")
        .with_transparent(true)
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_position([8.0, 8.0])
        .with_inner_size([490.0, 545.0]);

    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/logo/icon-192.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let open_settings = flags.open_settings;
    tracing::info!(
        open_settings,
        handoff = flags.handoff,
        "Initializing eframe native window"
    );
    let res = eframe::run_native(
        "ChatOverlay",
        options,
        Box::new(move |cc| Ok(Box::new(ChatOverlayApp::new(cc, open_settings)))),
    );
    if let Err(ref err) = res {
        let log_path = logger::flush_fatal_to_log(&format!("eframe::run_native failed: {err}"));
        let msg = format!(
            "Не удалось запустить окно ChatOverlay.\n\nПричина: {err}\n\nЛог сохранён в:\n{}",
            log_path.display()
        );
        platform::show_fatal_startup_dialog(&msg);
    }
    res
}
