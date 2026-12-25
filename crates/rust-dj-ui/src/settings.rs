//! Pieces of the settings panel.

use crate::i18n::t;
use crate::library_view::{COLUMNS, Sort};
use crate::theme::{self, Palette};
use crate::wave::View;
use crate::widgets;
use eframe::egui::{self, Align, Frame, Layout, Margin, RichText, Sense, Stroke, vec2};
use rust_dj_core::controller::Bank;
use rust_dj_core::deck::{Curve, MAX_MOTOR};
use rust_dj_core::engine::{Command, Crossfade, DeckCommand, Remote};

pub const WIDTH: f32 = 380.0;
/// Width of the controls, on the right of their names.
const CONTROL: f32 = 224.0;
/// Names of devices are long.
const DEVICE: f32 = 270.0;
const ROW: f32 = 28.0;

/// Titled card. The hint says what it is for.
pub fn section(ui: &mut egui::Ui, p: &Palette, title: &str, hint: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(12.0).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(hint).size(11.0).color(p.muted));
        });
    });
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            // Two sections may have a control with the same name.
            ui.push_id(title, add);
        });
    ui.add_space(8.0);
}

fn row(ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    let size = vec2(ui.available_width(), ROW);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        ui.label(RichText::new(name).size(12.0));
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
}

/// One choice out of a few.
pub fn choice<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, name: &str, options: &[(T, &str)], value: &mut T) {
    row(ui, name, |ui| {
        widgets::segments(ui, p, name, options, value, CONTROL);
    });
}

/// Selector of the audio output, empty for the one of the system. Returns the new one.
pub fn output(ui: &mut egui::Ui, p: &Palette, device: &str, devices: &[String]) -> Option<String> {
    let text = |name: &str| {
        let name = if name.is_empty() {
            t("System default", "La del sistema")
        } else {
            name
        };
        RichText::new(name.to_owned()).size(12.0)
    };
    let mut chosen = None;
    row(ui, t("Device", "Dispositivo"), |ui| {
        // Menus draw their buttons without a frame.
        ui.spacing_mut().button_padding = vec2(10.0, 4.0);
        let widgets = &mut ui.visuals_mut().widgets;
        for (look, fill) in [
            (&mut widgets.inactive, 0.07),
            (&mut widgets.hovered, 0.12),
            (&mut widgets.open, 0.12),
        ] {
            look.weak_bg_fill = p.fg.gamma_multiply(fill);
            look.bg_stroke = Stroke::new(1.0, p.border);
            look.corner_radius = 7.into();
        }
        egui::ComboBox::from_id_salt("output")
            .width(DEVICE)
            .truncate()
            .selected_text(text(device))
            .show_ui(ui, |ui| {
                for name in std::iter::once("").chain(devices.iter().map(String::as_str)) {
                    if ui.selectable_label(device == name, text(name)).clicked() && device != name {
                        chosen = Some(name.to_owned());
                    }
                }
            });
    });
    chosen
}

/// Checkboxes side by side, each with its name.
pub fn checks<const N: usize>(ui: &mut egui::Ui, options: [(&str, &mut bool); N]) {
    ui.horizontal(|ui| {
        ui.set_height(ROW);
        ui.spacing_mut().item_spacing.x = 20.0;
        for (name, on) in options {
            ui.checkbox(on, RichText::new(name).size(12.0));
        }
    });
}

const MODES: usize = Bank::ALL.len() - 1;
/// Where each mode is in the saved text: new ones go at the end, or the saved ones would move.
const MODE_PLACES: [usize; MODES] = [12, 3, 4, 13, 5, 6];

/// First of the columns in the saved text.
const COLUMN_PLACE: usize = 14;

/// What the decks and the library show, and what can be chosen in them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub pads: bool,
    pub loops: bool,
    pub quantize: bool,
    pub slip: bool,
    /// Modes of the pads, after the first hot cues.
    pub modes: [bool; MODES],
    pub views: [bool; 4],
    pub columns: [bool; COLUMNS.len()],
}

impl Default for Shown {
    fn default() -> Self {
        Self::parse("")
    }
}

