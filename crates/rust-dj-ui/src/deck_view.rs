//! Panel of one deck.

use crate::i18n::t;
use crate::settings::Shown;
use crate::theme::{self, Palette};
use crate::wave::{self, CUE_COLORS};
use crate::wave_gl::Wave;
use crate::widgets::{self, Pad};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Popup, PopupCloseBehavior, Rect, RichText, Sense, pos2, vec2,
};
use rust_dj_core::FX_NAMES;
use rust_dj_core::analysis::{Key, tap_bpm};
use rust_dj_core::controller::{Bank, FAR, JUMPS, LONG, PAD_STEMS, PadMode, Panel, ROLLS, next_target};
use rust_dj_core::deck::{
    Bounds, Curve, FlipMode, Grid, HOT_CUES, LOOPS, Leap, MAX_GRID, MIN_GRID, Motor, ROLL_SLOT, STEMS,
};
use rust_dj_core::decode;
use rust_dj_core::engine::{Command, DeckCommand as C, DeckState, Remote, SyncMode};
use rust_dj_core::jobs::Jobs;
use rust_dj_core::library::Library;
use rust_dj_core::stems::Progress;
use rust_dj_core::video;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

pub const GAP: f32 = 6.0;
/// Width of the tempo fader.
const TEMPO: f32 = 44.0;
/// Height of the transport, and of the rows under it.
const TRANSPORT: f32 = 40.0;
const ROW: f32 = 36.0;
/// Rows from the transport down, with their gaps.
const ROWS: f32 = TRANSPORT + 4.0 * (ROW + GAP) + BANKS + GAP;
/// Selector of what the first row of pads does.
const BANKS: f32 = 22.0;
/// The same for both decks and the mixer, with a track or without it.
pub const HEIGHT: f32 = 40.0 + 34.0 + 2.0 * GAP + ROWS;

pub const STEM_COLORS: [&str; STEMS] = ["orange", "violet", "emerald", "pink"];

pub fn stem_name(stem: usize) -> &'static str {
    [
        t("Drums", "Batería"),
        t("Bass", "Bajo"),
        t("Melody", "Melodía"),
        t("Vocals", "Voz"),
    ][stem]
}

pub fn deck_color(p: &Palette, deck: usize) -> Color32 {
    p.tint(["sky", "rose"][deck])
}

/// What the interface knows of the track on a deck.
pub struct Loaded {
    pub id: i64,
    path: PathBuf,
    pub title: String,
    pub artist: String,
    pub key: Option<Key>,
    pub wave: Wave,
    pub overview: Wave,
    pub video: Option<PathBuf>,
    pub cue_names: [String; HOT_CUES],
    marks: Marks,
    /// Cues seen in the last frame, not saved yet.
    changed: Option<Marks>,
}

impl Loaded {
    fn read(library: &Library, id: i64) -> rust_dj_core::Result<Self> {
        let row = library.track(id)?;
        let wave = library.wave(id)?;
        Ok(Self {
            id,
            video: video::of(&row.path).filter(|_| video::available()),
            path: row.path,
            title: row.title,
            artist: row.artist,
            key: row.key,
            overview: Wave::new(wave::overview(&wave)),
            wave: Wave::new(wave),
            cue_names: library.cue_names(id)?,
            marks: Marks {
                cues: library.cues(id)?,
                loops: library.loops(id)?,
                flip: library.flip(id)?,
            },
            changed: None,
        })
    }
}

/// Side of the cover, in pixels. On screen it takes `COVER`.
const COVER_PIXELS: u32 = 96;
const COVER: f32 = 40.0;

/// Picture of a track. It comes from its file, so a thread reads it.
struct Cover {
    track: i64,
    picture: Arc<OnceLock<egui::ColorImage>>,
    texture: Option<egui::TextureHandle>,
}

impl Cover {
    fn read(track: i64, path: PathBuf) -> Self {
        let picture = Arc::new(OnceLock::new());
        let place = picture.clone();
        std::thread::spawn(move || {
            // Without one, or with one that cannot be read, there is none.
            if let Ok(Some(bytes)) = decode::cover(&path)
                && let Ok(image) = image::load_from_memory(&bytes)
            {
                let filter = image::imageops::FilterType::Triangle;
                let small = image.resize_to_fill(COVER_PIXELS, COVER_PIXELS, filter).to_rgb8();
                let _ = place.set(egui::ColorImage::from_rgb([COVER_PIXELS as usize; 2], &small));
            }
        });
        Self {
            track,
            picture,
            texture: None,
        }
    }
}

/// Hot cues, saved loops and flip of a track.
#[derive(Clone, PartialEq)]
struct Marks {
    cues: [Option<f64>; HOT_CUES],
    loops: [Option<Bounds>; LOOPS],
    flip: (Vec<Leap>, bool),
}

#[derive(Default)]
pub struct DeckView {
    pub loaded: Option<Loaded>,
    cover: Option<Cover>,
    revision: u64,
    /// The engine moves in blocks of audio: this one moves with the screen.
    position: f64,
    /// The position changed in the last frame.
    moved: bool,
    drawn: Option<Instant>,
    taps: Vec<f64>,
    tapped: Option<Instant>,
    /// Dragging the waveform moves its grid instead of the track.
    pub editing: bool,
    /// Grid under the hand, saved when it lets go.
    draft: Option<Grid>,
}

