//! Panel of one deck.

use crate::i18n::t;
use crate::theme::{self, Palette};
use crate::wave::{self, CUE_COLORS};
use crate::widgets::{self, Pad};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Popup, PopupCloseBehavior, Rect, RichText, Sense, pos2, vec2,
};
use rust_dj_core::FX_NAMES;
use rust_dj_core::analysis::{Column, Key, tap_bpm};
use rust_dj_core::controller::{PAD_STEMS, Panel, next_target};
use rust_dj_core::deck::{Curve, Grid, HOT_CUES, MAX_MOTOR, Motor, STEMS};
use rust_dj_core::engine::{DeckCommand as C, DeckState, Remote};
use rust_dj_core::jobs::Jobs;
use rust_dj_core::library::Library;
use rust_dj_core::stems::Progress;
use std::time::Instant;

const GAP: f32 = 6.0;
/// Width of the tempo fader.
const TEMPO: f32 = 44.0;
/// Rows from the transport down, with their gaps.
const ROWS: f32 = 34.0 + 24.0 + 26.0 + 24.0 + 14.0 + 24.0 * 3.0 + 7.0 * GAP;
/// The same for both decks and the mixer, with a track or without it.
pub const HEIGHT: f32 = 40.0 + 34.0 + 2.0 * GAP + ROWS;

pub const STEM_COLORS: [&str; STEMS] = ["orange", "violet", "emerald", "pink"];

pub fn stem_name(stem: usize) -> &'static str {
    [
        t("Batería", "Drums"),
        t("Bajo", "Bass"),
        t("Melodía", "Melody"),
        t("Voz", "Vocals"),
    ][stem]
}

pub fn deck_color(p: &Palette, deck: usize) -> Color32 {
    p.tint(["sky", "rose"][deck])
}

/// What the interface knows of the track on a deck.
pub struct Loaded {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub key: Option<Key>,
    pub wave: Vec<Column>,
    pub overview: Vec<Column>,
    cues: [Option<f64>; HOT_CUES],
    /// Cues seen in the last frame, not saved yet.
    changed: Option<[Option<f64>; HOT_CUES]>,
}

impl Loaded {
    fn read(library: &Library, id: i64) -> rust_dj_core::Result<Self> {
        let row = library.track(id)?;
        let wave = library.wave(id)?;
        Ok(Self {
            id,
            title: row.title,
            artist: row.artist,
            key: row.key,
            overview: wave::overview(&wave),
            wave,
            cues: library.cues(id)?,
            changed: None,
        })
    }
}

#[derive(Default)]
pub struct DeckView {
    pub loaded: Option<Loaded>,
    revision: u64,
    /// The engine moves in blocks of audio: this one moves with the screen.
    position: f64,
    drawn: Option<Instant>,
    taps: Vec<f64>,
    tapped: Option<Instant>,
}

/// Follows a position that advances in steps, without jitter.
fn follow(shown: f64, real: f64, speed: f64, dt: f64) -> f64 {
    let next = shown + speed * dt;
    let error = real - next;
    if error.abs() > 0.06 { real } else { next + error * 0.15 }
}

impl DeckView {
    pub fn position(&self) -> f64 {
        self.position
    }

    /// Catches up with the engine. `revision` tells when the library changed.
    pub fn update(&mut self, state: &DeckState, library: &Library, revision: u64) -> rust_dj_core::Result<()> {
        let dt = self
            .drawn
            .replace(Instant::now())
            .map_or(0.0, |d| d.elapsed().as_secs_f64());
        let speed = if state.playing.get() { state.tempo.get() } else { 0.0 };
        self.position = follow(self.position, state.position.get(), speed, dt);

        let id = state.track();
        if id != self.loaded.as_ref().map(|l| l.id) || (id.is_some() && revision != self.revision) {
            self.revision = revision;
            self.loaded = id.map(|id| Loaded::read(library, id)).transpose()?;
            return Ok(());
        }
        let Some(loaded) = &mut self.loaded else {
            return Ok(());
        };
        let cues = std::array::from_fn(|i| state.cue(i));
        if cues == loaded.cues {
            loaded.changed = None;
        } else if loaded.changed.replace(cues) == Some(cues) {
            // Seen twice: not a glimpse of a track being replaced.
            for (slot, cue) in cues.iter().enumerate() {
                if *cue != loaded.cues[slot] {
                    library.set_cue(loaded.id, slot, *cue)?;
                }
            }
            loaded.cues = cues;
        }
        Ok(())
    }

