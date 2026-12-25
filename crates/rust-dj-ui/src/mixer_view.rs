//! Mixer between the decks, and the sampler.

use crate::deck_view::{GAP, HEIGHT, deck_color};
use crate::i18n::t;
use crate::theme::Palette;
use crate::widgets::{self, Pad};
use eframe::egui::{self, Align, Align2, FontId, Layout, Rect, Sense, Vec2, pos2, vec2};
use rust_dj_core::controller::{PadMode, Panel};
use rust_dj_core::engine::{Command, DECKS, DeckCommand as C, Remote, SAMPLES};

pub const WIDTH: f32 = 250.0;
/// From one row of knobs to the next, and from the last one to the crossfader.
const ROW: f32 = (HEIGHT - CROSSFADER - GAP) / 4.0;
const CROSSFADER: f32 = 24.0;
const KNOB: Vec2 = vec2(44.0, 46.0);

/// Four columns: knobs, fader, fader and knobs. The meters go in the middle.
fn cell(area: Rect, column: usize, row: usize) -> Rect {
    let width = area.width() / 4.0;
    let center = area.left_top() + vec2(width * (column as f32 + 0.5), ROW * row as f32 + KNOB.y / 2.0);
    Rect::from_center_size(center, KNOB)
}

fn channel(ui: &mut egui::Ui, p: &Palette, remote: &Remote, d: usize, area: Rect) {
    let layout = Layout::top_down(Align::Center);
    let state = &remote.state.decks[d];
    let color = deck_color(p, d);
    // The right one is the mirror of the left one.
    let (knobs, fader) = if d == 0 { (0, 1) } else { (3, 2) };
    let mut knob = |row: usize, label: &str, value: f32, command: &dyn Fn(f32) -> C| {
        let turned = widgets::at(ui, cell(area, knobs, row), layout, |ui| {
            widgets::knob(ui, p, label, value, 0.5, color)
        });
        if let Some(v) = turned {
            remote.deck(d, command(v));
        }
    };
    knob(0, "GAIN", state.trim.get(), &C::Trim);
    for (row, band, label) in [(1, 1, "HIGH"), (2, 0, "LOW")] {
        knob(row, label, state.eq[band].get(), &|v| C::Eq(band, v));
    }
    knob(3, "FILTER", state.filter.get(), &C::Filter);

    let size = vec2(28.0, ROW * 2.0 - GAP);
    let place = Rect::from_min_size(cell(area, fader, 1).center_top() - vec2(size.x / 2.0, 0.0), size);
    let moved = widgets::at(ui, place, layout, |ui| {
        widgets::fader(ui, p, t("Volume", "Volumen"), state.volume.get(), 1.0, size, 10)
    });
    if let Some(v) = moved {
        remote.deck(d, C::Volume(v));
    }
    let place = Rect::from_center_size(cell(area, fader, 3).center(), vec2(52.0, 24.0));
    let pfl = widgets::at(ui, place, layout, |ui| {
        let (color, on) = (p.tint("amber"), state.pfl.get());
        let pad = Pad::new("", color, on).show(ui, place.size());
        let label = t("Headphones", "Auriculares");
        pad.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, label));
        widgets::headphones(ui, place.center(), if on { widgets::contrast(color) } else { p.fg });
        pad
    });
    if pfl
        .on_hover_text(t("Listen on the headphones", "Escuchar en los auriculares"))
        .clicked()
    {
        remote.deck(d, C::Pfl);
    }
}