/// Follows a position that advances in steps, without jitter.
fn follow(shown: f64, real: f64, speed: f64, dt: f64) -> f64 {
    let next = shown + speed * dt;
    let error = real - next;
    if error.abs() > 0.06 { real } else { next + error * 0.15 }
}

impl DeckView {
    /// Key that sounds, after moving it.
    pub fn key(&self, state: &DeckState) -> Option<Key> {
        let key = self.loaded.as_ref()?.key?;
        Some(key.shifted(state.key_shift()))
    }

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
        let before = self.position;
        self.position = follow(before, state.position.get(), speed, dt);
        self.moved = (self.position - before).abs() > 1e-5;

        let id = state.track();
        if id != self.loaded.as_ref().map(|l| l.id) || (id.is_some() && revision != self.revision) {
            self.revision = revision;
            self.loaded = id.map(|id| Loaded::read(library, id)).transpose()?;
            if self.cover.as_ref().map(|c| c.track) != id {
                self.cover = self.loaded.as_ref().map(|l| Cover::read(l.id, l.path.clone()));
            }
            return Ok(());
        }
        let Some(loaded) = &mut self.loaded else {
            return Ok(());
        };
        let flip = state.flip();
        // Without jumps there is nothing to play with the track.
        let auto = state.flip_auto.get() && !flip.is_empty();
        let marks = Marks {
            cues: std::array::from_fn(|i| state.cue(i)),
            loops: std::array::from_fn(|i| state.saved_loop(i)),
            flip: (flip, auto),
        };
        if marks == loaded.marks {
            loaded.changed = None;
        } else if loaded.changed.replace(marks.clone()).as_ref() == Some(&marks) {
            // Seen twice: not a glimpse of a track being replaced.
            for (slot, cue) in marks.cues.iter().enumerate() {
                if *cue != loaded.marks.cues[slot] {
                    library.set_cue(loaded.id, slot, *cue)?;
                    if cue.is_none() {
                        loaded.cue_names[slot].clear();
                    }
                }
            }
            for (slot, bounds) in marks.loops.iter().enumerate() {
                if *bounds != loaded.marks.loops[slot] {
                    library.set_loop(loaded.id, slot, *bounds)?;
                }
            }
            if marks.flip != loaded.marks.flip {
                library.set_flip(loaded.id, &marks.flip.0, marks.flip.1)?;
            }
            loaded.marks = marks;
        }
        Ok(())
    }

    /// It is still catching up with the engine.
    pub fn moving(&self, state: &DeckState) -> bool {
        self.moved
            || state.track() != self.loaded.as_ref().map(|l| l.id)
            || self.loaded.as_ref().is_some_and(|l| l.changed.is_some())
    }

    /// Hand on the waveform: moves the track or, while it is edited, its grid. Returns whether the library changed.
    pub fn drag(
        &mut self,
        remote: &Remote,
        deck: usize,
        library: &Library,
        drag: &wave::Drag,
        stretch: bool,
    ) -> rust_dj_core::Result<bool> {
        let grid = self.draft.or(remote.state.decks[deck].grid());
        let (true, Some(grid), Some(loaded)) = (self.editing, grid, &self.loaded) else {
            if drag.seconds != 0.0 {
                remote.deck(deck, C::Seek(self.position - drag.seconds));
            }
            return Ok(false);
        };
        let grid = if stretch {
            grid.stretch(self.position, drag.at - drag.seconds, drag.seconds)
        } else {
            Grid {
                first: grid.first + drag.seconds,
                ..grid
            }
        };
        if drag.done {
            self.draft = None;
            self.set_grid(remote, deck, library, grid.tidy())?;
            return Ok(true);
        }
        remote.deck(deck, C::Grid(loaded.id, Some(grid)));
        self.draft = Some(grid);
        Ok(false)
    }

    fn set_grid(&self, remote: &Remote, deck: usize, library: &Library, grid: Grid) -> rust_dj_core::Result<()> {
        if let Some(loaded) = &self.loaded {
            remote.deck(deck, C::Grid(loaded.id, Some(grid)));
            library.set_grid(loaded.id, grid)?;
        }
        Ok(())
    }

    /// Tempo and first beat by hand. Returns whether the library changed.
    fn grid_menu(&mut self, ui: &mut egui::Ui, jobs: &Arc<Jobs>, deck: usize) -> rust_dj_core::Result<bool> {
        let (remote, library) = (&*jobs.remote, &*jobs.library);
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
                            .range(MIN_GRID..=MAX_GRID)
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
            if ui
                .button(t("A bar starts here", "Aquí empieza un compás"))
                .on_hover_text(t("Puts a beat under the needle", "Pone un beat bajo la aguja"))
                .clicked()
            {
                new = Some(Grid { first: at, ..g });
            }
            ui.checkbox(&mut self.editing, t("Edit on the waveform", "Editar en la onda"))
                .on_hover_text(t(
                    "Drag the waveform to move the beats. With Shift it stretches them",
                    "Arrastrar la onda mueve los beats. Con Shift los estira",
                ));
        }
        if ui.button(t("Tap along", "Marcar el ritmo")).clicked() {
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
        if let Some(id) = state.track()
            && ui.button(t("Analyze again", "Analizar de nuevo")).clicked()
        {
            jobs.find_grid(id);
        }
        if let Some(grid) = new {
            self.set_grid(remote, deck, library, grid.tidy())?;
        }
        Ok(new.is_some())
    }

    /// Returns whether the library changed.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        deck: usize,
        jobs: &Arc<Jobs>,
        panel: &Panel,
        shown: &Shown,
        other: Option<Key>,
    ) -> rust_dj_core::Result<bool> {
        if let Some(cover) = &mut self.cover
            && cover.texture.is_none()
            && let Some(picture) = cover.picture.get()
        {
            let options = egui::TextureOptions::LINEAR;
            cover.texture = Some(ui.ctx().load_texture("cover", picture.clone(), options));
        }
        let remote = &*jobs.remote;
        let state = &remote.state.decks[deck];
        let color = deck_color(p, deck);
        let mut changed = Ok(false);
        let send = |c| remote.deck(deck, c);
        ui.set_min_height(HEIGHT);
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        // Rows are as high as what they hold.
        ui.spacing_mut().interact_size.y = 0.0;
        let bpm = self.header(ui, p, state, deck, panel.assist()).on_hover_text(t(
            "Click: correct the BPM and the beat",
            "Clic: corregir el BPM y el beat",
        ));
        Popup::menu(&bpm)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| changed = self.grid_menu(ui, jobs, deck));
        let overview = self.loaded.as_ref().map(|l| &l.overview);
        if let Some(to) = wave::whole(ui, p, color, overview, state, self.position) {
            send(C::Seek(to));
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - TEMPO - GAP);
                transport(ui, p, remote, deck, color);
                let modes = shown.pads && shown.modes.contains(&true);
                let extras = modes || shown.quantize || shown.slip;
                let height = row_height(shown.loops, shown.pads, extras);
                if shown.loops {
                    loops(ui, p, state, height, &send);
                }
                if extras {
                    banks(ui, p, state, panel, deck, shown, &send);
                }
                if !shown.pads {
                    return;
                }
                let first = match panel.bank(deck) {
                    Bank::Cues => self.hot_cues(ui, p, jobs, state, 0, height, &send),
                    Bank::More => self.hot_cues(ui, p, jobs, state, HOT_CUES / 2, height, &send),
                    other => bank(ui, p, state, other, height, &send),
                };
                let rows = [
                    (PadMode::HotCue, first),
                    (PadMode::Stems, stems(ui, p, state, jobs, height, &send)),
                    (PadMode::Fx, effects(ui, p, state, height, &send)),
                ];
                for (mode, row) in rows {
                    if panel.pads(deck) == Some(mode) {
                        widgets::mark_pads(ui, row, color);
                    }
                }
            });
            let key = self.loaded.as_ref().and_then(|l| l.key);
            tempo(ui, p, state, panel, key.zip(other), &send);
        });
        changed
    }

    /// Half of the hot cues, from `first`.
    #[allow(clippy::too_many_arguments)]
    fn hot_cues(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        jobs: &Jobs,
        state: &DeckState,
        first: usize,
        height: f32,
        send: &impl Fn(C),
    ) -> Rect {
        ui.horizontal(|ui| {
            let size = cell(ui, HOT_CUES / 2, height);
            for (i, color) in CUE_COLORS.iter().enumerate().skip(first).take(HOT_CUES / 2) {
                let set = state.cue(i).is_some();
                let text = (i + 1).to_string();
                let name = self.loaded.as_ref().map_or("", |l| l.cue_names[i].as_str());
                let short: String = name.chars().take(12).collect();
                let pad = Pad::new(&text, p.tint(color), set).soft().note(&short);
                let pad = pad.enabled(state.track().is_some()).show(ui, size);
                held(ui, &pad, |down| send(C::HotCue(i, down)));
                if !set {
                    pad.on_hover_text(t("Click: set", "Clic: poner"));
                    continue;
                }
                let pad = pad.on_hover_text(t(
                    "Click: jump. Right click: name and clear",
                    "Clic: saltar. Clic derecho: nombre y borrar",
                ));
                let Some(loaded) = &mut self.loaded else {
                    continue;
                };
                Popup::context_menu(&pad)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        let name = &mut loaded.cue_names[i];
                        let hint = t("Name", "Nombre");
                        let field = widgets::field(ui, p, name, hint, 130.0);
                        if field.changed()
                            && let Err(e) = jobs.library.name_cue(loaded.id, i, name.trim())
                        {
                            jobs.fail(e.to_string());
                        }
                        if ui.button(t("Clear", "Borrar")).clicked() {
                            send(C::ClearCue(i));
                            ui.close();
                        }
                    });
            }
        })
        .response
        .rect
    }

    /// Returns the BPM, which opens its menu. With `assist` it goes between its half and its double.
    fn header(&self, ui: &mut egui::Ui, p: &Palette, state: &DeckState, deck: usize, assist: bool) -> egui::Response {
        let color = deck_color(p, deck);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let bpm = state.grid().map(|g| g.bpm * state.tempo.get());
        // A narrow deck needs the room for the title.
        let (side, decimals) = if rect.width() < 420.0 { (30.0, 0) } else { (50.0, 2) };
        let around = bpm.filter(|_| assist).map(|b| half_and_double(b, decimals));
        let side = if around.is_some() { side } else { 0.0 };
        let (numbers, clock) = (86.0 + 2.0 * side, 78.0);
        let mut text = Rect::from_min_size(rect.min, vec2(rect.width() - numbers - clock - GAP, 20.0));
        let cover = self.cover.as_ref().and_then(|c| c.texture.as_ref());
        // A narrow deck has no room for it either.
        if let Some(texture) = cover.filter(|_| rect.width() >= 420.0) {
            let place = Rect::from_min_size(rect.min, vec2(COVER, COVER));
            egui::Image::new(texture).corner_radius(6).paint_at(ui, place);
            text.min.x = place.right() + 8.0;
        }
        let row = Layout::left_to_right(Align::Center);
        let (title, artist) = match &self.loaded {
            Some(l) => (l.title.as_str(), l.artist.as_str()),
            None => (t("Empty deck", "Deck vacío"), t("Load a track", "Cargar una canción")),
        };
        widgets::at(ui, text, row, |ui| {
            ui.add(egui::Label::new(RichText::new(title).size(15.0).strong()).truncate());
        });
        widgets::at(ui, text.translate(vec2(0.0, 20.0)), row, |ui| {
            if let Some(key) = self.key(state) {
                ui.label(RichText::new(key.camelot()).size(12.0).color(color).strong());
                let shift = state.key_shift();
                let shift = if shift == 0 {
                    String::new()
                } else {
                    format!(" {shift:+}")
                };
                ui.label(RichText::new(key.name() + &shift).size(12.0).color(p.muted));
            }
            ui.add(egui::Label::new(RichText::new(artist).size(12.0).color(p.muted)).truncate());
        });
        let left = state.seconds.get() - self.position;
        // Half a minute to find the next one.
        let ending = state.playing.get() && left < 30.0;
        let columns = [
            (
                rect.right() - numbers,
                16.0,
                format!("-{}", widgets::time(left, true)),
                if ending { p.tint("red") } else { p.fg },
                widgets::time(self.position, false),
            ),
            (
                rect.right() - side,
                20.0,
                bpm.map_or("---".into(), |b| format!("{b:.2}")),
                color,
                format!("{:+.2} %", (state.tempo.get() - 1.0) * 100.0),
            ),
        ];
        let painter = ui.painter();
        let mut main = Rect::NOTHING;
        for (x, size, big, ink, small) in columns {
            let font = FontId::new(size, theme::pixel());
            main = painter.text(pos2(x, rect.top() + 10.0), Align2::RIGHT_CENTER, big, font, ink);
            let at = pos2(x, rect.top() + 30.0);
            painter.text(at, Align2::RIGHT_CENTER, small, theme::mono(10.0), p.muted);
        }
        if let Some([half, double]) = around {
            let (font, ink) = (FontId::new(12.0, theme::pixel()), color.gamma_multiply(0.55));
            let (left, right) = (
                main.left_center() - vec2(8.0, 0.0),
                main.right_center() + vec2(8.0, 0.0),
            );
            painter.text(left, Align2::RIGHT_CENTER, half, font.clone(), ink);
            painter.text(right, Align2::LEFT_CENTER, double, font, ink);
        }
        let place = Rect::from_min_max(pos2(rect.right() - numbers + GAP, rect.top()), rect.max);
        let sense = if state.track().is_some() {
            Sense::click()
        } else {
            Sense::hover()
        };
        ui.interact(place, ui.scope_id().with(("bpm", deck)), sense)
    }
}

