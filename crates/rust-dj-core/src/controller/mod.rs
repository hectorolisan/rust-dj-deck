//! Physical controllers over MIDI. They can be plugged in and out at any time.

mod inpulse200;
mod mapping;

use crate::engine::{DECKS, Remote};
use inpulse200::{Action, HELLO, Mapper, PORT};
pub use inpulse200::{PAD_STEMS, next_target};
use mapping::Hands;
pub use mapping::{Control, DeckTarget, Mapping, Target};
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
    /// Record, play, play with the track and clear.
    Flip,
}

impl Bank {
    pub const ALL: [Self; 5] = [Self::Cues, Self::Jump, Self::Slicer, Self::Loops, Self::Flip];
}

/// Beats that each pad jumps, and how many times more with SHIFT.
pub const JUMPS: [f64; 4] = [-4.0, -1.0, 1.0, 4.0];
pub const FAR: f64 = 8.0;

/// What the interface and the board tell each other, apart from the engine.
pub struct Panel {
    /// Pad mode of each deck. The board only tells it when it changes, so it is not known at first.
    pads: [AtomicU32; DECKS],
    banks: [AtomicU32; DECKS],
    /// A bit for each bank that the user turned off.
    banks_off: AtomicU32,
    /// Reach of the tempo fader, in percent.
    tempo_range: AtomicU32,
    /// Down is faster, like on a turntable.
    tempo_reverse: AtomicBool,
    assist: AtomicBool,
    pub mapping: Mapping,
}

pub const TEMPO_RANGES: [u32; 4] = [8, 16, 25, 50];

