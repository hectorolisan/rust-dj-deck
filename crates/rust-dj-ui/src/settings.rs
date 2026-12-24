//! Pieces of the settings panel.

use crate::theme::{self, Palette};
use crate::widgets;
use eframe::egui::{self, Align, Frame, Layout, Margin, RichText, Sense, Stroke, vec2};
use rust_dj_core::deck::{Curve, MAX_MOTOR};
use rust_dj_core::engine::{DeckCommand, Remote};

pub const WIDTH: f32 = 380.0;
/// Width of the controls, on the right of their names.
const CONTROL: f32 = 224.0;
/// Names of devices are long.
const DEVICE: f32 = 270.0;
const ROW: f32 = 30.0;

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
            add(ui);
        });
    ui.add_space(10.0);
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
        let name = if name.is_empty() { "System default" } else { name };
        RichText::new(name.to_owned()).size(12.0)
    };
    let mut chosen = None;
    row(ui, "Device", |ui| {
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

/// Slider for the seconds of the platter, in steps of 50 ms.
fn seconds(ui: &mut egui::Ui, p: &Palette, name: &str, value: &mut f32) {
    row(ui, name, |ui| {
        const TEXT: f32 = 48.0;
        let text = if *value == 0.0 {
            "Off".into()
        } else {
            format!("{value:.2} s")
        };
        let (rect, _) = ui.allocate_exact_size(vec2(TEXT, ROW), Sense::hover());
        ui.painter().text(
            rect.right_center(),
            egui::Align2::RIGHT_CENTER,
            text,
            theme::mono(11.0),
            if *value == 0.0 { p.muted } else { p.fg },
        );
        let size = vec2(CONTROL - TEXT - ui.spacing().item_spacing.x, 18.0);
        if let Some(v) = widgets::fader(ui, p, name, *value / MAX_MOTOR, 0.0, size) {
            *value = (v * MAX_MOTOR * 20.0).round() / 20.0;
        }
    });
}

/// Vinyl brake and spin-up, one deck at a time.
pub fn motor(ui: &mut egui::Ui, p: &Palette, remote: &Remote) {
    let id = ui.scope_id().with("motor-deck");
    let mut deck = ui.data(|d| d.get_temp(id)).unwrap_or(0_usize);
    choice(ui, p, "Deck", &[(0, "1"), (1, "2")], &mut deck);
    ui.data_mut(|d| d.insert_temp(id, deck));
    let old = remote.state.decks[deck].motor();
    let mut new = old;
    seconds(ui, p, "Slow down on stop", &mut new.brake);
    seconds(ui, p, "Speed up on play", &mut new.spin_up);
    let curves = [
        (Curve::Linear, "Linear"),
        (Curve::Exponential, "Exponential"),
        (Curve::Turntable, "Turntable"),
    ];
    choice(ui, p, "Curve", &curves, &mut new.curve);
    if new != old {
        remote.deck(deck, DeckCommand::Motor(new));
    }
}
