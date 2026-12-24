use crate::deck_view::{self, DeckView};
use crate::i18n::t;
use crate::library_view::{Action, LibraryView, Playing};
use crate::mixer_view::{self, SampleAction};
use crate::theme::Palette;
use crate::widgets::card;
use crate::{credit, settings, theme, wave};
use eframe::egui::{self, Key, RichText, vec2};
use rust_dj_core::controller::{Controller, Event, Panel, TEMPO_RANGES};
use rust_dj_core::decode;
use rust_dj_core::engine::{Command, DECKS, DeckCommand, Remote, SAMPLES};
use rust_dj_core::jobs::Jobs;
use rust_dj_core::library::Library;
use rust_dj_core::output::{self, Output};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// How long a message stays.
const TOAST: Duration = Duration::from_secs(5);
/// Between attempts to get the sound back.
const RETRY: Duration = Duration::from_secs(2);

pub struct App {
    look: settings::Look,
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
    browser: LibraryView,
    samples: [String; SAMPLES],
    /// The library takes the place of the decks.
    expanded: bool,
    toast: Option<(String, Instant)>,
}

fn data_dir() -> PathBuf {
    std::env::var_os("RUST_DJ_DATA").map(PathBuf::from).unwrap_or_else(|| {
        directories::ProjectDirs::from("dev", "hectorolisan", "rust-dj-deck")
            .map_or_else(std::env::temp_dir, |d| d.data_dir().to_path_buf())
    })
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
        let data = data_dir();
        let library = Arc::new(Library::open(&data.join("library.db"))?);
        let look = settings::Look::load(&library);
        look.apply(&cc.egui_ctx);
        let device = library.setting("output");
        let output = Output::open(&device);
        let remote = output.remote.clone();
        let panel = Arc::new(Panel::default());
        if let Ok(range) = library.setting("tempo_range").parse()
            && TEMPO_RANGES.contains(&range)
        {
            panel.set_tempo_range(range);
        }
        for deck in 0..DECKS {
            if let Some(motor) = deck_view::parse_motor(&library.setting(&format!("motor.{deck}"))) {
                remote.deck(deck, DeckCommand::Motor(motor));
            }
        }
        let (tx, events) = channel();
        let ctx = cc.egui_ctx.clone();
        let controller = Controller::start(remote.clone(), panel.clone(), tx, move || ctx.request_repaint());
        let jobs = Jobs::new(library.clone(), remote.clone(), &data);
        let mut app = Self {
            look,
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
            browser: LibraryView::new(),
            samples: Default::default(),
            expanded: false,
            toast: None,
        };
        for i in 0..SAMPLES {
            let path = app.library.setting(&format!("sample.{i}"));
            if !path.is_empty() {
                app.load_sample(i, path);
            }
        }
        Ok(app)
    }

    fn check<T>(&mut self, result: rust_dj_core::Result<T>) -> Option<T> {
        result
            .map_err(|e| self.toast = Some((e.to_string(), Instant::now())))
            .ok()
    }

    fn load_sample(&mut self, i: usize, path: String) {
        self.samples[i] = stem_of(&path);
        let (remote, jobs) = (self.remote.clone(), self.jobs.clone());
        std::thread::spawn(move || match decode::decode(Path::new(&path)) {
            Ok(sound) => remote.send(Command::LoadSample(i, Some(Arc::new(sound)))),
            Err(e) => jobs.fail(format!("{path}: {e}")),
        });
    }

    fn sample(&mut self, action: SampleAction) {
        let (i, path) = match action {
            SampleAction::Clear(i) => {
                self.samples[i].clear();
                self.remote.send(Command::LoadSample(i, None));
                (i, String::new())
            }
            SampleAction::Pick(i) => {
                let files = rfd::FileDialog::new().add_filter("audio", &decode::EXTENSIONS);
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

    fn load(&mut self, deck: usize, id: i64) {
        if self.remote.state.decks[deck].playing.get() {
            let text = t(
                "El deck está sonando: páralo antes de cargar otra pista",
                "The deck is playing: stop it before loading another track",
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
            key: self.decks[d].loaded.as_ref().and_then(|l| l.key),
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
        self.browser.keys(ctx);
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
                (t("○ Sin mesa", "○ No controller"), p.muted)
            };
            ui.label(RichText::new(text).small().color(color));
            let (text, color) = if self.output.lost() {
                (t("Sin salida de audio", "No audio output").to_owned(), p.tint("red"))
            } else {
                let phones = if self.output.phones {
                    t(" · auriculares en 3-4", " · headphones on 3-4")
                } else {
                    ""
                };
                (format!("{}{phones}", self.output.name), p.muted)
            };
            ui.label(RichText::new(text).small().color(color));
            if self.jobs.busy() {
                ui.label(RichText::new(t("Analizando...", "Analyzing...")).small().color(p.brand));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let menu = ui.menu_button(t("Ajustes", "Settings"), |ui| self.settings(ui, p));
                if menu.response.clicked() {
                    self.devices = output::devices();
                }
                ui.toggle_value(&mut self.expanded, t("Librería", "Library"));
                let mut assist = self.panel.assist();
                let help = t(
                    "Solo pistas que combinan en tono y tempo",
                    "Only tracks that match in key and tempo",
                );
                if ui
                    .toggle_value(&mut assist, t("Asistente", "Assistant"))
                    .on_hover_text(help)
                    .changed()
                {
                    self.panel.set_assist(assist);
                }
                if let Some((text, at)) = &self.toast
                    && at.elapsed() < TOAST
                {
                    ui.add(egui::Label::new(RichText::new(text).small().color(p.tint("amber"))).truncate());
                }
            });
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let saved = settings::show(ui, p, &mut self.look, &self.library);
        self.check(saved);
        for d in 0..DECKS {
            ui.label(format!("{} {}", t("Freno de vinilo, deck", "Vinyl brake, deck"), d + 1));
            ui.push_id(("motor", d), |ui| deck_view::motor(ui, &self.remote, d));
        }
        ui.label(t("Recorrido del tempo", "Tempo range"));
        ui.horizontal(|ui| {
            for range in TEMPO_RANGES {
                let on = (self.panel.tempo_range() * 100.0).round() as u32 == range;
                if ui.selectable_label(on, format!("±{range}%")).clicked() {
                    self.panel.set_tempo_range(range);
                    let saved = self.library.set_setting("tempo_range", &range.to_string());
                    self.check(saved);
                }
            }
        });
        ui.label(t("Salida de audio", "Audio output"));
        let system = t("La del sistema", "System default");
        let mut chosen = None;
        for name in std::iter::once("").chain(self.devices.iter().map(String::as_str)) {
            let label = if name.is_empty() { system } else { name };
            if ui.selectable_label(self.device == name, label).clicked() {
                chosen = Some(name.to_owned());
            }
        }
        if let Some(name) = chosen {
            self.device = name;
            let switched = self.output.switch(&self.device);
            self.check(switched);
            let saved = self.library.set_setting("output", &self.device);
            self.check(saved);
        }
    }

    fn cockpit(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let remote = self.remote.clone();
        for (d, view) in self.decks.iter().enumerate() {
            let state = &remote.state.decks[d];
            let columns = view.loaded.as_ref().map_or(&[][..], |l| &l.wave);
            let color = deck_view::deck_color(p, d);
            if let Some(to) = wave::scrolling(ui, p, color, columns, state, view.position(), 62.0) {
                remote.deck(d, DeckCommand::Seek(to));
            }
        }
        let gap = ui.spacing().item_spacing.x;
        // Margins and borders of a card.
        const FRAME: f32 = 22.0;
        let side = (ui.available_width() - mixer_view::WIDTH - 2.0 * gap - 3.0 * FRAME) / 2.0;
        let (jobs, panel) = (self.jobs.clone(), self.panel.clone());
        let mut results = vec![];
        ui.horizontal_top(|ui| {
            for (d, view) in self.decks.iter_mut().enumerate() {
                if d == 1 {
                    card(ui, p, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(mixer_view::WIDTH);
                            ui.set_min_height(deck_view::HEIGHT);
                            ui.spacing_mut().item_spacing.y = 6.0;
                            mixer_view::show(ui, p, &remote);
                        });
                    });
                }
                card(ui, p, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(side);
                        results.push(view.show(ui, p, d, &jobs, &panel));
                    });
                });
            }
        });
        for result in results {
            if self.check(result) == Some(true) {
                self.jobs.touch();
            }
        }
        if let Some(action) = mixer_view::sampler(ui, p, &remote, &self.samples, side + FRAME) {
            self.sample(action);
        }
    }

    fn browse(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let library = self.library.clone();
        let playing = self.playing();
        let action = self.browser.show(ui, p, &library, playing);
        let files = rfd::FileDialog::new;
        match self.check(action).flatten() {
            Some(Action::Load(deck, id)) => self.load(deck, id),
            Some(Action::Remove(id)) => {
                let removed = self.jobs.remove(id);
                self.check(removed);
            }
            Some(Action::AddFolder) => self.jobs.add(files().pick_folders().unwrap_or_default()),
            Some(Action::AddFiles) => {
                let files = files().add_filter("audio", &decode::EXTENSIONS);
                self.jobs.add(files.pick_files().unwrap_or_default());
            }
            None => {}
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.events.try_recv() {
            self.event(event);
        }
        self.watch_output();
        self.keyboard(ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().into()).collect());
        if !dropped.is_empty() {
            self.jobs.add(dropped);
        }
        if let Some(error) = self.jobs.errors().pop() {
            self.toast = Some((error, Instant::now()));
        }
        let (library, revision) = (self.library.clone(), self.jobs.revision());
        for d in 0..DECKS {
            let state = &self.remote.state.decks[d];
            let updated = self.decks[d].update(state, &library, revision);
            self.check(updated);
        }
        let assist = self.panel.assist().then(|| (self.playing(), self.panel.tempo_range()));
        self.browser.assist(assist);
        let refreshed = self.browser.refresh(&library, revision);
        self.check(refreshed);
        self.remote.collect();
        let state = &self.remote.state;
        if state.decks.iter().any(|d| d.playing.get() || d.braking.get()) {
            ctx.request_repaint();
        } else {
            // The board moves controls without telling the interface.
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let p = theme::palette(ui.ctx().theme());
        egui::Panel::top("header").show(ui, |ui| self.header(ui, &p));
        egui::Panel::bottom("credit").show(ui, |ui| credit::show(ui, &p));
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
        for d in 0..DECKS {
            let motor = self.remote.state.decks[d].motor();
            let _ = self
                .library
                .set_setting(&format!("motor.{d}"), &deck_view::motor_text(&motor));
        }
    }
}
