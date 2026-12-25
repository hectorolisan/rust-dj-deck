//! Physical controllers over MIDI. They can be plugged in and out at any time.

mod inpulse200;

use crate::engine::{DECKS, Remote};
use inpulse200::{Action, HELLO, Mapper, PORT};
pub use inpulse200::{PAD_STEMS, next_target};
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// What the board asks from the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Rows up or down.
    Browse(i32),
    Page(i32),
    /// Switch between playlists and tracks.
    Focus,
    /// Library in the whole window, or back.
    Expand,
    /// Only the tracks that mix well with the one playing.
    Assist,
    Load(usize),
    Unload(usize),
    /// Make the stems of the track on this deck.
    Separate(usize),
}

/// What the pads of a deck do now, chosen on the board. In the order of their messages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PadMode {
    HotCue,
    Stems,
    Fx,
    Sampler,
}

impl PadMode {
    const ALL: [Self; 4] = [Self::HotCue, Self::Stems, Self::Fx, Self::Sampler];
}

/// What the pads do in the HOT CUE mode of the board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bank {
    Cues,
    Jump,
    Slicer,
    Loops,
}

impl Bank {
    pub const ALL: [Self; 4] = [Self::Cues, Self::Jump, Self::Slicer, Self::Loops];
}

/// Beats that each pad jumps, and how many times more with SHIFT.
pub const JUMPS: [f64; 4] = [-4.0, -1.0, 1.0, 4.0];
pub const FAR: f64 = 8.0;

/// What the interface and the board tell each other, apart from the engine.
pub struct Panel {
    /// Pad mode of each deck. The board only tells it when it changes, so it is not known at first.
    pads: [AtomicU32; DECKS],
    banks: [AtomicU32; DECKS],
    /// Reach of the tempo fader, in percent.
    tempo_range: AtomicU32,
    /// Down is faster, like on a turntable.
    tempo_reverse: AtomicBool,
    assist: AtomicBool,
}

pub const TEMPO_RANGES: [u32; 4] = [8, 16, 25, 50];

impl Default for Panel {
    fn default() -> Self {
        Self {
            pads: [const { AtomicU32::new(u32::MAX) }; DECKS],
            banks: Default::default(),
            tempo_range: AtomicU32::new(TEMPO_RANGES[0]),
            tempo_reverse: AtomicBool::new(true),
            assist: AtomicBool::new(false),
        }
    }
}

impl Panel {
    pub fn pads(&self, deck: usize) -> Option<PadMode> {
        PadMode::ALL.get(self.pads[deck].load(Relaxed) as usize).copied()
    }

    fn set_pads(&self, deck: usize, mode: Option<PadMode>) {
        self.pads[deck].store(mode.map_or(u32::MAX, |m| m as u32), Relaxed);
    }

    pub fn bank(&self, deck: usize) -> Bank {
        Bank::ALL[self.banks[deck].load(Relaxed) as usize]
    }

    pub fn set_bank(&self, deck: usize, bank: Bank) {
        self.banks[deck].store(bank as u32, Relaxed);
    }

    /// As a fraction of the speed.
    pub fn tempo_range(&self) -> f64 {
        f64::from(self.tempo_range.load(Relaxed)) / 100.0
    }

    pub fn set_tempo_range(&self, percent: u32) {
        self.tempo_range.store(percent, Relaxed);
    }

    pub fn tempo_reverse(&self) -> bool {
        self.tempo_reverse.load(Relaxed)
    }

    pub fn set_tempo_reverse(&self, on: bool) {
        self.tempo_reverse.store(on, Relaxed);
    }

    /// What the tempo changes from the middle of the fader to its top.
    fn tempo_span(&self) -> f64 {
        if self.tempo_reverse() {
            -self.tempo_range()
        } else {
            self.tempo_range()
        }
    }

    /// Tempo for a fader from 0, down, to 1, up.
    pub fn tempo(&self, fader: f64) -> f64 {
        1.0 + (fader * 2.0 - 1.0) * self.tempo_span()
    }

    /// Place of the fader for a tempo.
    pub fn tempo_fader(&self, tempo: f64) -> f64 {
        (0.5 + (tempo - 1.0) / self.tempo_span() / 2.0).clamp(0.0, 1.0)
    }

    pub fn assist(&self) -> bool {
        self.assist.load(Relaxed)
    }

    pub fn set_assist(&self, on: bool) {
        self.assist.store(on, Relaxed);
    }
}

