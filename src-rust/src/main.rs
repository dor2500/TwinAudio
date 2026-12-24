#![windows_subsystem = "windows"]

mod app;
mod audio_devices;
mod audio_mirror;
mod eq;
mod models;
mod policy_config;
mod settings;
mod tray;
mod updater;
mod virtual_output;

use eframe::egui;

fn load_app_icon() -> Option<egui::IconData> {
    let ico_bytes = include_bytes!("../../src/TwinAudio/Assets/TwinAudio.ico");
    let img = image::load_from_memory(ico_bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    if !tray::claim_single_instance() {
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1040.0, 780.0])
        .with_min_inner_size([860.0, 650.0]);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "TwinAudio — Multi-Device USB & Bluetooth Audio",
        options,
        Box::new(|cc| Ok(Box::new(app::AppShell::new(cc)))),
    )
}