impl Shown {
    /// The pads, the loops, the horizontal waveforms and the columns: the rest is for who turns it on.
    const START: &str = "110000010000001111111";

    pub fn parse(text: &str) -> Self {
        let on = |i: usize| text.as_bytes().get(i).or(Self::START.as_bytes().get(i)) == Some(&b'1');
        let mut shown = Self {
            pads: on(0),
            loops: on(1),
            quantize: on(2),
            slip: on(11),
            modes: MODE_PLACES.map(on),
            views: std::array::from_fn(|i| on(7 + i)),
            columns: std::array::from_fn(|i| on(COLUMN_PLACE + i)),
        };
        // There is always a view.
        shown.views[0] |= shown.views == [false; 4];
        shown
    }

    pub fn text(&self) -> String {
        let mut all = [false; Self::START.len()];
        all[..3].copy_from_slice(&[self.pads, self.loops, self.quantize]);
        all[7..11].copy_from_slice(&self.views);
        all[11] = self.slip;
        all[COLUMN_PLACE..].copy_from_slice(&self.columns);
        for (place, on) in MODE_PLACES.into_iter().zip(self.modes) {
            all[place] = on;
        }
        all.map(|on| if on { '1' } else { '0' }).iter().collect()
    }
}

/// Names that are turned on and off, one by one.
fn toggles(ui: &mut egui::Ui, p: &Palette, name: &str, options: Vec<(&str, &mut bool)>) {
    row(ui, name, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding = vec2(6.0, 3.0);
        // From the right.
        for (text, on) in options.into_iter().rev() {
            let (fill, ink) = if *on { (0.16, p.fg) } else { (0.0, p.muted) };
            let button = egui::Button::new(RichText::new(text).size(11.0).color(ink))
                .fill(p.fg.gamma_multiply(fill))
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(6);
            let button = ui.add(button);
            let now = *on;
            button.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, now, text));
            if button.clicked() {
                *on = !*on;
            }
        }
    });
}

pub fn shown(ui: &mut egui::Ui, p: &Palette, shown: &mut Shown) {
    let quantize = ("Quantize", &mut shown.quantize);
    let slip = ("Slip", &mut shown.slip);
    let rows = vec![("Pads", &mut shown.pads), ("Loop", &mut shown.loops), quantize, slip];
    toggles(ui, p, "Decks", rows);
    let names = ["Cues 5-8", t("Jump", "Saltos"), "Slicer", "Roll", "Loops", "Flip"];
    let modes = names.into_iter().zip(&mut shown.modes).collect();
    toggles(ui, p, t("Pad modes", "Modos"), modes);
    let old = shown.views;
    let views = View::ALL.map(View::name).into_iter().zip(&mut shown.views);
    toggles(ui, p, t("Waveforms", "Ondas"), views.collect());
    // The last one stays.
    if shown.views == [false; 4] {
        shown.views = old;
    }
    let columns = COLUMNS.map(Sort::name).into_iter().zip(&mut shown.columns);
    toggles(ui, p, t("Columns", "Columnas"), columns.collect());
}

/// Slider from 0 to 1 with its value in words. Returns the new one.
fn slider(ui: &mut egui::Ui, p: &Palette, name: &str, text: &str, value: f32, home: f32) -> Option<f32> {
    let mut moved = None;
    row(ui, name, |ui| {
        const TEXT: f32 = 48.0;
        let (rect, _) = ui.allocate_exact_size(vec2(TEXT, ROW), Sense::hover());
        ui.painter().text(
            rect.right_center(),
            egui::Align2::RIGHT_CENTER,
            text,
            theme::mono(11.0),
            if value == 0.0 { p.muted } else { p.fg },
        );
        let size = vec2(CONTROL - TEXT - ui.spacing().item_spacing.x, 18.0);
        moved = widgets::fader(ui, p, name, value, home, size, 0);
    });
    moved
}

/// Seconds of the platter, in steps of 50 ms.
fn seconds(ui: &mut egui::Ui, p: &Palette, name: &str, value: &mut f32) {
    let text = if *value == 0.0 {
        t("Off", "No").into()
    } else {
        format!("{value:.2} s")
    };
    if let Some(v) = slider(ui, p, name, &text, *value / MAX_MOTOR, 0.0) {
        *value = (v * MAX_MOTOR * 20.0).round() / 20.0;
    }
}