    fn set_grid(&self, remote: &Remote, deck: usize, library: &Library, grid: Grid) -> rust_dj_core::Result<()> {
        if let Some(loaded) = &self.loaded {
            remote.deck(deck, C::Grid(loaded.id, Some(grid)));
            library.set_grid(loaded.id, grid)?;
        }
        Ok(())
    }

    /// Tempo and first beat by hand. Returns whether the library changed.
    fn grid_menu(
        &mut self,
        ui: &mut egui::Ui,
        remote: &Remote,
        deck: usize,
        library: &Library,
    ) -> rust_dj_core::Result<bool> {
        let state = &remote.state.decks[deck];
        let at = state.position.get();
        let grid = state.grid();
        let mut new = None;
        if let Some(g) = grid {
            ui.horizontal(|ui| {
                let mut bpm = g.bpm;
                ui.label("BPM");
                if ui
                    .add(
                        egui::DragValue::new(&mut bpm)
                            .speed(0.01)
                            .range(40.0..=250.0)
                            .max_decimals(3),
                    )
                    .changed()
                {
                    // Turns around the beat that sounds now.
                    let beat = g.first + g.beats_at(at).round() * g.beat();
                    new = Some(Grid { bpm, first: beat });
                }
                for (label, factor) in [("÷2", 0.5), ("×2", 2.0)] {
                    if ui.button(label).clicked() {
                        new = Some(Grid {
                            bpm: g.bpm * factor,
                            ..g
                        });
                    }
                }
            });
            ui.horizontal(|ui| {
                for (label, ms) in [("-10 ms", -10.0), ("-1 ms", -1.0), ("+1 ms", 1.0), ("+10 ms", 10.0)] {
                    if ui.button(label).clicked() {
                        new = Some(Grid {
                            first: g.first + ms / 1000.0,
                            ..g
                        });
                    }
                }
            });
            if ui.button(t("El beat está aquí", "The beat is here")).clicked() {
                new = Some(Grid { first: at, ..g });
            }
        }
        if ui.button(t("Tap: pulsa al ritmo", "Tap along")).clicked() {
            // Two seconds without a tap start again.
            if self
                .tapped
                .replace(Instant::now())
                .is_none_or(|t| t.elapsed().as_secs() >= 2)
            {
                self.taps.clear();
            }
            // Track time, so the tempo fader does not matter.
            self.taps.push(at);
            if let Some(bpm) = tap_bpm(&self.taps) {
                let bpm = (bpm * 10.0).round() / 10.0;
                new = Some(Grid { bpm, first: at });
            }
        }
        if let Some(mut grid) = new {
            grid.first = grid.first.rem_euclid(grid.beat());
            self.set_grid(remote, deck, library, grid)?;
        }
        Ok(new.is_some())
    }

