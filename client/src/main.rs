#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod emoji;
mod game_adapter;
mod hwid;
mod logger;
mod net;
mod tray;
mod ui;
mod updater;
mod win32;

use ui::ChatOverlayApp;

fn main() -> eframe::Result<()> {
    let _log_path = logger::init_logging();
    updater::cleanup_old_update_artifacts();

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

    eframe::run_native(
        "ChatOverlay",
        options,
        Box::new(|cc| Ok(Box::new(ChatOverlayApp::new(cc)))),
    )
}