pub fn crossfader(ui: &mut egui::Ui, p: &Palette, remote: &Remote) {
    let old = remote.state.crossfade();
    let mut new = old;
    choice(
        ui,
        p,
        t("Curve", "Curva"),
        &[(false, t("Linear", "Lineal")), (true, t("Power", "Potencia"))],
        &mut new.power,
    );
    let text = match (old.speed * 100.0).round() as u32 {
        0 => t("Smooth", "Suave").into(),
        100 => t("Sharp", "Brusca").into(),
        percent => format!("{percent} %"),
    };
    if let Some(v) = slider(
        ui,
        p,
        t("Transition", "Transición"),
        &text,
        old.speed,
        Crossfade::default().speed,
    ) {
        new.speed = (v * 20.0).round() / 20.0;
    }
    checks(
        ui,
        [
            (t("Reverse", "Invertir"), &mut new.reverse),
            (t("Disable", "Desactivar"), &mut new.off),
        ],
    );
    if new != old {
        remote.send(Command::Crossfade(new));
    }
}

/// Crossfader settings in one line of text.
pub fn crossfade_text(c: &Crossfade) -> String {
    format!("{} {} {} {}", c.power, c.speed, c.reverse, c.off)
}

pub fn parse_crossfade(text: &str) -> Option<Crossfade> {
    let parts: Vec<_> = text.split(' ').collect();
    let [power, speed, reverse, off] = parts[..] else {
        return None;
    };
    Some(Crossfade {
        power: power.parse().ok()?,
        speed: speed.parse().ok()?,
        reverse: reverse.parse().ok()?,
        off: off.parse().ok()?,
    })
}

/// Vinyl brake and spin-up, one deck at a time.
pub fn motor(ui: &mut egui::Ui, p: &Palette, remote: &Remote) {
    let id = ui.scope_id().with("motor-deck");
    let mut deck = ui.data(|d| d.get_temp(id)).unwrap_or(0_usize);
    choice(ui, p, "Deck", &[(0, "1"), (1, "2")], &mut deck);
    ui.data_mut(|d| d.insert_temp(id, deck));
    let old = remote.state.decks[deck].motor();
    let mut new = old;
    seconds(ui, p, t("Slow down on stop", "Frenada al parar"), &mut new.brake);
    seconds(ui, p, t("Speed up on play", "Arranque al sonar"), &mut new.spin_up);
    let curves = [
        (Curve::Linear, t("Linear", "Lineal")),
        (Curve::Exponential, t("Exponential", "Exponencial")),
        (Curve::Turntable, t("Turntable", "Plato")),
    ];
    choice(ui, p, t("Curve", "Curva"), &curves, &mut new.curve);
    if new != old {
        remote.deck(deck, DeckCommand::Motor(new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_shown_round_trips() {
        let mut shown = Shown::default();
        assert!(shown.pads && shown.loops && !shown.quantize && shown.modes == [false; MODES]);
        assert_eq!(shown.views, [true, false, false, false]);
        shown.loops = false;
        shown.slip = true;
        shown.modes[2] = true;
        shown.views = [false, false, true, false];
        shown.columns[2] = false;
        assert_eq!(Shown::parse(&shown.text()), shown);
        assert_eq!(Shown::parse("11111110000").views, [true, false, false, false]);
        // Saved before the last modes were there.
        assert_eq!(
            Shown::parse("11011010100").modes,
            [false, true, true, false, false, true]
        );
        // Saved before the columns were there.
        assert_eq!(Shown::parse("11111111000111").columns, [true; COLUMNS.len()]);
    }

    #[test]
    fn crossfader_settings_round_trip() {
        let fade = Crossfade {
            power: true,
            speed: 0.35,
            reverse: false,
            off: true,
        };
        assert_eq!(parse_crossfade(&crossfade_text(&fade)), Some(fade));
        assert_eq!(parse_crossfade(""), None);
    }
}