    /// Returns whether the library changed.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        deck: usize,
        jobs: &Jobs,
        panel: &Panel,
    ) -> rust_dj_core::Result<bool> {
        let (remote, library) = (&*jobs.remote, &*jobs.library);
        let state = &remote.state.decks[deck];
        let color = deck_color(p, deck);
        let mut changed = Ok(false);
        let send = |c| remote.deck(deck, c);
        ui.set_min_height(HEIGHT);
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        // Rows are as high as what they hold.
        ui.spacing_mut().interact_size.y = 0.0;
        self.header(ui, p, state, color);
        let overview = self.loaded.as_ref().map_or(&[][..], |l| &l.overview);
        if let Some(to) = wave::whole(ui, p, color, overview, state, self.position) {
            send(C::Seek(to));
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - TEMPO - GAP);
                transport(ui, p, state, color, &send);
                loops(ui, p, state, &send);
                hot_cues(ui, p, state, &send);
                stems(ui, p, state, jobs, &send);
                effects(ui, p, state, &send);
                ui.horizontal(|ui| {
                    let size = cell(ui, 2, 24.0);
                    let grid = Pad::new(t("Rejilla", "Grid"), p.brand, false).show(ui, size);
                    Popup::menu(&grid).show(|ui| changed = self.grid_menu(ui, remote, deck, library));
                    let platter = Pad::new("Motor", p.brand, false).show(ui, size);
                    Popup::menu(&platter)
                        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| motor(ui, state, &send));
                });
            });
            tempo(ui, p, state, panel, &send);
        });
        changed
    }

    fn header(&self, ui: &mut egui::Ui, p: &Palette, state: &DeckState, color: Color32) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let (numbers, clock) = (86.0, 78.0);
        let text = Rect::from_min_size(rect.min, vec2(rect.width() - numbers - clock - GAP, 20.0));
        let row = Layout::left_to_right(Align::Center);
        let (title, artist) = match &self.loaded {
            Some(l) => (l.title.as_str(), l.artist.as_str()),
            None => (t("Deck vacío", "Empty deck"), t("Carga una pista", "Load a track")),
        };
        widgets::at(ui, text, row, |ui| {
            ui.add(egui::Label::new(RichText::new(title).size(15.0).strong()).truncate());
        });
        widgets::at(ui, text.translate(vec2(0.0, 20.0)), row, |ui| {
            if let Some(key) = self.loaded.as_ref().and_then(|l| l.key) {
                ui.label(RichText::new(key.camelot()).size(12.0).color(color).strong());
                ui.label(RichText::new(key.name()).size(12.0).color(p.muted));
            }
            ui.add(egui::Label::new(RichText::new(artist).size(12.0).color(p.muted)).truncate());
        });
        let left = state.seconds.get() - self.position;
        // Half a minute to find the next one.
        let ending = state.playing.get() && left < 30.0;
        let bpm = state.grid().map(|g| g.bpm * state.tempo.get());
        let columns = [
            (
                rect.right() - numbers,
                16.0,
                format!("-{}", widgets::time(left, true)),
                if ending { p.tint("red") } else { p.fg },
                widgets::time(self.position, false),
            ),
            (
                rect.right(),
                20.0,
                bpm.map_or("---".into(), |b| format!("{b:.2}")),
                color,
                format!("{:+.2} %", (state.tempo.get() - 1.0) * 100.0),
            ),
        ];
        let painter = ui.painter();
        for (x, size, big, ink, small) in columns {
            let font = FontId::new(size, theme::pixel());
            painter.text(pos2(x, rect.top() + 10.0), Align2::RIGHT_CENTER, big, font, ink);
            let at = pos2(x, rect.top() + 30.0);
            painter.text(at, Align2::RIGHT_CENTER, small, theme::mono(10.0), p.muted);
        }
    }
}

/// `n` equal cells across the available width.
fn cell(ui: &egui::Ui, n: usize, height: f32) -> egui::Vec2 {
    let gaps = ui.spacing().item_spacing.x * (n - 1) as f32;
    vec2((ui.available_width() - gaps) / n as f32, height)
}

/// Sends the press and the release of a control that acts while it is held.
fn held(ui: &egui::Ui, response: &egui::Response, send: impl Fn(bool)) {
    let id = response.id.with("held");
    let was: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    let is = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    if is != was {
        ui.data_mut(|d| d.insert_temp(id, is));
        send(is);
    }
    // Keyboard and screen readers only click.
    if response.clicked() && !was && !is {
        send(true);
        send(false);
    }
}

fn transport(ui: &mut egui::Ui, p: &Palette, state: &DeckState, color: Color32, send: &impl Fn(C)) {
    ui.horizontal(|ui| {
        let size = cell(ui, 4, 34.0);
        let loaded = state.track().is_some();
        let cue = Pad::new("CUE", p.tint("orange"), loaded && !state.playing.get()).enabled(loaded);
        let cue = cue.show(ui, size);
        held(ui, &cue, |down| send(C::Cue(down)));
        let play = Pad::new("PLAY", p.tint("green"), state.playing.get()).enabled(loaded);
        if play.show(ui, size).clicked() {
            send(C::PlayPause);
        }
        let brake = Pad::new("BRAKE", p.tint("red"), state.braking.get()).enabled(loaded);
        if brake.show(ui, size).clicked() {
            send(C::Brake);
        }
        if Pad::new("SYNC", color, state.synced.get()).show(ui, size).clicked() {
            send(C::Sync);
        }
    });
}

fn loops(ui: &mut egui::Ui, p: &Palette, state: &DeckState, send: &impl Fn(C)) {
    ui.horizontal(|ui| {
        let size = cell(ui, 5, 24.0);
        let color = p.tint("green");
        let label = format!("LOOP {}", widgets::beats(state.loop_beats.get()));
        let pads = [
            ("IN", false, C::LoopIn),
            ("OUT", false, C::LoopOut),
            ("1/2", false, C::ScaleLoop(0.5)),
            (label.as_str(), state.looping.get(), C::ToggleLoop),
            ("X2", false, C::ScaleLoop(2.0)),
        ];
        for (text, on, command) in pads {
            if Pad::new(text, color, on).show(ui, size).clicked() {
                send(command);
            }
        }
    });
}

