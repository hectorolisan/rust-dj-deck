#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod credit;
mod deck_view;
mod files;
mod i18n;
mod library_view;
mod mapping_view;
mod mixer_view;
mod plays;
mod settings;
mod theme;
mod video_view;
mod wave;
mod wave_gl;
mod widgets;

use eframe::egui;

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("the icon is a PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust DJ Deck")
            .with_icon(icon)
            .with_inner_size([1360.0, 900.0])
            .with_min_inner_size([1100.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native("rust-dj-deck", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)?))))
}