/// The tempos that a track also mixes with.
fn half_and_double(bpm: f64, decimals: usize) -> [String; 2] {
    [bpm / 2.0, bpm * 2.0].map(|b| format!("{b:.decimals$}"))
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

fn transport(ui: &mut egui::Ui, p: &Palette, remote: &Remote, deck: usize, color: Color32) {
    let state = &remote.state.decks[deck];
    let send = |c| remote.deck(deck, c);
    ui.horizontal(|ui| {
        let size = cell(ui, 3, TRANSPORT);
        let loaded = state.track().is_some();
        let cue = Pad::new("CUE", p.tint("orange"), loaded && !state.playing.get()).enabled(loaded);
        let cue = cue.show(ui, size);
        held(ui, &cue, |down| send(C::Cue(down)));
        let play = Pad::new("PLAY", p.tint("green"), state.playing.get()).enabled(loaded);
        if play.show(ui, size).clicked() {
            send(C::PlayPause);
        }
        let modes = [
            (
                SyncMode::Beat,
                "Beat",
                t("tempo and beat, once", "tempo y beat, una vez"),
            ),
            (SyncMode::Tempo, "Tempo", t("only the tempo", "solo el tempo")),
            (
                SyncMode::Smart,
                "Smart",
                t(
                    "stays on the beat of the other deck",
                    "sigue pegado al beat del otro deck",
                ),
            ),
        ];
        let mode = remote.state.sync();
        let note = modes.iter().find(|m| m.0 == mode).map_or("", |m| m.1);
        let sync = Pad::new("SYNC", color, state.synced.get()).note(note).show(ui, size);
        let sync = sync.on_hover_text(t("Right click: how it syncs", "Clic derecho: cómo sincroniza"));
        if sync.clicked() {
            send(C::Sync);
        }
        sync.context_menu(|ui| {
            for (option, name, help) in modes {
                if ui.radio(mode == option, format!("{name}: {help}")).clicked() {
                    remote.send(Command::SyncMode(option));
                    ui.close();
                }
            }
        });
    });
}

fn loops(ui: &mut egui::Ui, p: &Palette, state: &DeckState, height: f32, send: &impl Fn(C)) {
    ui.horizontal(|ui| {
        let size = cell(ui, 5, height);
        let color = p.tint("green");
        let beats = state.loop_beats.get();
        let length = format!(
            "{} {}",
            widgets::beats(beats),
            if beats > 1.0 { "beats" } else { "beat" }
        );
        let pads = [
            ("LOOP", length.as_str(), state.looping.get(), C::ToggleLoop),
            ("1/2", "", false, C::ScaleLoop(0.5)),
            ("X2", "", false, C::ScaleLoop(2.0)),
            ("IN", "", false, C::LoopIn),
            ("OUT", "", false, C::LoopOut),
        ];
        for (text, note, on, command) in pads {
            if Pad::new(text, color, on).note(note).show(ui, size).clicked() {
                send(command);
            }
        }
    });
}

/// The rows that are shown share the room of the others, up to a point.
fn row_height(loops: bool, pads: bool, banks: bool) -> f32 {
    let rows = f32::from(u8::from(loops) + 3 * u8::from(pads)).max(1.0);
    let banks = if banks { BANKS + GAP } else { 0.0 };
    ((ROWS - TRANSPORT - banks) / rows - GAP).min(ROW * 1.7)
}

/// What the first row of pads does, what the beats are rounded to, and slip.
fn banks(
    ui: &mut egui::Ui,
    p: &Palette,
    state: &DeckState,
    panel: &Panel,
    deck: usize,
    shown: &Shown,
    send: &impl Fn(C),
) {
    const BUTTON: f32 = 46.0;
    ui.horizontal(|ui| {
        let options = [
            (Bank::Cues, "Cues"),
            (Bank::More, "5-8"),
            (Bank::Jump, t("Jump", "Saltos")),
            (Bank::Slicer, "Slicer"),
            (Bank::Roll, "Roll"),
            (Bank::Loops, "Loops"),
            (Bank::Flip, "Flip"),
        ];
        if shown.pads && shown.modes.contains(&true) {
            let mut bank = panel.bank(deck);
            let on: Vec<_> = options.into_iter().filter(|(b, _)| panel.has_bank(*b)).collect();
            let buttons = f32::from(u8::from(shown.quantize) + u8::from(shown.slip));
            let width = ui.available_width() - buttons * (BUTTON + GAP);
            widgets::segments(ui, p, &format!("bank {deck}"), &on, &mut bank, width);
            panel.set_bank(deck, bank);
        }
        if shown.slip {
            let slip = Pad::new("SLIP", p.tint("yellow"), state.slip.get()).soft();
            let slip = slip.show(ui, vec2(BUTTON, BANKS)).on_hover_text(t(
                "Slip: after a loop, a held hot cue or a scratch the track goes on where it would be",
                "Slip: tras un loop, un hot cue mantenido o un scratch la canción sigue por donde iría",
            ));
            if slip.clicked() {
                send(C::Slip(!state.slip.get()));
            }
        }
        if !shown.quantize {
            return;
        }
        let beats = state.quantize.get();
        let text = if beats > 0.0 {
            format!("Q {}", widgets::beats(beats))
        } else {
            "Q".into()
        };
        let quantize = Pad::new(&text, p.tint("yellow"), beats > 0.0)
            .soft()
            .show(ui, vec2(BUTTON, BANKS));
        let quantize = quantize.on_hover_text(t(
            "Quantize: cues, loops and jumps on the beat. Right click: how much",
            "Quantize: cues, loops y saltos a ritmo. Clic derecho: cuánto",
        ));
        if quantize.clicked() {
            send(C::Quantize(if beats > 0.0 { 0.0 } else { 1.0 }));
        }
        quantize.context_menu(|ui| {
            for option in [0.25, 0.5, 1.0, 4.0] {
                let name = if option > 1.0 { "beats" } else { "beat" };
                let text = format!("{} {name}", widgets::beats(option));
                if ui.radio(beats == option, text).clicked() {
                    send(C::Quantize(option));
                    ui.close();
                }
            }
        });
    });
}

fn bank(ui: &mut egui::Ui, p: &Palette, state: &DeckState, bank: Bank, height: f32, send: &impl Fn(C)) -> Rect {
    ui.horizontal(|ui| {
        let size = cell(ui, LOOPS, height);
        let ready = state.grid().is_some();
        for (i, jump) in JUMPS.into_iter().enumerate() {
            let slot = (i + 1).to_string();
            match bank {
                Bank::Jump => {
                    let text = format!("{jump:+}");
                    let pad = Pad::new(&text, p.tint("sky"), false)
                        .enabled(ready)
                        .show(ui, size)
                        .on_hover_text(t(
                            "Beats. Right click: 8 times more",
                            "Beats. Clic derecho: 8 veces más",
                        ));
                    if pad.clicked() {
                        send(C::BeatJump(jump));
                    }
                    if pad.secondary_clicked() {
                        send(C::BeatJump(jump * FAR));
                    }
                }
                Bank::Slicer => {
                    let pad = Pad::new(&slot, p.tint("violet"), state.slice() == Some(i))
                        .enabled(ready && state.playing.get())
                        .show(ui, size)
                        .on_hover_text(t(
                            "Hold: repeats this beat of the bar while the track goes on",
                            "Mantener: repite este beat del compás mientras la canción sigue",
                        ));
                    held(ui, &pad, |down| send(C::Slice(i, 1.0, down)));
                }
                Bank::Roll => {
                    let text = widgets::beats(ROLLS[i]);
                    let pad = Pad::new(&text, p.tint("fuchsia"), state.slice() == Some(ROLL_SLOT + i))
                        .enabled(ready && state.playing.get())
                        .show(ui, size)
                        .on_hover_text(t(
                            "Hold: repeats these beats while the track goes on. With Shift, 4 times longer",
                            "Mantener: repite estos beats mientras la canción sigue. Con Shift, 4 veces más largo",
                        ));
                    let long = if ui.input(|i| i.modifiers.shift) { LONG } else { 1.0 };
                    held(ui, &pad, |down| send(C::Roll(i, ROLLS[i] * long, down)));
                }
                Bank::Flip => {
                    let count = state.flip_len();
                    let mode = state.flip_mode();
                    let note = if i == 0 && count > 0 {
                        format!("{count} {}", t("jumps", "saltos"))
                    } else {
                        String::new()
                    };
                    let (text, color, on, help, command) = match i {
                        0 => (
                            t("Record", "Grabar"),
                            "red",
                            mode == FlipMode::Recording,
                            t(
                                "Records every jump, loop and slice from now on, over the last ones",
                                "Graba cada salto, loop y slice desde ahora, sobre los anteriores",
                            ),
                            C::FlipRecord,
                        ),
                        1 => (
                            "Play",
                            "green",
                            mode == FlipMode::Playing,
                            t("Makes the jumps again", "Repite los saltos"),
                            C::FlipPlay,
                        ),
                        2 => (
                            "Auto",
                            "yellow",
                            state.flip_auto.get(),
                            t("Play it when the track loads", "Que suene al cargar la canción"),
                            C::FlipAuto(!state.flip_auto.get()),
                        ),
                        _ => (
                            t("Clear", "Borrar"),
                            "red",
                            false,
                            t("Forgets the jumps", "Olvida los saltos"),
                            C::FlipClear,
                        ),
                    };
                    let enabled = if i == 0 { state.track().is_some() } else { count > 0 };
                    let pad = Pad::new(text, p.tint(color), on).note(&note).enabled(enabled);
                    if pad.show(ui, size).on_hover_text(help).clicked() {
                        send(command);
                    }
                }
                _ => {
                    let saved = state.saved_loop(i);
                    let note = saved.zip(state.grid()).map(|((start, end), grid)| {
                        // Loops cut by hand are not a whole number of beats.
                        let beats = ((end - start) / grid.beat() * 100.0).round() / 100.0;
                        format!("{} beats", widgets::beats(beats))
                    });
                    let pad = Pad::new(&slot, p.tint("green"), saved.is_some())
                        .soft()
                        .note(note.as_deref().unwrap_or_default())
                        .enabled(ready || saved.is_some())
                        .show(ui, size)
                        .on_hover_text(t(
                            "Click: save the loop, or go to it. Right click: clear",
                            "Clic: guardar el loop, o ir a él. Clic derecho: borrar",
                        ));
                    if pad.clicked() {
                        send(C::SavedLoop(i));
                    }
                    if pad.secondary_clicked() {
                        send(C::ClearLoop(i));
                    }
                }
            }
        }
    })
    .response
    .rect
}

/// Without stems any of the pads makes them, and the row fills up as they come.
fn stems(ui: &mut egui::Ui, p: &Palette, state: &DeckState, jobs: &Jobs, height: f32, send: &impl Fn(C)) -> Rect {
    let ready = state.has_stems.get();
    let track = state.track();
    let progress = track.filter(|_| !ready).and_then(|id| jobs.separating(id));
    let percent = |v: f32| format!("{:.0} %", v * 100.0);
    let (help, done) = match progress {
        _ if ready => (
            t("Click: mute. Right click: solo", "Clic: silenciar. Clic derecho: solo").into(),
            0.0,
        ),
        None => (
            t(
                "Click: split vocals, melody, bass and drums. The first time it downloads the model (166 MB)",
                "Clic: separar voz, melodía, bajo y batería. La primera vez descarga el modelo (166 MB)",
            )
            .into(),
            0.0,
        ),
        Some(Progress::Waiting) => (t("Stems queued", "Stems en cola").into(), 0.0),
        Some(Progress::Downloading(v)) => (
            format!("{} {}", t("Downloading model", "Descargando el modelo"), percent(v)),
            v,
        ),
        Some(Progress::Separating(v)) => (
            format!("{} {}", t("Splitting stems", "Separando los stems"), percent(v)),
            v,
        ),
    };
    ui.horizontal(|ui| {
        let size = cell(ui, STEMS, height);
        for (i, stem) in PAD_STEMS.into_iter().enumerate() {
            let muted = state.muted[stem].get();
            let color = p.tint(STEM_COLORS[stem]);
            let pad = Pad::new(stem_name(stem), color, ready && !muted).soft();
            let pad = pad.enabled(track.is_some() && progress.is_none()).show(ui, size);
            let filled = (done * STEMS as f32 - i as f32).clamp(0.0, 1.0);
            let bar = Rect::from_min_size(pad.rect.min, vec2(size.x * filled, size.y));
            ui.painter().rect_filled(bar, 6, color.gamma_multiply(0.22));
            let pad = pad.on_hover_text(&help);
            match track {
                Some(id) if !ready && pad.clicked() => jobs.separate(id),
                _ if ready && pad.clicked() => send(C::Mute(stem, !muted)),
                _ if ready && pad.secondary_clicked() => send(C::Solo(stem)),
                _ => {}
            }
        }
    })
    .response
    .rect
}

fn effects(ui: &mut egui::Ui, p: &Palette, state: &DeckState, height: f32, send: &impl Fn(C)) -> Rect {
    ui.horizontal(|ui| {
        let size = cell(ui, FX_NAMES.len() + 1, height);
        for (i, name) in FX_NAMES.iter().enumerate() {
            let on = state.fx[i].get();
            let echo = i == 0;
            let beats = state.echo_beats.get();
            let note = if echo { widgets::beats(beats) } else { String::new() };
            let pad = Pad::new(name, p.tint("indigo"), on).note(&note).show(ui, size);
            let pad = pad.on_hover_text(t("Right click: how much", "Clic derecho: cuánto"));
            if pad.clicked() {
                send(C::Fx(i, !on));
            }
            Popup::context_menu(&pad)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    let mut amount = state.fx_amount[i].get() * 100.0;
                    let slider = egui::Slider::new(&mut amount, 0.0..=100.0)
                        .fixed_decimals(0)
                        .suffix(" %");
                    if ui.add(slider.text(t("Amount", "Cantidad"))).changed() {
                        send(C::FxAmount(i, amount / 100.0));
                    }
                    if !echo {
                        return;
                    }
                    ui.horizontal(|ui| {
                        for (option, text) in [(0.25, "1/4"), (0.5, "1/2"), (0.75, "3/4"), (1.0, "1 beat")] {
                            if ui.radio(beats == option, text).clicked() {
                                send(C::EchoBeats(option));
                            }
                        }
                    });
                });
        }
        let target = state.fx_target();
        let text = target.map_or(t("FX: all", "FX: todo"), stem_name);
        let pad = Pad::new(text, p.tint("indigo"), target.is_some()).show(ui, size);
        if pad
            .on_hover_text(t("Stem sent to the effects", "Stem que pasa por los efectos"))
            .clicked()
        {
            send(C::FxTarget(next_target(target)));
        }
    })
    .response
    .rect
}