pub fn show(ui: &mut egui::Ui, p: &Palette, remote: &Remote) {
    let state = &remote.state;
    let layout = Layout::top_down(Align::Center);
    let (area, _) = ui.allocate_exact_size(vec2(WIDTH, ROW * 4.0), Sense::hover());
    channel(ui, p, remote, 0, area);
    channel(ui, p, remote, 1, area);
    let master = Command::Master as fn(f32) -> Command;
    let volumes = [
        ("MASTER", state.master.get(), master),
        ("HEADPHONES", state.phones.get(), Command::Phones),
    ];
    for (column, (label, value, command)) in (1..).zip(volumes) {
        let turned = widgets::at(ui, cell(area, column, 0), layout, |ui| {
            if state.board_volume.get() {
                // Only the board can change it.
                ui.disable();
            }
            widgets::knob(ui, p, label, value, 1.0, p.brand)
        });
        if let Some(v) = turned {
            remote.send(command(v));
        }
    }
    let levels = [&state.decks[0].level, &state.level, &state.decks[1].level];
    for (level, x) in levels.into_iter().zip([-10.0, 0.0, 10.0]) {
        let size = vec2(6.0, ROW * 2.0 - GAP);
        let center = pos2(area.center().x + x, area.top() + ROW + size.y / 2.0);
        widgets::at(ui, Rect::from_center_size(center, size), layout, |ui| {
            widgets::meter(ui, p, level.get(), size);
        });
    }

    let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, CROSSFADER), Sense::hover());
    let fade = state.crossfade();
    for (d, name) in ["A", "B"].into_iter().enumerate() {
        let left = (d == 0) != fade.reverse;
        let side = if left { rect.left() + 8.0 } else { rect.right() - 8.0 };
        ui.painter().text(
            pos2(side, rect.center().y),
            Align2::CENTER_CENTER,
            name,
            FontId::proportional(12.0),
            if fade.off { p.muted } else { deck_color(p, d) },
        );
    }
    let rect = rect.shrink2(vec2(22.0, 0.0));
    let moved = widgets::at(ui, rect, layout, |ui| {
        if fade.off {
            ui.disable();
        }
        widgets::fader(ui, p, "Crossfader", state.crossfader.get(), 0.5, rect.size(), 2)
    });
    if let Some(v) = moved {
        remote.send(Command::Crossfader(v));
    }
}

pub enum SampleAction {
    Pick(usize),
    Clear(usize),
}

/// Samples of each deck under its card, which is `side` wide, like on the pads of the board.
/// `names` are empty for the free ones.
pub fn sampler(
    ui: &mut egui::Ui,
    p: &Palette,
    remote: &Remote,
    panel: &Panel,
    names: &[String; SAMPLES],
    side: f32,
) -> Option<SampleAction> {
    const PADS: usize = SAMPLES / 2;
    let mut action = None;
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let size = vec2((side - gap * (PADS - 1) as f32) / PADS as f32, 24.0);
        let middle = ui.available_width() - 2.0 * side - gap;
        let mut rows = [Rect::NOTHING; DECKS];
        for (i, name) in names.iter().enumerate() {
            if i == PADS {
                ui.add_space(middle);
            }
            let playing = remote.state.samples[i].get();
            let text: String = if name.is_empty() {
                "+".into()
            } else {
                // Fits the narrowest window.
                name.chars().take(12).collect()
            };
            let pad = Pad::new(&text, p.tint("teal"), playing).show(ui, size);
            rows[i / PADS] |= pad.rect;
            if pad.clicked() {
                if name.is_empty() {
                    action = Some(SampleAction::Pick(i));
                } else {
                    remote.send(Command::PlaySample(i));
                }
            }
            if name.is_empty() {
                pad.on_hover_text(t("Load a sample", "Cargar un sample"));
                continue;
            }
            pad.context_menu(|ui| {
                if ui.button(t("Stop", "Parar")).clicked() {
                    remote.send(Command::StopSample(i));
                }
                if ui.button(t("Change file", "Cambiar archivo")).clicked() {
                    action = Some(SampleAction::Pick(i));
                }
                if ui.button(t("Remove", "Quitar")).clicked() {
                    action = Some(SampleAction::Clear(i));
                }
            });
        }
        for (d, row) in rows.into_iter().enumerate() {
            if panel.pads(d) == Some(PadMode::Sampler) {
                widgets::frame_pads(ui, row, deck_color(p, d));
            }
        }
    });
    action
}
