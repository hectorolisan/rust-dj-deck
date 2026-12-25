use crate::deck_view::{self, DeckView};
use crate::i18n::{self, t};
use crate::library_view::{Action, LibraryView, Playing};
use crate::mapping_view;
use crate::mixer_view::{self, SampleAction};
use crate::plays::{self, Plays};
use crate::settings::Shown;
use crate::theme::Palette;
use crate::video_view::VideoView;
use crate::wave::{self, View};
use crate::widgets::{self, Icon, card};
use crate::{credit, files, settings, theme, wave_gl};
use eframe::egui::{self, Key, Popup, PopupCloseBehavior, RichText, ThemePreference, vec2};
use rust_dj_core::controller::{Bank, Controller, Event, Panel, TEMPO_RANGES};
use rust_dj_core::deck::FlipMode;
use rust_dj_core::engine::{Command, Crossfade, DECKS, DeckCommand, Remote, SAMPLES};
use rust_dj_core::jobs::Jobs;
use rust_dj_core::library::Library;
use rust_dj_core::output::{self, Output};
use rust_dj_core::recorder::Recorder;
use rust_dj_core::sounds;
use rust_dj_core::{decode, import};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// How long a message stays.
const TOAST: Duration = Duration::from_secs(5);
/// Errors that are remembered.
const ERRORS: usize = 200;
/// Between looks at the settings that change outside of the panel, like the ones of the mixer.
const SAVE_EVERY: Duration = Duration::from_secs(1);
/// Between attempts to get the sound back.
const RETRY: Duration = Duration::from_secs(2);
/// Without anything moving, how often it looks for what changes by itself: messages, the clock of a recording...
const IDLE: Duration = Duration::from_millis(500);

pub struct App {
    settings_open: bool,
    midi_open: bool,
    /// Revision of the mapping that is saved.
    midi_saved: u64,
    output: Output,
    /// Chosen output, empty for the one of the system.
    device: String,
    devices: Vec<String>,
    retried: Instant,
    remote: Arc<Remote>,
    library: Arc<Library>,
    jobs: Arc<Jobs>,
    panel: Arc<Panel>,
    controller: Controller,
    connected: bool,
    arrival: Option<Instant>,
    events: Receiver<Event>,
    decks: [DeckView; DECKS],
    view: View,
    shown: Shown,
    menu_width: f32,
    video: VideoView,
    /// Seconds that the waveforms show.
    reach: f64,
    browser: LibraryView,
    samples: [String; SAMPLES],
    recorder: Option<Recorder>,
    plays: Plays,
    /// Last look at what is heard.
    heard_at: Instant,
    /// The library takes the place of the decks.
    expanded: bool,
    toast: Option<(String, Instant)>,
    /// What went wrong since the app started, the last one at the end.
    errors: Vec<String>,
    /// Settings of the mixer and the decks as they are in the library.
    saved: HashMap<String, String>,
    saved_at: Instant,
}

fn data_dir() -> PathBuf {
    std::env::var_os("RUST_DJ_DATA").map(PathBuf::from).unwrap_or_else(|| {
        directories::ProjectDirs::from("dev", "hectorolisan", "rust-dj-deck")
            .map_or_else(std::env::temp_dir, |d| d.data_dir().to_path_buf())
    })
}

/// Panel under a button of the menu, against the right edge, in line with the cards.
fn drop_panel(
    button: &egui::Response,
    p: &Palette,
    edge: f32,
    width: f32,
    open: &mut bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    let margin = egui::Margin {
        bottom: 10,
        ..14.into()
    };
    let frame = egui::Frame::popup(&button.ctx.global_style())
        .inner_margin(margin)
        .corner_radius(12);
    let corner = egui::pos2(edge, button.rect.bottom());
    // Not in the memory of egui, which has room for a single popup: a selector inside needs it.
    Popup::menu(button)
        .anchor(egui::Rect::from_min_max(button.rect.min, corner))
        .align(egui::RectAlign::BOTTOM_END)
        .open_bool(open)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(frame.stroke(egui::Stroke::new(1.0, p.border)))
        .gap(8.0)
        .show(|ui| {
            ui.set_width(width);
            add(ui);
        });
}

