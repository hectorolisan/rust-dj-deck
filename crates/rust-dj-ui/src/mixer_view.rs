//! Mixer between the decks, and the sampler.

use crate::deck_view::deck_color;
use crate::i18n::t;
use crate::theme::Palette;
use crate::widgets::{self, Pad};
use eframe::egui::{self, RichText, vec2};
use rust_dj_core::engine::{Command, DeckCommand as C, Remote, SAMPLES};

pub const WIDTH: f32 = 250.0;

fn channel(ui: &mut egui::Ui, p: &Palette, remote: &Remote, d: usize) {
    let state = &remote.state.decks[d];
    let color = deck_color(p, d);
    let mut knob = |label: &str, value: f32, command: &dyn Fn(f32) -> C| {
        if let Some(v) = widgets::knob(ui, p, label, value, color) {
            remote.deck(d, command(v));
        }
    };
    knob("GAIN", state.trim.get(), &C::Trim);
    for (band, label) in [(2, "HIGH"), (1, "MID"), (0, "LOW")] {
        knob(label, state.eq[band].get(), &|v| C::Eq(band, v));
    }
    knob("FILTER", state.filter.get(), &C::Filter);
}

fn strip(ui: &mut egui::Ui, p: &Palette, remote: &Remote, d: usize) {
    let state = &remote.state.decks[d];
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            if let Some(v) = widgets::fader(ui, p, "Volume", state.volume.get(), 1.0, vec2(28.0, 110.0)) {
                remote.deck(d, C::Volume(v));
            }
            widgets::meter(ui, p, state.level.get(), vec2(7.0, 110.0));
        });
        let pfl = Pad::new("PFL", p.tint("amber"), state.pfl.get()).show(ui, vec2(43.0, 22.0));
        if pfl
            .on_hover_text(t("Escuchar en los auriculares", "Listen on the headphones"))
            .clicked()
        {
            remote.deck(d, C::Pfl);
        }
    });
}

pub fn show(ui: &mut egui::Ui, p: &Palette, remote: &Remote) {
    let state = &remote.state;
    ui.horizontal(|ui| {
        ui.vertical(|ui| channel(ui, p, remote, 0));
        ui.vertical(|ui| {
            ui.set_width(130.0);
            ui.horizontal(|ui| {
                if let Some(v) = widgets::knob(ui, p, "MASTER", state.master.get() / 2.0, p.brand) {
                    remote.send(Command::Master(v * 2.0));
                }
                widgets::meter(ui, p, state.level.get(), vec2(7.0, 44.0));
                if let Some(v) = widgets::knob(ui, p, "CUE/MIX", state.cue_mix.get(), p.brand) {
                    remote.send(Command::CueMix(v));
                }
            });
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                strip(ui, p, remote, 0);
                strip(ui, p, remote, 1);
            });
        });
        ui.vertical(|ui| channel(ui, p, remote, 1));
    });
    let width = ui.available_width();
    if let Some(v) = widgets::fader(ui, p, "Crossfader", state.crossfader.get(), 0.5, vec2(width, 24.0)) {
        remote.send(Command::Crossfader(v));
    }
    let mut sharp = state.sharp_curve.get();
    let text = t("Corte rápido (scratch)", "Sharp cut (scratch)");
    if ui.checkbox(&mut sharp, RichText::new(text).small()).changed() {
        remote.send(Command::SharpCurve(sharp));
    }
}

pub enum SampleAction {
    Pick(usize),
    Clear(usize),
}

/// Row of samples: the first half goes to the pads of the left deck. `names` are empty for the free ones.
pub fn sampler(ui: &mut egui::Ui, p: &Palette, remote: &Remote, names: &[String; SAMPLES]) -> Option<SampleAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("SAMPLER").small().color(p.muted));
        let gaps = ui.spacing().item_spacing.x * (SAMPLES - 1) as f32;
        let size = vec2((ui.available_width() - gaps) / SAMPLES as f32, 24.0);
        for (i, name) in names.iter().enumerate() {
            let playing = remote.state.samples[i].get();
            let text: String = if name.is_empty() {
                "+".into()
            } else {
                // Fits the narrowest window.
                name.chars().take(12).collect()
            };
            let pad = Pad::new(&text, p.tint("teal"), playing).show(ui, size);
            if pad.clicked() {
                if name.is_empty() {
                    action = Some(SampleAction::Pick(i));
                } else {
                    remote.send(Command::PlaySample(i));
                }
            }
            if name.is_empty() {
                continue;
            }
            pad.context_menu(|ui| {
                if ui.button(t("Parar", "Stop")).clicked() {
                    remote.send(Command::StopSample(i));
                }
                if ui.button(t("Cambiar archivo", "Change file")).clicked() {
                    action = Some(SampleAction::Pick(i));
                }
                if ui.button(t("Quitar", "Remove")).clicked() {
                    action = Some(SampleAction::Clear(i));
                }
            });
        }
    });
    action
}