fn hot_cues(ui: &mut egui::Ui, p: &Palette, state: &DeckState, send: &impl Fn(C)) {
    ui.horizontal(|ui| {
        let size = cell(ui, HOT_CUES, 26.0);
        for (i, color) in CUE_COLORS.iter().enumerate() {
            let set = state.cue(i).is_some();
            let text = (i + 1).to_string();
            let pad = Pad::new(&text, p.tint(color), set)
                .soft()
                .enabled(state.track().is_some());
            let pad = pad.show(ui, size).on_hover_text(t(
                "Clic: guardar o saltar. Clic derecho: borrar",
                "Click: set or jump. Right click: clear",
            ));
            held(ui, &pad, |down| send(C::HotCue(i, down)));
            if pad.secondary_clicked() {
                send(C::ClearCue(i));
            }
        }
    });
}

/// Always takes the same room, with stems or without them.
fn stems(ui: &mut egui::Ui, p: &Palette, state: &DeckState, jobs: &Jobs, send: &impl Fn(C)) {
    let ready = state.has_stems.get();
    let size = cell(ui, STEMS, 24.0);
    ui.horizontal(|ui| {
        for stem in PAD_STEMS {
            let muted = state.muted[stem].get();
            let pad = Pad::new(stem_name(stem), p.tint(STEM_COLORS[stem]), ready && !muted);
            let pad = pad.soft().enabled(ready).show(ui, size).on_hover_text(t(
                "Clic: silenciar. Clic derecho: solo esta",
                "Click: mute. Right click: solo",
            ));
            if pad.clicked() {
                send(C::Mute(stem, !muted));
            }
            if pad.secondary_clicked() {
                send(C::Solo(stem));
            }
        }
    });
    ui.horizontal(|ui| {
        ui.add_enabled_ui(ready, |ui| {
            for stem in PAD_STEMS {
                let gain = state.stem_gain[stem].get();
                if let Some(v) = widgets::fader(ui, p, stem_name(stem), gain, 1.0, vec2(size.x, 14.0)) {
                    send(C::StemGain(stem, v));
                }
            }
        });
    });
    if !ready {
        prepare(ui, p, jobs, state.track());
        return;
    }
    ui.horizontal(|ui| {
        let size = cell(ui, 2, 24.0);
        let muted: [bool; STEMS] = std::array::from_fn(|i| state.muted[i].get());
        // Vocals are the last stem.
        let modes = [
            ("Acapella", [true, true, true, false]),
            ("Instrumental", [false, false, false, true]),
        ];
        for (text, wanted) in modes {
            let on = muted == wanted;
            if Pad::new(text, p.tint("pink"), on).show(ui, size).clicked() {
                for (stem, mute) in wanted.into_iter().enumerate() {
                    send(C::Mute(stem, mute && !on));
                }
            }
        }
    });
}

/// Asks for the stems and tells how they go.
fn prepare(ui: &mut egui::Ui, p: &Palette, jobs: &Jobs, track: Option<i64>) {
    let size = vec2(ui.available_width(), 24.0);
    let progress = track.and_then(|id| jobs.separating(id));
    let percent = |v: f32| format!("{:.0} %", v * 100.0);
    let (text, done) = match progress {
        None => (t("Preparar stems", "Prepare stems").into(), 0.0),
        Some(Progress::Waiting) => (t("Stems en cola", "Stems queued").into(), 0.0),
        Some(Progress::Downloading(v)) => (
            format!("{} {}", t("Descargando modelo", "Downloading model"), percent(v)),
            v,
        ),
        Some(Progress::Separating(v)) => (format!("{} {}", t("Separando stems", "Splitting stems"), percent(v)), v),
    };
    let pad = Pad::new(&text, p.brand, false).enabled(track.is_some() && progress.is_none());
    let pad = pad.show(ui, size).on_hover_text(t(
        "Separa voz, melodía, bajo y batería. La primera vez descarga el modelo (166 MB)",
        "Splits vocals, melody, bass and drums. The first time it downloads the model (166 MB)",
    ));
    let bar = Rect::from_min_size(pad.rect.min, vec2(size.x * done, size.y));
    ui.painter().rect_filled(bar, 6, p.brand.gamma_multiply(0.25));
    if let Some(id) = track.filter(|_| pad.clicked()) {
        jobs.separate(id);
    }
}