/// As a clock.
pub fn elapsed(seconds: u64) -> String {
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// Name on the pad of a sample.
fn stem_of(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> rust_dj_core::Result<Self> {
        theme::install(&cc.egui_ctx);
        if let Some(Err(e)) = cc.gl.as_deref().map(wave_gl::install) {
            eprintln!("waveforms without the graphics card: {e}");
        }
        let data = data_dir();
        let library = Arc::new(Library::open(&data.join("library.db"))?);
        cc.egui_ctx.set_theme(theme::preference(&library.setting("theme")));
        i18n::set(&library.setting("language"));
        let device = library.setting("output");
        let output = Output::open(&device);
        let remote = output.remote.clone();
        let panel = Arc::new(Panel::default());
        if let Ok(range) = library.setting("tempo_range").parse()
            && TEMPO_RANGES.contains(&range)
        {
            panel.set_tempo_range(range);
        }
        panel.set_tempo_reverse(library.setting("tempo_reverse") != "false");
        panel.mapping.read(&library.setting("midi"));
        let view = library.setting("wave_view").parse::<usize>().unwrap_or(0);
        let view = View::ALL.get(view).copied().unwrap_or_default();
        let reach = library.setting("wave_reach").parse().unwrap_or(wave::REACH);
        let midi_saved = panel.mapping.revision();
        for deck in 0..DECKS {
            remote.deck(
                deck,
                DeckCommand::KeyLock(library.setting(&format!("key_lock.{deck}")) == "true"),
            );
            if let Ok(beats) = library.setting(&format!("quantize.{deck}")).parse() {
                remote.deck(deck, DeckCommand::Quantize(beats));
            }
            if let Some(motor) = deck_view::parse_motor(&library.setting(&format!("motor.{deck}"))) {
                remote.deck(deck, DeckCommand::Motor(motor));
            }
            for command in deck_view::parse_fx(&library.setting(&format!("fx.{deck}"))).unwrap_or_default() {
                remote.deck(deck, command);
            }
        }
        if let Some(fade) = settings::parse_crossfade(&library.setting("crossfader")) {
            remote.send(Command::Crossfade(fade));
        }
        remote.send(Command::AutoGain(library.setting("auto_gain") != "false"));
        if let Ok(mix) = library.setting("cue_mix").parse() {
            remote.send(Command::CueMix(mix));
        }
        remote.send(Command::SplitCue(library.setting("split_cue") == "true"));
        for i in 0..SAMPLES {
            if let Some(mode) = mixer_view::parse_sample(&library.setting(&format!("sample_mode.{i}"))) {
                remote.send(Command::SampleMode(i, mode));
            }
        }
        if let Ok(mode) = library.setting("sync").parse::<u32>() {
            remote.send(Command::SyncMode(mode.into()));
        }
        let (tx, events) = channel();
        let ctx = cc.egui_ctx.clone();
        remote.on_change(move || ctx.request_repaint());
        let controller = Controller::start(remote.clone(), panel.clone(), tx);
        let jobs = Jobs::new(library.clone(), remote.clone(), &data);
        jobs.stems_on_load
            .store(library.setting("stems_on_load") == "true", Relaxed);
        let mut app = Self {
            settings_open: false,
            midi_open: false,
            midi_saved,
            output,
            device,
            devices: vec![],
            retried: Instant::now(),
            remote,
            library,
            jobs,
            panel,
            controller,
            connected: false,
            arrival: None,
            events,
            decks: Default::default(),
            view,
            shown: Shown::default(),
            menu_width: 0.0,
            video: Default::default(),
            reach,
            browser: LibraryView::new(),
            samples: Default::default(),
            recorder: None,
            plays: Plays::default(),
            heard_at: Instant::now(),
            expanded: false,
            toast: None,
            errors: vec![],
            saved: HashMap::new(),
            saved_at: Instant::now(),
        };
        app.show(Shown::parse(&app.library.setting("shown")));
        for i in 0..SAMPLES {
            match app.library.saved(&format!("sample.{i}")) {
                Some(path) if !path.is_empty() => app.load_sample(i, path),
                // The user left this pad empty.
                Some(_) => {}
                None => app.default_sample(i),
            }
        }
        Ok(app)
    }

    fn check<T>(&mut self, result: rust_dj_core::Result<T>) -> Option<T> {
        result.map_err(|e| self.fail(e.to_string())).ok()
    }

    /// Tells an error, and keeps it in the list.
    fn fail(&mut self, error: String) {
        if self.errors.len() == ERRORS {
            self.errors.remove(0);
        }
        self.errors.push(error.clone());
        self.toast = Some((error, Instant::now()));
    }

    /// Settings that change with the engine or the board, not only in their panel.
    fn mixer_settings(&self) -> Vec<(String, String)> {
        let state = &self.remote.state;
        let mut all = vec![
            ("crossfader".into(), settings::crossfade_text(&state.crossfade())),
            ("wave_view".into(), (self.view as usize).to_string()),
            ("wave_reach".into(), self.reach.to_string()),
            ("sync".into(), (state.sync() as u32).to_string()),
            ("auto_gain".into(), state.auto_gain.get().to_string()),
            ("cue_mix".into(), state.cue_mix.get().to_string()),
            ("split_cue".into(), state.split_cue.get().to_string()),
        ];
        for (d, deck) in state.decks.iter().enumerate() {
            all.push((format!("key_lock.{d}"), deck.key_lock.get().to_string()));
            all.push((format!("quantize.{d}"), deck.quantize.get().to_string()));
            all.push((format!("motor.{d}"), deck_view::motor_text(&deck.motor())));
            all.push((format!("fx.{d}"), deck_view::fx_text(deck)));
        }
        for i in 0..SAMPLES {
            let mode = mixer_view::sample_text(&state.sample_mode(i));
            all.push((format!("sample_mode.{i}"), mode));
        }
        all
    }

    /// Saves them as they change: a crash must not lose them.
    fn save_mixer(&mut self) {
        // Until the engine has read the saved ones, it only has the defaults.
        if self.remote.pending() {
            return;
        }
        self.saved_at = Instant::now();
        for (key, value) in self.mixer_settings() {
            if self.saved.get(&key) != Some(&value) {
                let done = self.library.set_setting(&key, &value);
                self.check(done);
                self.saved.insert(key, value);
            }
        }
    }

    /// Button with everything that went wrong.
    fn error_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let count = self.errors.len();
        let word = if count == 1 { "error" } else { t("errors", "errores") };
        let text = RichText::new(format!("{count} {word}")).small().color(p.tint("red"));
        let button = ui.button(text);
        Popup::menu(&button)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(520.0);
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for error in self.errors.iter().rev() {
                        ui.add(egui::Label::new(RichText::new(error).small()).wrap());
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button(t("Copy", "Copiar")).clicked() {
                        ui.ctx().copy_text(self.errors.join("\n"));
                    }
                    if ui.button(t("Clear", "Borrar")).clicked() {
                        self.errors.clear();
                    }
                });
            });
    }

    fn load_sample(&mut self, i: usize, path: String) {
        self.samples[i] = stem_of(&path);
        let (remote, jobs) = (self.remote.clone(), self.jobs.clone());
        std::thread::spawn(move || match decode::decode(Path::new(&path)) {
            Ok(sound) => remote.send(Command::LoadSample(i, Some(Arc::new(sound)))),
            Err(e) => jobs.fail(format!("{path}: {e}")),
        });
    }

    fn default_sample(&mut self, i: usize) {
        let Some((name, make)) = sounds::SOUNDS.get(i) else {
            return;
        };
        self.samples[i] = (*name).into();
        let remote = self.remote.clone();
        std::thread::spawn(move || remote.send(Command::LoadSample(i, Some(Arc::new(make())))));
    }

    fn sample(&mut self, action: SampleAction) {
        let (i, path) = match action {
            SampleAction::Clear(i) => {
                self.samples[i].clear();
                self.remote.send(Command::LoadSample(i, None));
                (i, String::new())
            }
            SampleAction::Pick(i) => {
                let files = rfd::FileDialog::new().add_filter("audio", &decode::extensions());
                let Some(path) = files.pick_file().and_then(|p| p.to_str().map(String::from)) else {
                    return;
                };
                self.load_sample(i, path.clone());
                (i, path)
            }
        };
        let saved = self.library.set_setting(&format!("sample.{i}"), &path);
        self.check(saved);
    }

    /// Where the sets go: the music folder of the user unless they chose another.
    fn recordings(&self) -> PathBuf {
        let chosen = self.library.setting("recordings");
        if !chosen.is_empty() {
            return chosen.into();
        }
        let music = directories::UserDirs::new().and_then(|d| d.audio_dir().map(Path::to_owned));
        music.unwrap_or_else(data_dir).join("Rust DJ Deck")
    }

    fn record(&mut self) {
        if let Some(recorder) = self.recorder.take() {
            let name = recorder
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            drop(recorder);
            let text = if self.remote.state.record_gap.get() {
                t(
                    "Saved, but the disk was slow and some sound is missing",
                    "Guardado, pero el disco iba lento y falta algo de sonido",
                )
            } else {
                t("Set saved", "Set guardado")
            };
            self.toast = Some((format!("{text}: {name}"), Instant::now()));
            return;
        }
        let folder = self.recordings();
        let started = self
            .library
            .now()
            .and_then(|name| Recorder::start(self.remote.clone(), &folder, &name));
        self.recorder = self.check(started);
        // What was already on when the recording started.
        for (d, (_, heard)) in self.heard().into_iter().enumerate() {
            if let Some(id) = self.plays.counted(d).filter(|_| heard) {
                self.list_track(id, 0.0);
            }
        }
    }

    /// Track of each deck, and whether the people hear it.
    fn heard(&self) -> [(Option<i64>, bool); DECKS] {
        let state = &self.remote.state;
        let gains = state.crossfade().gains(state.crossfader.get());
        std::array::from_fn(|d| {
            let deck = &state.decks[d];
            let level = deck.volume.get() * gains[d];
            (deck.track(), deck.playing.get() && level > 0.05)
        })
    }

    /// Keeps the history, and the list of tracks next to the recording.
    fn watch_plays(&mut self) {
        let dt = self.heard_at.elapsed().as_secs_f64();
        self.heard_at = Instant::now();
        for (id, ago) in self.plays.update(self.heard(), dt) {
            let saved = self.library.add_play(id);
            self.check(saved);
            self.jobs.touch();
            self.list_track(id, ago);
        }
    }

    /// Writes a track that came in `ago` seconds ago in the list of the recording, if there is one.
    fn list_track(&mut self, id: i64, ago: f64) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        let (path, now) = (recorder.path.with_extension("txt"), recorder.seconds() as f64);
        let written = self.library.track(id).and_then(|row| {
            let line = plays::line(now - ago, &row.artist, &row.title);
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
            Ok(file.write_all(line.as_bytes())?)
        });
        self.check(written);
    }

    fn record_button(&mut self, ui: &mut egui::Ui) {
        let text = self
            .recorder
            .as_ref()
            .map_or_else(|| t("Record", "Grabar").to_owned(), |r| elapsed(r.seconds()));
        let button = widgets::menu(ui, Icon::Record, &text, self.recorder.is_some());
        let help = t(
            "Saves the mix to a WAV file. Right click: the folder",
            "Guarda la mezcla en un archivo WAV. Clic derecho: la carpeta",
        );
        let button = button.on_hover_text(help);
        if button.clicked() {
            self.record();
        }
        button.context_menu(|ui| {
            if ui.button(t("Show the recordings", "Mostrar las grabaciones")).clicked() {
                let folder = self.recordings();
                let shown = std::fs::create_dir_all(&folder)
                    .map_err(Into::into)
                    .and_then(|()| files::open(&folder));
                self.check(shown);
            }
            if ui.button(t("Change the folder", "Cambiar la carpeta")).clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                let saved = self.library.set_setting("recordings", &folder.to_string_lossy());
                self.check(saved);
            }
        });
    }

    fn load(&mut self, deck: usize, id: i64) {
        if self.remote.state.decks[deck].playing.get() {
            let text = t(
                "The deck is playing: stop it before loading another track",
                "El deck está sonando: hay que pararlo antes de cargar otra canción",
            );
            self.toast = Some((text.into(), Instant::now()));
            return;
        }
        self.jobs.load(deck, id);
    }

    /// The deck that is heard, to look for tracks that go with it.
    fn playing(&self) -> Playing {
        let state = &self.remote.state;
        let heard = |d: &usize| state.decks[*d].playing.get();
        let loaded = |d: &usize| state.decks[*d].track().is_some();
        let Some(d) = (0..DECKS).find(heard).or_else(|| (0..DECKS).find(loaded)) else {
            return Playing::default();
        };
        Playing {
            key: self.decks[d].key(&state.decks[d]),
            bpm: state.decks[d].grid().map(|g| g.bpm * state.decks[d].tempo.get()),
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Load(deck) => {
                if let Some(id) = self.browser.selected().map(|r| r.id) {
                    self.load(deck, id);
                }
            }
            Event::Unload(deck) => {
                if !self.remote.state.decks[deck].playing.get() {
                    self.remote.deck(deck, DeckCommand::Load(None));
                }
            }
            Event::Separate(deck) => {
                if let Some(id) = self.remote.state.decks[deck].track() {
                    self.jobs.separate(id);
                }
            }
            Event::Assist => self.panel.set_assist(!self.panel.assist()),
            Event::Expand => self.expanded = !self.expanded,
            other => self.browser.control(other),
        }
    }

    /// Keeps the sound alive when a device comes or goes.
    fn watch_output(&mut self) {
        let plugged = self.controller.connected();
        let arrived = plugged && !self.connected;
        self.connected = plugged;
        let lost = self.output.lost() && self.retried.elapsed() > RETRY;
        if arrived {
            // Its sound card takes a bit longer than its controls.
            self.arrival = Some(Instant::now());
        }
        let back = self.arrival.is_some_and(|at| at.elapsed() > RETRY);
        if back {
            self.arrival = None;
        }
        let missing = !self.device.is_empty() && self.output.name != self.device;
        if lost || back && missing {
            self.retried = Instant::now();
            let _ = self.output.switch(&self.device);
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            self.browser.focus_search();
        }
        if ctx.text_edit_focused() {
            return;
        }
        let library = self.library.clone();
        let moved = self.browser.keys(ctx, &library);
        self.check(moved);
        let keys = [(Key::Z, Key::X, Key::C, Key::V), (Key::B, Key::N, Key::M, Key::Comma)];
        for (deck, (load, cue, play, sync)) in keys.into_iter().enumerate() {
            let (down, up) = ctx.input(|i| (i.key_pressed(cue), i.key_released(cue)));
            if down {
                self.remote.deck(deck, DeckCommand::Cue(true));
            }
            if up {
                self.remote.deck(deck, DeckCommand::Cue(false));
            }
            if ctx.input(|i| i.key_pressed(play)) {
                self.remote.deck(deck, DeckCommand::PlayPause);
            }
            if ctx.input(|i| i.key_pressed(sync)) {
                self.remote.deck(deck, DeckCommand::Sync);
            }
            if ctx.input(|i| i.key_pressed(load)) {
                self.event(Event::Load(deck));
            }
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Rust DJ Deck").font(egui::FontId::new(16.0, theme::pixel())));
            let (text, color) = if self.controller.connected() {
                ("● Inpulse 200 MK2", p.tint("green"))
            } else {
                (t("○ No controller", "○ Sin controladora"), p.muted)
            };
            ui.label(RichText::new(text).small().color(color));
            let toast = self.toast.as_ref().filter(|(_, at)| at.elapsed() < TOAST);
            let (text, color) = if self.output.lost() {
                (t("No audio output", "Sin salida de audio").to_owned(), p.tint("red"))
            } else {
                let phones = if self.output.phones {
                    t(" · headphones on 3-4", " · auriculares en 3-4")
                } else {
                    ""
                };
                (format!("{}{phones}", self.output.name), p.muted)
            };
            let busy = if self.jobs.busy() { 80.0 } else { 0.0 };
            // A message takes its place. The rest is for the menu, as wide as it was in the last frame.
            let room = ui.available_width() - self.menu_width - busy - 2.0 * ui.spacing().item_spacing.x;
            if toast.is_none() && room > 0.0 {
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    let label = egui::Label::new(RichText::new(&text).small().color(color)).truncate();
                    ui.add(label).on_hover_text(&text);
                });
            }
            if self.jobs.busy() {
                ui.label(RichText::new(t("Analyzing...", "Analizando...")).small().color(p.brand));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
                let icon = if full { Icon::Window } else { Icon::Fullscreen };
                if widgets::menu(ui, icon, t("Full screen", "Pantalla completa"), full).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                }
                let button = widgets::menu(ui, Icon::Settings, t("Settings", "Ajustes"), self.settings_open);
                if button.clicked() {
                    self.devices = output::devices();
                    self.settings_open = !self.settings_open;
                }
                let edge = ui.max_rect().right();
                let mut open = self.settings_open;
                // Side by side when they do not fit one over the other.
                let low = ui.ctx().content_rect().height() < 910.0;
                let width = if low {
                    2.0 * settings::WIDTH + 16.0
                } else {
                    settings::WIDTH
                };
                drop_panel(&button, p, edge, width, &mut open, |ui| {
                    if low {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        ui.columns_const(|[left, right]| {
                            self.deck_settings(left, p);
                            self.mix_settings(right, p);
                        });
                    } else {
                        self.deck_settings(ui, p);
                        self.mix_settings(ui, p);
                    }
                    credit::show(ui, p);
                });
                self.settings_open = open;
                let button = widgets::menu(ui, Icon::Midi, "MIDI", self.midi_open);
                if button.clicked() {
                    self.midi_open = !self.midi_open;
                }
                let was = self.midi_open;
                drop_panel(&button, p, edge, mapping_view::WIDTH, &mut self.midi_open, |ui| {
                    mapping_view::show(ui, p, &self.panel.mapping);
                });
                if was && !self.midi_open {
                    self.panel.mapping.learn(None);
                }
                if widgets::menu(ui, Icon::Library, t("Library", "Librería"), self.expanded).clicked() {
                    self.expanded = !self.expanded;
                }
                let assist = self.panel.assist();
                let help = t(
                    "Only tracks that match in key and tempo",
                    "Solo canciones que encajan en tono y tempo",
                );
                let button = widgets::menu(ui, Icon::Assistant, t("Assistant", "Asistente"), assist);
                if button.on_hover_text(help).clicked() {
                    self.panel.set_assist(!assist);
                }
                // Only when there is something to see.
                let video = self
                    .decks
                    .iter()
                    .filter_map(|d| d.loaded.as_ref())
                    .any(|l| l.video.is_some());
                if (video || self.video.open) && widgets::menu(ui, Icon::Video, "Video", self.video.open).clicked() {
                    self.video.open = !self.video.open;
                }
                self.record_button(ui);
                if !self.errors.is_empty() {
                    self.error_list(ui, p);
                }
                self.menu_width = ui.min_rect().width();
                if let Some((text, at)) = &self.toast
                    && at.elapsed() < TOAST
                {
                    ui.add(egui::Label::new(RichText::new(text).small().color(p.tint("amber"))).truncate());
                }
            });
        });
    }

    /// Shows and hides parts of the decks. What cannot be seen is off.
    fn show(&mut self, shown: Shown) {
        for (bank, on) in Bank::ALL[1..].iter().zip(shown.modes) {
            self.panel.turn_bank(*bank, on);
        }
        if !shown.quantize {
            for d in 0..DECKS {
                self.remote.deck(d, DeckCommand::Quantize(0.0));
            }
        }
        if !shown.slip {
            for d in 0..DECKS {
                self.remote.deck(d, DeckCommand::Slip(false));
            }
        }
        if !shown.views[self.view as usize] {
            let first = shown.views.iter().position(|on| *on).unwrap_or(0);
            self.view = View::ALL[first];
        }
        self.shown = shown;
    }

    fn deck_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        settings::section(
            ui,
            p,
            t("Audio output", "Salida de audio"),
            t("Where the mix plays", "Por dónde suena la mezcla"),
            |ui| {
                if let Some(name) = settings::output(ui, p, &self.device, &self.devices) {
                    self.device = name;
                    let switched = self.output.switch(&self.device);
                    self.check(switched);
                    let saved = self.library.set_setting("output", &self.device);
                    self.check(saved);
                }
            },
        );
        settings::section(ui, p, "Decks", "", |ui| {
            let old = (self.panel.tempo_range() * 100.0).round() as u32;
            let mut range = old;
            let texts = TEMPO_RANGES.map(|r| (r, format!("±{r}%")));
            let options = texts.each_ref().map(|(r, text)| (*r, text.as_str()));
            settings::choice(ui, p, t("Tempo range", "Rango del tempo"), &options, &mut range);
            if range != old {
                self.panel.set_tempo_range(range);
                let saved = self.library.set_setting("tempo_range", &range.to_string());
                self.check(saved);
            }
            let old = self.panel.tempo_reverse();
            let mut reverse = old;
            let options = [
                (true, t("Down is faster", "Bajar acelera")),
                (false, t("Up is faster", "Subir acelera")),
            ];
            settings::choice(ui, p, t("Tempo fader", "Fader de tempo"), &options, &mut reverse);
            if reverse != old {
                self.panel.set_tempo_reverse(reverse);
                let saved = self.library.set_setting("tempo_reverse", &reverse.to_string());
                self.check(saved);
            }
            let old = self.remote.state.auto_gain.get();
            let mut auto = old;
            settings::checks(
                ui,
                [(
                    t("Every track equally loud", "Todas las canciones igual de altas"),
                    &mut auto,
                )],
            );
            if auto != old {
                self.remote.send(Command::AutoGain(auto));
            }
            let old = self.jobs.stems_on_load.load(Relaxed);
            let mut stems = old;
            settings::checks(
                ui,
                [(
                    t(
                        "Make the stems when a track loads",
                        "Preparar los stems al cargar una canción",
                    ),
                    &mut stems,
                )],
            );
            if stems != old {
                self.jobs.stems_on_load.store(stems, Relaxed);
                let saved = self.library.set_setting("stems_on_load", &stems.to_string());
                self.check(saved);
            }
        });
        settings::section(
            ui,
            p,
            t("On screen", "En pantalla"),
            t(
                "What the decks and the library show",
                "Lo que muestran los decks y la librería",
            ),
            |ui| {
                let mut shown = self.shown;
                settings::shown(ui, p, &mut shown);
                if shown != self.shown {
                    self.show(shown);
                    let saved = self.library.set_setting("shown", &shown.text());
                    self.check(saved);
                }
            },
        );
    }

    fn mix_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        settings::section(
            ui,
            p,
            "Crossfader",
            match self.remote.state.crossfade() {
                Crossfade { power: true, .. } => t("One gives way to the other", "Uno deja paso al otro"),
                Crossfade { speed: 0.5.., .. } => t("Both in full in the middle", "Los dos enteros en el centro"),
                _ => t("From one deck to the other", "De un deck al otro"),
            },
            |ui| {
                settings::crossfader(ui, p, &self.remote);
            },
        );
        settings::section(
            ui,
            p,
            t("Vinyl brake", "Freno de vinilo"),
            t("Stop and start like a turntable", "Para y arranca como un plato"),
            |ui| {
                settings::motor(ui, p, &self.remote);
            },
        );
        settings::section(ui, p, t("Appearance", "Apariencia"), "", |ui| {
            let old = ui.ctx().options(|o| o.theme_preference);
            let mut theme = old;
            let options = [
                (ThemePreference::System, t("System", "Sistema")),
                (ThemePreference::Light, t("Light", "Claro")),
                (ThemePreference::Dark, t("Dark", "Oscuro")),
            ];
            settings::choice(ui, p, t("Theme", "Tema"), &options, &mut theme);
            if theme != old {
                ui.ctx().set_theme(theme);
                let saved = self.library.set_setting("theme", theme::name(theme));
                self.check(saved);
            }
            let old = i18n::language();
            let mut language = old;
            settings::choice(ui, p, t("Language", "Idioma"), &i18n::languages(), &mut language);
            if language != old {
                i18n::set(language);
                let saved = self.library.set_setting("language", language);
                self.check(saved);
            }
        });
    }

    /// Waveform of a deck. Returns whether the library changed.
    fn waveform(&mut self, ui: &mut egui::Ui, p: &Palette, d: usize, size: egui::Vec2) -> rust_dj_core::Result<bool> {
        let view = &mut self.decks[d];
        let state = &self.remote.state.decks[d];
        // Without a beat there is no grid to edit.
        view.editing &= state.grid().is_some();
        let scroll = wave::Scroll {
            color: deck_view::deck_color(p, d),
            wave: view.loaded.as_ref().map(|l| &l.wave),
            deck: state,
            cue_names: view.loaded.as_ref().map(|l| &l.cue_names),
            position: view.position(),
            editing: view.editing,
        };
        let shape = self.view.shape(d);
        let (rect, drag) = wave::scrolling(ui, p, &scroll, size, shape, &mut self.reach);
        if d == 0 {
            let mut chosen = self.view;
            wave::view_menu(ui, p, rect, self.shown.views, &mut chosen);
            self.view = chosen;
        }
        let Some(drag) = drag else {
            return Ok(false);
        };
        let stretch = ui.input(|i| i.modifiers.shift);
        self.decks[d].drag(&self.remote, d, &self.library, &drag, stretch)
    }

    fn cockpit(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // Margins and borders of a card.
        const FRAME: f32 = 22.0;
        const SAMPLER: f32 = 24.0;
        let upright_width = (ui.available_width() * 0.055).clamp(60.0, 110.0);
        let remote = self.remote.clone();
        let mut results = vec![];
        // It may change while it is drawn.
        let view = self.view;
        let gap = ui.spacing().item_spacing;
        let upright = view == View::Vertical;
        if !upright {
            let taken = deck_view::HEIGHT + FRAME + SAMPLER + 4.0 * gap.y;
            let size = vec2(ui.available_width(), view.height(ui.available_height() - taken));
            ui.scope(|ui| {
                if view == View::Stacked {
                    ui.spacing_mut().item_spacing.y = 1.0;
                }
                for d in 0..DECKS {
                    results.push(self.waveform(ui, p, d, size));
                }
            });
        }
        let waves = if upright { 2.0 * (upright_width + gap.x) } else { 0.0 };
        let side = (ui.available_width() - mixer_view::WIDTH - 2.0 * gap.x - 3.0 * FRAME - waves) / 2.0;
        let (jobs, panel) = (self.jobs.clone(), self.panel.clone());
        ui.horizontal_top(|ui| {
            let size = vec2(upright_width, deck_view::HEIGHT + FRAME);
            for d in 0..DECKS {
                if d == 1 {
                    card(ui, p, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(mixer_view::WIDTH);
                            ui.set_min_height(deck_view::HEIGHT);
                            ui.spacing_mut().item_spacing.y = 6.0;
                            mixer_view::show(ui, p, &remote);
                        });
                    });
                    if upright {
                        results.push(self.waveform(ui, p, d, size));
                    }
                }
                card(ui, p, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(side);
                        let other = self.decks[1 - d].key(&remote.state.decks[1 - d]);
                        results.push(self.decks[d].show(ui, p, d, &jobs, &panel, &self.shown, other));
                    });
                });
                if d == 0 && upright {
                    results.push(self.waveform(ui, p, d, size));
                }
            }
        });
        for result in results {
            if self.check(result) == Some(true) {
                self.jobs.touch();
            }
        }
        if let Some(action) = mixer_view::sampler(ui, p, &remote, &self.panel, &self.samples, side + FRAME) {
            self.sample(action);
        }
    }

    fn browse(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let library = self.library.clone();
        let playing = self.playing();
        let action = self.browser.show(ui, p, &library, playing, self.shown.columns);
        let dialog = rfd::FileDialog::new;
        match self.check(action).flatten() {
            Some(Action::Load(deck, id)) => self.load(deck, id),
            Some(Action::Show(path)) => {
                self.check(files::show(&path));
            }
            Some(Action::Remove(id)) => {
                let removed = self.jobs.remove(id);
                self.check(removed);
            }
            Some(Action::Delete(id, path)) => {
                let removed = files::trash(&path).and_then(|()| self.jobs.remove(id));
                self.check(removed);
            }
            Some(Action::AddFolder) => self.jobs.add(dialog().pick_folders().unwrap_or_default()),
            Some(Action::AddFiles) => {
                let kinds = [decode::extensions(), import::EXTENSIONS.to_vec()].concat();
                let files = dialog().add_filter(t("Music and playlists", "Música y playlists"), &kinds);
                self.jobs.add(files.pick_files().unwrap_or_default());
            }
            Some(Action::Rescan) => self.jobs.rescan(),
            Some(Action::FindLost) => {
                if let Some(folder) = dialog().pick_folder() {
                    self.jobs.find_lost(folder);
                }
            }
            Some(Action::Locate(id)) => {
                let files = dialog().add_filter("audio", &decode::extensions());
                if let Some(path) = files.pick_file() {
                    self.jobs.locate(id, path);
                }
            }
            None => {}
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Before reading the state: what comes later is for the next frame.
        let pending = self.remote.pending() && !self.output.lost();
        while let Ok(event) = self.events.try_recv() {
            self.event(event);
        }
        self.watch_output();
        self.keyboard(ctx);
        let revision = self.panel.mapping.revision();
        if revision != self.midi_saved {
            self.midi_saved = revision;
            let saved = self.library.set_setting("midi", &self.panel.mapping.text());
            self.check(saved);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().into()).collect());
        if !dropped.is_empty() {
            self.jobs.add(dropped);
        }
        if let Some(error) = self.recorder.as_ref().and_then(Recorder::error) {
            self.recorder = None;
            let text = t("The recording stopped", "La grabación se ha parado");
            self.fail(format!("{text}: {error}"));
        }
        for error in self.jobs.errors() {
            self.fail(error);
        }
        if self.saved_at.elapsed() > SAVE_EVERY {
            self.save_mixer();
        }
        self.watch_plays();
        let (library, revision) = (self.library.clone(), self.jobs.revision());
        for d in 0..DECKS {
            let state = &self.remote.state.decks[d];
            // A track may start its flip when it loads.
            if state.flip_mode() != FlipMode::Off && !self.panel.has_bank(Bank::Flip) {
                self.remote.deck(d, DeckCommand::FlipStop);
            }
            let updated = self.decks[d].update(state, &library, revision);
            self.check(updated);
        }
        let assist = self.panel.assist().then(|| (self.playing(), self.panel.tempo_range()));
        self.browser.assist(assist);
        let refreshed = self.browser.refresh(&self.jobs);
        self.check(refreshed);
        self.remote.collect();
        let state = &self.remote.state;
        let moving = state.moving() || self.decks.iter().zip(&state.decks).any(|(view, d)| view.moving(d));
        // Hidden, there is nothing to draw.
        let hidden = ctx.input(|i| i.viewport().visible()) == Some(false);
        if (moving || pending) && !hidden {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(IDLE);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let state = &self.remote.state;
        let gains = state.crossfade().gains(state.crossfader.get());
        let sources = std::array::from_fn(|d| {
            let video = self.decks[d].loaded.as_ref()?.video.as_deref()?;
            let level = state.decks[d].volume.get() * gains[d];
            Some((video, self.decks[d].position(), level))
        });
        self.video.show(ui.ctx(), sources);
        // Other programs can make the window smaller than its minimum, and nothing fits then.
        if ui.available_width() < 900.0 || ui.available_height() < 620.0 {
            return;
        }
        let p = theme::palette(ui.ctx().theme());
        egui::Panel::top("header").show(ui, |ui| self.header(ui, &p));
        egui::CentralPanel::default().show(ui, |ui| {
            if !self.expanded {
                self.cockpit(ui, &p);
            }
            let height = ui.available_height() - 22.0;
            card(ui, &p, |ui| {
                ui.set_min_size(vec2(ui.available_width(), height));
                ui.set_max_height(height);
                self.browse(ui, &p);
            });
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.recorder = None;
        self.save_mixer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_reads_like_a_clock() {
        assert_eq!(elapsed(59), "0:00:59");
        assert_eq!(elapsed(3 * 3600 + 25 * 60 + 7), "3:25:07");
    }
}
