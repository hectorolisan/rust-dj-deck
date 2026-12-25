//! Panel to assign the controls of any MIDI device.

use crate::i18n::t;
use crate::theme::Palette;
use crate::widgets::{self, Pad};
use eframe::egui::{self, RichText, vec2};
use rust_dj_core::FX_NAMES;
use rust_dj_core::controller::{DeckTarget, JUMPS, Mapping, ROLLS, Target};

pub const WIDTH: f32 = 520.0;
const COLUMNS: usize = 6;
const GAP: f32 = 6.0;

fn name(target: Target) -> String {
    use DeckTarget as T;
    let Target::Deck(_, target) = target else {
        return match target {
            Target::Crossfader => "Crossfader".into(),
            Target::Master => "Master".into(),
            Target::Headphones => "Headphones".into(),
            Target::CueMix => "Cue mix".into(),
            Target::Browse => t("Browse", "Lista").into(),
            Target::Focus => "Playlists".into(),
            Target::Expand => t("Library", "Librería").into(),
            Target::Assistant => t("Assistant", "Asistente").into(),
            Target::Sample(i) => format!("Sample {}", i + 1),
            Target::Deck(..) => unreachable!(),
        };
    };
    let plain = match target {
        T::Play => "Play",
        T::Cue => "Cue",
        T::Sync => "Sync",
        T::Load => t("Load", "Cargar"),
        T::Phones => t("Phones", "Auriculares"),
        T::Brake => t("Brake", "Freno"),
        T::Quantize => "Quantize",
        T::Slip => "Slip",
        T::KeyLock => "Key lock",
        T::FlipRecord => "Flip rec",
        T::FlipPlay => "Flip play",
        T::Loop => "Loop",
        T::LoopHalf => "Loop 1/2",
        T::LoopDouble => "Loop X2",
        T::LoopIn => "Loop in",
        T::LoopOut => "Loop out",
        T::HotCue(i) => return format!("Cue {}", i + 1),
        T::Jump(i) => return format!("{} {:+}", t("Jump", "Salto"), JUMPS[i]),
        T::Slice(i) => return format!("Slice {}", i + 1),
        T::Roll(i) => return format!("Roll {}", widgets::beats(ROLLS[i])),
        T::SavedLoop(i) => return format!("Loop {}", i + 1),
        T::Stem(i) => [
            t("Vocals", "Voz"),
            t("Melody", "Melodía"),
            t("Bass", "Bajo"),
            t("Drums", "Batería"),
        ][i],
        T::Fx(i) => FX_NAMES[i],
        T::FxTarget => t("FX on", "FX en"),
        T::Volume => "Volume",
        T::Tempo => "Tempo",
        T::Gain => "Gain",
        T::High => "High",
        T::Low => "Low",
        T::Filter => "Filter",
        T::Wheel => t("Wheel", "Rueda"),
    };
    plain.into()
}

pub fn show(ui: &mut egui::Ui, p: &Palette, mapping: &Mapping) {
    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
    let id = ui.scope_id().with("part");
    let mut part = ui.data(|d| d.get_temp(id)).unwrap_or(0_usize);
    let options = [(0, "Deck 1"), (1, "Deck 2"), (2, "Mixer")];
    widgets::segments(ui, p, "part", &options, &mut part, ui.available_width());
    ui.data_mut(|d| d.insert_temp(id, part));
    let targets: Vec<Target> = if part < 2 {
        DeckTarget::all().into_iter().map(|t| Target::Deck(part, t)).collect()
    } else {
        Target::shared()
    };
    let learning = mapping.learning();
    let size = vec2(
        (ui.available_width() - GAP * (COLUMNS - 1) as f32) / COLUMNS as f32,
        36.0,
    );
    for row in targets.chunks(COLUMNS) {
        ui.horizontal(|ui| {
            for &target in row {
                let waiting = learning == Some(target);
                let control = mapping.control(target);
                let note = match &control {
                    _ if waiting => t("Move it...", "Muévelo...").to_owned(),
                    Some(control) => control.to_string(),
                    None => String::new(),
                };
                let (color, on) = if waiting {
                    (p.tint("orange"), true)
                } else {
                    (p.tint("sky"), control.is_some())
                };
                let text = name(target);
                let mut pad = Pad::new(&text, color, on).note(&note);
                if !waiting {
                    pad = pad.soft();
                }
                let pad = pad.show(ui, size);
                if pad.clicked() {
                    mapping.learn((!waiting).then_some(target));
                }
                if pad.secondary_clicked() {
                    mapping.clear(target);
                }
            }
        });
    }
    ui.add_space(2.0);
    let help = t(
        "Click an action and move a control of any MIDI device. Right click: clear.\nWhat is not assigned here keeps working as always on the Inpulse 200 MK2.",
        "Clic en una acción y mover un control de cualquier dispositivo MIDI. Clic derecho: borrar.\nLo que no se asigna aquí sigue como siempre en la Inpulse 200 MK2.",
    );
    ui.label(RichText::new(help).size(11.0).color(p.muted));
    if !mapping.is_empty() && ui.button(t("Clear all", "Borrar todo")).clicked() {
        mapping.reset();
    }
}