fn effects(ui: &mut egui::Ui, p: &Palette, state: &DeckState, send: &impl Fn(C)) {
    ui.horizontal(|ui| {
        let size = cell(ui, FX_NAMES.len() + 1, 24.0);
        for (i, name) in FX_NAMES.iter().enumerate() {
            let on = state.fx[i].get();
            if Pad::new(name, p.tint("indigo"), on).show(ui, size).clicked() {
                send(C::Fx(i, !on));
            }
        }
        let target = state.fx_target();
        let text = target.map_or(t("FX: todo", "FX: all"), stem_name);
        let pad = Pad::new(text, p.tint("indigo"), target.is_some()).show(ui, size);
        if pad
            .on_hover_text(t("Stem que pasa por los efectos", "Stem sent to the effects"))
            .clicked()
        {
            send(C::FxTarget(next_target(target)));
        }
    });
}

/// Vinyl brake and spin-up.
fn motor(ui: &mut egui::Ui, state: &DeckState, send: &impl Fn(C)) {
    let old = state.motor();
    let mut new = old;
    let slider = |ui: &mut egui::Ui, label: &str, seconds: &mut f32| {
        let mut ms = *seconds * 1000.0;
        let max = MAX_MOTOR * 1000.0;
        ui.add(
            egui::Slider::new(&mut ms, 0.0..=max)
                .step_by(50.0)
                .suffix(" ms")
                .text(label),
        );
        *seconds = ms / 1000.0;
    };
    slider(ui, t("Frenado al parar", "Brake on stop"), &mut new.brake);
    slider(ui, t("Arranque al reproducir", "Spin-up on play"), &mut new.spin_up);
    ui.horizontal(|ui| {
        for (curve, name) in [
            (Curve::Linear, t("Lineal", "Linear")),
            (Curve::Exponential, t("Exponencial", "Exponential")),
            (Curve::Turntable, t("Plato", "Turntable")),
        ] {
            ui.selectable_value(&mut new.curve, curve, name);
        }
    });
    if new != old {
        send(C::Motor(new));
    }
}

fn tempo(ui: &mut egui::Ui, p: &Palette, state: &DeckState, panel: &Panel, send: &impl Fn(C)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, GAP);
        let range = panel.tempo_range();
        // Down is faster, like on a turntable.
        let value = (0.5 - (state.tempo.get() - 1.0) / range / 2.0).clamp(0.0, 1.0) as f32;
        let (rect, _) = ui.allocate_exact_size(vec2(TEMPO, 12.0), Sense::hover());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            format!("±{:.0}%", range * 100.0),
            FontId::proportional(10.0),
            p.muted,
        );
        let size = vec2(TEMPO, ROWS - 12.0 - 24.0 - 2.0 * GAP);
        if let Some(v) = widgets::fader(ui, p, "Tempo", value, 0.5, size) {
            send(C::Tempo(1.0 + (0.5 - f64::from(v)) * 2.0 * range));
        }
        ui.horizontal(|ui| {
            let size = cell(ui, 2, 24.0);
            for (text, seconds) in [("-", -0.01), ("+", 0.01)] {
                if Pad::new(text, p.brand, false).show(ui, size).clicked() {
                    send(C::Nudge(seconds));
                }
            }
        });
    });
}

/// Motor settings in one line of text.
pub fn motor_text(m: &Motor) -> String {
    format!("{} {} {}", m.brake, m.spin_up, m.curve as u32)
}

pub fn parse_motor(text: &str) -> Option<Motor> {
    let mut parts = text.split(' ');
    let mut number = || parts.next()?.parse::<f32>().ok();
    let (brake, spin_up, curve) = (number()?, number()?, number()?);
    Some(Motor {
        brake,
        spin_up,
        curve: Curve::from(curve as u32),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_position_is_smooth_and_exact() {
        // 60 frames a second over blocks of 10 ms.
        let (mut shown, mut last) = (0.0, 0.0);
        for frame in 1..600 {
            let now = f64::from(frame) / 60.0;
            let real = (now * 100.0).floor() / 100.0;
            shown = follow(shown, real, 1.0, 1.0 / 60.0);
            let step = shown - last;
            assert!((step - 1.0 / 60.0).abs() < 0.002, "{frame}: {step}");
            assert!((shown - real).abs() < 0.012);
            last = shown;
        }
        assert_eq!(follow(1.0, 30.0, 1.0, 0.016), 30.0);
    }

    #[test]
    fn motor_settings_round_trip() {
        let motor = Motor {
            brake: 1.25,
            spin_up: 0.0,
            curve: Curve::Exponential,
        };
        assert_eq!(parse_motor(&motor_text(&motor)), Some(motor));
        assert_eq!(parse_motor(""), None);
    }
}
