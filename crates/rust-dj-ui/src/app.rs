use crate::i18n::t;
use crate::{credit, settings, theme};
use eframe::egui;

pub struct App {
    look: settings::Look,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        let look = settings::Look::default();
        look.apply(&cc.egui_ctx);
        Self { look }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let p = theme::palette(ui.ctx().theme());
        egui::Panel::top("header").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Rust DJ Deck").font(egui::FontId::new(16.0, theme::pixel())));
                ui.menu_button(t("Ajustes", "Settings"), |ui| settings::show(ui, &p, &mut self.look));
            });
        });
        egui::Panel::bottom("credit").show(ui, |ui| credit::show(ui, &p));
        egui::CentralPanel::default().show(ui, |_| {});
    }
}
