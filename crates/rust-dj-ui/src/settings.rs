use crate::i18n::{self, t};
use crate::theme::{self, Palette};
use eframe::egui::{self, Sense, Stroke, vec2};
use rust_dj_core::library::Library;

/// Look of the app. Empty strings follow the OS.
#[derive(Clone, Default, PartialEq)]
pub struct Look {
    pub theme: String,
    pub accent: String,
    pub lang: String,
}

impl Look {
    pub fn load(library: &Library) -> Self {
        Self {
            theme: library.setting("theme"),
            accent: library.setting("accent"),
            lang: library.setting("lang"),
        }
    }

    fn save(&self, library: &Library) -> rust_dj_core::Result<()> {
        library.set_setting("theme", &self.theme)?;
        library.set_setting("accent", &self.accent)?;
        library.set_setting("lang", &self.lang)
    }

    pub fn apply(&self, ctx: &egui::Context) {
        i18n::set(i18n::resolve(&self.lang));
        theme::set_accent(theme::accent_index(&self.accent));
        theme::apply_style(ctx);
        ctx.set_theme(theme::preference(&self.theme));
    }
}

fn theme_label(key: &str) -> &'static str {
    match key {
        "light" => t("Claro", "Light"),
        "dark" => t("Oscuro", "Dark"),
        _ => t("Sistema", "System"),
    }
}

/// Theme, accent and language pickers.
pub fn show(ui: &mut egui::Ui, p: &Palette, look: &mut Look, library: &Library) -> rust_dj_core::Result<()> {
    let before = look.clone();
    ui.label(t("Tema", "Theme"));
    ui.horizontal(|ui| {
        for key in theme::THEMES {
            ui.selectable_value(&mut look.theme, key.to_owned(), theme_label(key));
        }
    });
    ui.label(t("Color", "Color"));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, (name, ..)) in theme::ACCENTS.iter().enumerate() {
            let (rect, r) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
            let color = theme::accent_color(i, ui.ctx().theme());
            ui.painter().circle_filled(rect.center(), 6.0, color);
            if i == theme::accent() {
                ui.painter().circle_stroke(rect.center(), 7.5, Stroke::new(1.0, p.fg));
            }
            if r.on_hover_text(*name).clicked() {
                look.accent = (*name).to_owned();
            }
        }
    });
    ui.label(t("Idioma", "Language"));
    ui.horizontal(|ui| {
        for (key, label) in i18n::choices() {
            ui.selectable_value(&mut look.lang, key.to_owned(), label);
        }
    });
    if *look != before {
        look.apply(ui.ctx());
        look.save(library)?;
    }
    Ok(())
}