/// `keys` are the one of the track and the one that sounds on the other deck.
fn tempo(
    ui: &mut egui::Ui,
    p: &Palette,
    state: &DeckState,
    panel: &Panel,
    keys: Option<(Key, Key)>,
    send: &impl Fn(C),
) {
    const KEY: f32 = 22.0;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, GAP);
        let range = panel.tempo_range();
        let value = panel.tempo_fader(state.tempo.get()) as f32;
        let (rect, _) = ui.allocate_exact_size(vec2(TEMPO, 12.0), Sense::hover());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            format!("±{:.0}%", range * 100.0),
            FontId::proportional(10.0),
            p.muted,
        );
        let size = vec2(TEMPO, ROWS - 12.0 - KEY - 2.0 * GAP);
        if let Some(v) = widgets::fader(ui, p, "Tempo", value, 0.5, size, 10) {
            send(C::Tempo(panel.tempo(f64::from(v))));
        }
        let shift = state.key_shift();
        let text = if shift == 0 { "KEY".into() } else { format!("{shift:+}") };
        let lock = Pad::new(&text, p.tint("sky"), state.key_lock.get()).soft();
        let lock = lock.show(ui, vec2(TEMPO, KEY)).on_hover_text(t(
            "Key lock: the tempo does not change the pitch. Right click: move the key",
            "Key lock: el tempo no cambia el tono. Clic derecho: mover el tono",
        ));
        if lock.clicked() {
            send(C::KeyLock(!state.key_lock.get()));
        }
        Popup::context_menu(&lock)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.horizontal(|ui| {
                    if ui.button("-1").clicked() {
                        send(C::KeyShift(shift - 1));
                    }
                    ui.label(format!("{shift:+} {}", t("semitones", "semitonos")));
                    if ui.button("+1").clicked() {
                        send(C::KeyShift(shift + 1));
                    }
                });
                let matching = egui::Button::new(t("Match the other deck", "Encajar con el otro deck"));
                if ui.add_enabled(keys.is_some(), matching).clicked()
                    && let Some((ours, theirs)) = keys
                {
                    send(C::KeyLock(true));
                    send(C::KeyShift(ours.shift_to(theirs)));
                }
                if ui.button(t("Original key", "Tono original")).clicked() {
                    send(C::KeyShift(0));
                }
            });
    });
}

