#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod credit;
mod i18n;
mod settings;
mod theme;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust DJ Deck")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([1000.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native("rust-dj-deck", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
