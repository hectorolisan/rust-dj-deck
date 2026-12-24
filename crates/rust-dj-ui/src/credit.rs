use crate::i18n::t;
use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, Rect, Sense, vec2};

pub const REPO: &str = "https://github.com/hectorolisan/rust-dj-deck";
const SITE: &str = "https://hectorolisan.dev/";

/// Canary flag pixel heart, 13x11 grid in a 13x12 box: (row, first col, last col).
const HEART: [(u8, u8, u8); 13] = [
    (0, 2, 4),
    (0, 8, 10),
    (1, 1, 5),
    (1, 7, 11),
    (2, 0, 12),
    (3, 0, 12),
    (4, 0, 12),
    (5, 1, 11),
    (6, 2, 10),
    (7, 3, 9),
    (8, 4, 8),
    (9, 5, 7),
    (10, 6, 6),
];

fn flag_color(col: u8) -> Color32 {
    match col {
        0..=3 => Color32::WHITE,
        4..=8 => Color32::from_rgb(0x07, 0x68, 0xa9),
        _ => Color32::from_rgb(0xff, 0xcc, 0x00),
    }
}

fn heart(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(13.0, 12.0), Sense::hover());
    // Plain mesh: tiny feathered rects fade out.
    let mut mesh = egui::Mesh::default();
    for &(row, from, to) in &HEART {
        for col in from..=to {
            let min = rect.min + vec2(f32::from(col), f32::from(row));
            mesh.add_colored_rect(Rect::from_min_size(min, vec2(1.0, 1.0)), flag_color(col));
        }
    }
    ui.painter().add(mesh);
}

pub fn show(ui: &mut egui::Ui, p: &Palette) {
    let font = theme::mono(11.0);
    let text = |s: &str| {
        egui::RichText::new(s)
            .font(font.clone())
            .color(p.muted)
            .extra_letter_spacing(1.1)
    };
    // Center by last frame's measured width: egui rows have no intrinsic centering.
    let id = ui.scope_id().with("credit-width");
    let width: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
        let start = ui.cursor().min.x;
        heart(ui);
        ui.label(text(t("Desarrollado por", "Developed by")));
        if ui.link(text("hectorolisan").underline()).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(SITE));
        }
        ui.label(text("·"));
        if ui.button(text(t("</> Código", "</> Code"))).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(REPO));
        }
        let used = ui.min_rect().right() - start;
        if (used - width).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, used));
            ui.ctx().request_repaint();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heart_is_symmetric() {
        for row in 0..=10 {
            let spans = HEART.iter().filter(|h| h.0 == row);
            let from = spans.clone().map(|h| h.1).min().unwrap();
            let to = spans.map(|h| h.2).max().unwrap();
            assert_eq!(from + to, 12, "row {row}");
        }
    }

    #[test]
    fn flag_stripes() {
        assert_eq!(flag_color(0), Color32::WHITE);
        assert_eq!(flag_color(6), Color32::from_rgb(0x07, 0x68, 0xa9));
        assert_eq!(flag_color(12), Color32::from_rgb(0xff, 0xcc, 0x00));
    }
}