/// Amounts of the effects and beats of the echo, in one line of text.
pub fn fx_text(state: &DeckState) -> String {
    let [a, b, c] = state.fx_amount.each_ref().map(|a| a.get());
    format!("{a} {b} {c} {}", state.echo_beats.get())
}

pub fn parse_fx(text: &str) -> Option<Vec<C>> {
    let parts: Option<Vec<f32>> = text.split(' ').map(|v| v.parse().ok()).collect();
    let (beats, amounts) = parts.as_deref()?.split_last().filter(|p| p.1.len() == FX_NAMES.len())?;
    let amounts = amounts.iter().enumerate().map(|(i, a)| C::FxAmount(i, *a));
    Some(amounts.chain([C::EchoBeats(f64::from(*beats))]).collect())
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
    fn assistant_shows_half_and_double() {
        assert_eq!(half_and_double(174.5, 2), ["87.25", "349.00"]);
        assert_eq!(half_and_double(174.5, 0), ["87", "349"]);
    }

    #[test]
    fn rows_fill_the_deck() {
        assert_eq!(row_height(true, true, true), ROW);
        for (loops, pads, banks) in [(false, true, true), (true, true, false), (false, true, false)] {
            let rows = if loops { 4.0 } else { 3.0 };
            let used = TRANSPORT + rows * (row_height(loops, pads, banks) + GAP);
            let used = used + if banks { BANKS + GAP } else { 0.0 };
            assert!(row_height(loops, pads, banks) > ROW && (used - ROWS).abs() < 0.01);
        }
    }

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
    fn hand_moves_the_track_or_its_grid() {
        let path = std::env::temp_dir().join(format!("rust-dj-grid-{}.db", std::process::id()));
        let library = Library::open(&path).unwrap();
        let id = library.add(std::path::Path::new("a.wav"), &Default::default()).unwrap();
        let grid = Grid { bpm: 120.0, first: 0.5 };
        library.set_grid(id, grid).unwrap();
        let (mut engine, remote) = rust_dj_core::engine::Engine::new(8000);
        let audio = rust_dj_core::deck::Audio::new(1000, vec![[0.0; 2]; 60_000]);
        let track = rust_dj_core::deck::Track {
            id,
            audio,
            grid: Some(grid),
            cues: Default::default(),
            loops: Default::default(),
            flip: vec![],
            flip_auto: false,
            loudness: None,
        };
        remote.deck(0, C::Load(Some(Arc::new(track))));
        let state = &remote.state.decks[0];
        let mut view = DeckView::default();
        let mut run = || engine.process(&mut [0.0; 1600], 2);
        run();
        view.update(state, &library, 1).unwrap();
        let hand = |seconds, done| wave::Drag {
            seconds,
            at: 10.0,
            done,
        };
        assert!(!view.drag(&remote, 0, &library, &hand(-2.0, false), false).unwrap());
        run();
        run();
        assert!((state.position.get() - 2.5).abs() < 1e-6 && state.grid() == Some(grid));
        // Several steps before the engine sees any of them.
        view.editing = true;
        for _ in 0..3 {
            assert!(!view.drag(&remote, 0, &library, &hand(0.01, false), false).unwrap());
        }
        assert!(view.drag(&remote, 0, &library, &hand(0.0, true), false).unwrap());
        run();
        let moved = state.grid().unwrap();
        assert!((moved.first - 0.53).abs() < 1e-9 && moved.bpm == 120.0);
        assert_eq!(library.track(id).unwrap().grid, Some(moved));
        // Shift stretches it.
        assert!(view.drag(&remote, 0, &library, &hand(0.1, true), true).unwrap());
        run();
        assert!(state.grid().unwrap().bpm < 119.0);
        drop(library);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn effect_settings_round_trip() {
        let (mut engine, remote) = rust_dj_core::engine::Engine::new(8000);
        let mut run = || engine.process(&mut [0.0; 160], 2);
        for command in parse_fx("0.25 1 0.5 0.75").unwrap() {
            remote.deck(1, command);
        }
        run();
        assert_eq!(fx_text(&remote.state.decks[1]), "0.25 1 0.5 0.75");
        assert_eq!(fx_text(&remote.state.decks[0]), "0.5 0.5 0.5 0.5");
        assert!(parse_fx("").is_none() && parse_fx("1 2").is_none());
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