impl Default for Panel {
    fn default() -> Self {
        Self {
            pads: [const { AtomicU32::new(u32::MAX) }; DECKS],
            banks: Default::default(),
            banks_off: Default::default(),
            tempo_range: AtomicU32::new(TEMPO_RANGES[0]),
            tempo_reverse: AtomicBool::new(true),
            assist: AtomicBool::new(false),
            mapping: Mapping::default(),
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

    pub fn has_bank(&self, bank: Bank) -> bool {
        self.banks_off.load(Relaxed) & (1 << bank as u32) == 0
    }

    /// Turns a bank on or off. The hot cues are always there.
    pub fn turn_bank(&self, bank: Bank, on: bool) {
        let bit = 1 << bank as u32;
        if on {
            self.banks_off.fetch_and(!bit, Relaxed);
        } else if bank != Bank::Cues {
            self.banks_off.fetch_or(bit, Relaxed);
            for deck in (0..DECKS).filter(|d| self.bank(*d) == bank) {
                self.set_bank(deck, Bank::Cues);
            }
        }
    }

    /// Goes to the next bank that is on.
    fn next_bank(&self, deck: usize) {
        let after = Bank::ALL.iter().cycle().skip(self.bank(deck) as usize + 1);
        if let Some(bank) = after.take(Bank::ALL.len()).find(|b| self.has_bank(**b)) {
            self.set_bank(deck, *bank);
        }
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
    name: String,
    device: String,
    _input: MidiInputConnection<()>,
    /// Some devices only talk.
    output: Option<MidiOutputConnection>,
    /// Only the board has something to do before the user assigns it.
    mapper: Option<Arc<Mutex<Mapper>>>,
    /// What each light shows now.
    shown: Vec<[u8; 3]>,
}

fn is_ours(name: &str) -> bool {
    name.to_lowercase().contains(PORT)
}

/// Name of a device without the numbers that Linux gives to its port, which change every time.
fn device(port: &str) -> &str {
    match port.rsplit_once(' ') {
        Some((name, n)) if n.contains(':') && n.chars().all(|c| c == ':' || c.is_ascii_digit()) => name,
        _ => port,
    }
}

fn ports() -> Vec<String> {
    MidiInput::new("rust-dj-deck").map_or_else(
        |_| vec![],
        |midi| midi.ports().iter().filter_map(|p| midi.port_name(p).ok()).collect(),
    )
}

fn connect(name: &str, remote: &Arc<Remote>, panel: &Arc<Panel>, events: &Notify) -> crate::Result<Connection> {
    let input = MidiInput::new("rust-dj-deck")?;
    let output = MidiOutput::new("rust-dj-deck")?;
    let find = input
        .ports()
        .into_iter()
        .find(|p| input.port_name(p).is_ok_and(|n| n == name));
    let from = find.ok_or("the device is gone")?;
    let ours = is_ours(name);
    let device = device(name).to_owned();
    // The name of the output may differ in the numbers.
    let find = output.ports().into_iter().find(|p| {
        output
            .port_name(p)
            .is_ok_and(|n| if ours { is_ours(&n) } else { self::device(&n) == device })
    });
    if ours && find.is_none() {
        return Err("the board is not ready".into());
    }
    let mapper = ours.then(|| Arc::new(Mutex::new(Mapper::default())));
    let mut hands = Hands::default();
    let (board, remote, panel, events) = (mapper.clone(), remote.clone(), panel.clone(), events.clone());
    let from_device = device.clone();
    let input = input
        .connect(
            &from,
            "in",
            move |_, message, ()| {
                let act = |action| match action {
                    Action::Engine(command) => remote.send(command),
                    Action::App(event) => events.send(event),
                };
                let (state, now) = (&remote.state, Instant::now());
                let learning = panel.mapping.learning().is_some();
                if hands.handle(&from_device, message, state, &panel, now, act) {
                    if learning {
                        (events.wake)();
                    }
                } else if let Some(mapper) = &board {
                    mapper.lock().unwrap().handle(message, state, &panel, now, act);
                }
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    let mut output = match find {
        Some(to) => Some(output.connect(&to, "out").map_err(|e| e.to_string())?),
        None => None,
    };
    if ours && let Some(output) = &mut output {
        output.send(&HELLO)?;
    }
    Ok(Connection {
        name: name.to_owned(),
        device,
        _input: input,
        output,
        mapper,
        shown: vec![],
    })
}

impl Connection {
    /// The lights of the board, with the ones of what the user assigned in their place.
    fn lights(&self, remote: &Remote, panel: &Panel) -> Vec<[u8; 3]> {
        let mine = panel.mapping.lights(&self.device, &remote.state, panel);
        let mut lights = self
            .mapper
            .as_ref()
            .map_or_else(Vec::new, |m| m.lock().unwrap().lights(&remote.state, panel));
        lights.retain(|l| !mine.iter().any(|m| m[..2] == l[..2]));
        lights.extend(mine);
        lights
    }

    /// Sends the lights that changed, and turns off the ones that are no longer there.
    fn light(&mut self, lights: Vec<[u8; 3]>) -> crate::Result<()> {
        let Some(output) = &mut self.output else {
            return Ok(());
        };
        // The order only changes with the mapping.
        let same = self.shown.len() == lights.len() && self.shown.iter().zip(&lights).all(|(a, b)| a[..2] == b[..2]);
        if !same {
            for old in &self.shown {
                if !lights.iter().any(|l| l[..2] == old[..2]) {
                    output.send(&[old[0], old[1], 0])?;
                }
            }
        }
        for (i, light) in lights.iter().enumerate() {
            if !same || self.shown[i] != *light {
                output.send(light)?;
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
            let mut connections: Vec<Connection> = vec![];
            let mut looked: Option<Instant> = None;
            while !stopped.load(Relaxed) {
                if looked.is_none_or(|l| l.elapsed() >= LOOK_EVERY) {
                    looked = Some(Instant::now());
                    let ports = ports();
                    let wanted = |name: &str| is_ours(name) || panel.mapping.wants(device(name));
                    connections.retain(|c| ports.contains(&c.name) && wanted(&c.name));
                    for name in ports.iter().filter(|n| wanted(n)) {
                        // Fails while another program has the device; the next try may work.
                        if !connections.iter().any(|c| c.name == *name)
                            && let Ok(connection) = connect(name, &remote, &panel, &notify)
                        {
                            connections.push(connection);
                        }
                    }
                }
                connections.retain_mut(|c| {
                    let lights = c.lights(&remote, &panel);
                    c.light(lights).is_ok()
                });
                let board = connections.iter().any(|c| c.mapper.is_some());
                if is_connected.swap(board, Relaxed) != board {
                    if !board {
                        (0..DECKS).for_each(|d| panel.set_pads(d, None));
                    }
                    (notify.wake)();
                }
                thread::sleep(LIGHTS_EVERY);
            }
            for mut c in connections {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_keep_their_name_on_linux() {
        assert_eq!(
            device("nanoKONTROL2:nanoKONTROL2 MIDI 1 24:0"),
            "nanoKONTROL2:nanoKONTROL2 MIDI 1"
        );
        assert_eq!(device("Launchpad 2"), "Launchpad 2");
    }
}
