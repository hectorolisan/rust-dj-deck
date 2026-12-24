use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle, Theme, ThemePreference};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Design tokens, same values as hectorolisan's web projects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub bg: Color32,
    pub card: Color32,
    pub border: Color32,
    pub fg: Color32,
    pub muted: Color32,
    pub brand: Color32,
    pub dark: bool,
}

impl Palette {
    #[allow(dead_code)]
    /// Named color of `ACCENTS`, for things that keep their own color (stems, hot cues, waveform).
    pub fn tint(&self, name: &str) -> Color32 {
        let theme = if self.dark { Theme::Dark } else { Theme::Light };
        accent_color(accent_index(name), theme)
    }
}

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x00, 0x00, 0x00),
    card: Color32::from_rgb(0x11, 0x11, 0x11),
    border: Color32::from_rgb(0x22, 0x22, 0x22),
    fg: Color32::from_rgb(0xed, 0xed, 0xef),
    muted: Color32::from_rgb(0xa1, 0xa1, 0xaa),
    brand: Color32::from_rgb(0xaa, 0xb3, 0xc6),
    dark: true,
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xff, 0xff, 0xff),
    card: Color32::from_rgb(0xf4, 0xf4, 0xf5),
    border: Color32::from_rgb(0xe4, 0xe4, 0xe7),
    fg: Color32::from_rgb(0x18, 0x18, 0x1b),
    muted: Color32::from_rgb(0x52, 0x52, 0x5b),
    brand: Color32::from_rgb(0x33, 0x3b, 0x4b),
    dark: false,
};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Accent colors from clock-pwa-web: (name, light, dark). Tailwind 600/700 on light, 400 on dark.
pub const ACCENTS: [(&str, Color32, Color32); 17] = [
    ("default", rgb(0x33, 0x3b, 0x4b), rgb(0xaa, 0xb3, 0xc6)),
    ("red", rgb(0xe7, 0x00, 0x0b), rgb(0xff, 0x64, 0x67)),
    ("orange", rgb(0xca, 0x35, 0x00), rgb(0xff, 0x89, 0x04)),
    ("amber", rgb(0xbb, 0x4d, 0x00), rgb(0xff, 0xb9, 0x00)),
    ("yellow", rgb(0xa6, 0x5f, 0x00), rgb(0xfd, 0xc7, 0x00)),
    ("lime", rgb(0x49, 0x7d, 0x00), rgb(0x9a, 0xe6, 0x00)),
    ("green", rgb(0x00, 0x82, 0x36), rgb(0x05, 0xdf, 0x72)),
    ("emerald", rgb(0x00, 0x99, 0x66), rgb(0x00, 0xd4, 0x92)),
    ("teal", rgb(0x00, 0x96, 0x89), rgb(0x00, 0xd5, 0xbe)),
    ("cyan", rgb(0x00, 0x92, 0xb8), rgb(0x00, 0xd3, 0xf2)),
    ("sky", rgb(0x00, 0x84, 0xd1), rgb(0x00, 0xbc, 0xff)),
    ("indigo", rgb(0x4f, 0x39, 0xf6), rgb(0x7c, 0x86, 0xff)),
    ("violet", rgb(0x7f, 0x22, 0xfe), rgb(0xa6, 0x84, 0xff)),
    ("purple", rgb(0x98, 0x10, 0xfa), rgb(0xc2, 0x7a, 0xff)),
    ("fuchsia", rgb(0xc8, 0x00, 0xde), rgb(0xed, 0x6a, 0xff)),
    ("pink", rgb(0xe6, 0x00, 0x76), rgb(0xfb, 0x64, 0xb6)),
    ("rose", rgb(0xec, 0x00, 0x3f), rgb(0xff, 0x63, 0x7e)),
];

static ACCENT: AtomicUsize = AtomicUsize::new(0);

pub fn accent_index(name: &str) -> usize {
    ACCENTS.iter().position(|a| a.0 == name).unwrap_or(0)
}

pub fn accent() -> usize {
    ACCENT.load(Ordering::Relaxed)
}