struct Connection {
    _input: MidiInputConnection<()>,
    output: MidiOutputConnection,
    mapper: Arc<Mutex<Mapper>>,
    /// What each light shows now.
    shown: Vec<[u8; 3]>,
}

fn is_ours(name: &str) -> bool {
    name.to_lowercase().contains(PORT)
}

fn present() -> bool {
    MidiInput::new("rust-dj-deck").is_ok_and(|midi| {
        let ports = midi.ports();
        ports.iter().any(|p| midi.port_name(p).is_ok_and(|n| is_ours(&n)))
    })
}

fn connect(remote: &Arc<Remote>, panel: &Arc<Panel>, events: &Notify) -> crate::Result<Option<Connection>> {
    let input = MidiInput::new("rust-dj-deck")?;
    let output = MidiOutput::new("rust-dj-deck")?;
    let find = input
        .ports()
        .into_iter()
        .find(|p| input.port_name(p).is_ok_and(|n| is_ours(&n)));
    let Some(from) = find else {
        return Ok(None);
    };
    let find = output
        .ports()
        .into_iter()
        .find(|p| output.port_name(p).is_ok_and(|n| is_ours(&n)));
    let Some(to) = find else {
        return Ok(None);
    };
    let mapper = Arc::new(Mutex::new(Mapper::default()));
    let (ours, remote, panel, events) = (mapper.clone(), remote.clone(), panel.clone(), events.clone());
    let input = input
        .connect(
            &from,
            "in",
            move |_, message, ()| {
                let mut mapper = ours.lock().unwrap();
                mapper.handle(message, &remote.state, &panel, Instant::now(), |action| match action {
                    Action::Engine(command) => remote.send(command),
                    Action::App(event) => events.send(event),
                });
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    let mut output = output.connect(&to, "out").map_err(|e| e.to_string())?;
    output.send(&HELLO)?;
    Ok(Some(Connection {
        _input: input,
        output,
        mapper,
        shown: vec![],
    }))
}

impl Connection {
    /// Sends the lights that changed.
    fn light(&mut self, lights: Vec<[u8; 3]>) -> crate::Result<()> {
        for (i, light) in lights.iter().enumerate() {
            if self.shown.get(i) != Some(light) {
                self.output.send(light)?;
            }
        }
        self.shown = lights;
        Ok(())
    }
}

/// Channel to the interface that also wakes it up.
#[derive(Clone)]
struct Notify {
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Notify {
    fn send(&self, event: Event) {
        let _ = self.events.send(event);
        (self.wake)();
    }
}

pub struct Controller {
    connected: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

const LIGHTS_EVERY: Duration = Duration::from_millis(30);
const LOOK_EVERY: Duration = Duration::from_secs(1);

impl Controller {
    /// Looks for a board until it is dropped. `wake` is called after each event.
    pub fn start(
        remote: Arc<Remote>,
        panel: Arc<Panel>,
        events: Sender<Event>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let connected = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let notify = Notify {
            events,
            wake: Arc::new(wake),
        };
        let (is_connected, stopped) = (connected.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let mut connection: Option<Connection> = None;
            let mut looked: Option<Instant> = None;
            while !stopped.load(Relaxed) {
                if looked.is_none_or(|l| l.elapsed() >= LOOK_EVERY) {
                    looked = Some(Instant::now());
                    match &connection {
                        Some(_) if !present() => connection = None,
                        // Fails while another program has the board; the next try may work.
                        None => connection = connect(&remote, &panel, &notify).unwrap_or(None),
                        Some(_) => {}
                    }
                }
                if let Some(c) = &mut connection {
                    let lights = c.mapper.lock().unwrap().lights(&remote.state, &panel);
                    if c.light(lights).is_err() {
                        connection = None;
                    }
                }
                if is_connected.swap(connection.is_some(), Relaxed) != connection.is_some() {
                    if connection.is_none() {
                        (0..DECKS).for_each(|d| panel.set_pads(d, None));
                    }
                    (notify.wake)();
                }
                thread::sleep(LIGHTS_EVERY);
            }
            if let Some(mut c) = connection {
                let off = c.shown.iter().map(|l| [l[0], l[1], 0]).collect();
                let _ = c.light(off);
            }
        });
        Self {
            connected,
            stop,
            thread: Some(thread),
        }
    }

    pub fn connected(&self) -> bool {
        self.connected.load(Relaxed)
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
