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
mod tray;
mod ui;
mod updater;
mod win32;

use ui::ChatOverlayApp;

#[cfg(windows)]
fn show_fatal_startup_dialog(message: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let title: Vec<u16> = i18n::t("ChatOverlay — ошибка запуска", "ChatOverlay — Startup Error")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let body: Vec<u16> = message
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_fatal_startup_dialog(_message: &str) {}

fn main() -> eframe::Result<()> {
    let _log_path = logger::init_logging();
    logger::install_panic_hook();
    updater::cleanup_old_update_artifacts();
    let startup_cfg = config::AppConfig::load();
    i18n::apply_language_pref(startup_cfg.language);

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

    tracing::info!("Initializing eframe native window");
    let res = eframe::run_native(
        "ChatOverlay",
        options,
        Box::new(|cc| Ok(Box::new(ChatOverlayApp::new(cc)))),
    );
    if let Err(ref err) = res {
        let log_path = logger::flush_fatal_to_log(&format!("eframe::run_native failed: {err}"));
        let msg = format!(
            "Не удалось запустить окно ChatOverlay.\n\nПричина: {err}\n\nЛог сохранён в:\n{}",
            log_path.display()
        );
        show_fatal_startup_dialog(&msg);
    }
    res
}