pub fn set_accent(index: usize) {
    ACCENT.store(index.min(ACCENTS.len() - 1), Ordering::Relaxed);
}

pub fn accent_color(index: usize, theme: Theme) -> Color32 {
    let (_, light, dark) = ACCENTS[index.min(ACCENTS.len() - 1)];
    if theme == Theme::Dark { dark } else { light }
}

pub fn palette(theme: Theme) -> Palette {
    let base = match theme {
        Theme::Dark => DARK,
        Theme::Light => LIGHT,
    };
    Palette {
        brand: accent_color(accent(), theme),
        ..base
    }
}

pub const THEMES: [&str; 3] = ["", "light", "dark"];

pub fn preference(choice: &str) -> ThemePreference {
    match choice {
        "light" => ThemePreference::Light,
        "dark" => ThemePreference::Dark,
        _ => ThemePreference::System,
    }
}

pub fn pixel() -> FontFamily {
    FontFamily::Name("pixel".into())
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let data = [
        ("geist", &include_bytes!("../assets/fonts/Geist-Regular.ttf")[..]),
        (
            "geist-mono",
            &include_bytes!("../assets/fonts/GeistMono-Regular.ttf")[..],
        ),
        (
            "geist-pixel",
            &include_bytes!("../assets/fonts/GeistPixel-Square.ttf")[..],
        ),
    ];
    for (name, bytes) in data {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    // Keep egui defaults as fallback for icons/emoji.
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "geist".into());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "geist-mono".into());
    let fallback = fonts.families[&FontFamily::Monospace].clone();
    fonts
        .families
        .insert(pixel(), [vec!["geist-pixel".into()], fallback].concat());
    ctx.set_fonts(fonts);
    apply_style(ctx);
    ctx.set_theme(ThemePreference::System);
}

/// Per-theme style from the current palette; call again after the accent changes.
pub fn apply_style(ctx: &egui::Context) {
    for theme in [Theme::Dark, Theme::Light] {
        let p = palette(theme);
        ctx.style_mut_of(theme, |style| {
            style.text_styles.insert(TextStyle::Body, FontId::proportional(13.0));
            style.text_styles.insert(TextStyle::Button, FontId::proportional(12.0));
            style.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
            style.text_styles.insert(TextStyle::Monospace, mono(12.0));
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(10.0, 4.0);
            // Selected text would take the clicks of the card under it, and there is no keyboard focus to copy it.
            style.interaction.selectable_labels = false;
            let v = &mut style.visuals;
            v.override_text_color = Some(p.fg);
            v.panel_fill = p.bg;
            v.window_fill = p.bg;
            v.extreme_bg_color = p.card;
            v.faint_bg_color = p.card;
            v.hyperlink_color = p.fg;
            v.selection.bg_fill = p.brand.linear_multiply(0.22);
            v.selection.stroke = egui::Stroke::new(1.0, p.brand);
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
                w.corner_radius = 8.into();
            }
            v.widgets.inactive.weak_bg_fill = p.card;
            v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, p.border);
            v.widgets.hovered.weak_bg_fill = p.border;
            v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, p.brand.linear_multiply(0.6));
            v.widgets.active.weak_bg_fill = p.border;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_follow_theme() {
        set_accent(0);
        assert_eq!(palette(Theme::Dark), DARK);
        assert_eq!(palette(Theme::Light), LIGHT);
        assert_ne!(DARK.fg, LIGHT.fg);
    }

    #[test]
    fn accents_lookup() {
        assert_eq!(accent_index("teal"), 8);
        assert_eq!(accent_index("nope"), 0);
        assert_eq!(accent_color(8, Theme::Dark), rgb(0x00, 0xd5, 0xbe));
        assert_eq!(DARK.tint("teal"), accent_color(8, Theme::Dark));
        assert_eq!(accent_color(99, Theme::Light), ACCENTS[16].1);
    }

    #[test]
    fn theme_choice_maps_to_preference() {
        assert_eq!(preference("dark"), ThemePreference::Dark);
        assert_eq!(preference("light"), ThemePreference::Light);
        assert_eq!(preference(""), ThemePreference::System);
    }
}
