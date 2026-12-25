//! Controls that the user assigns by hand, on any MIDI device. They go before what the board does by default.

use super::inpulse200::{Action, NUDGE, PAD_STEMS, SCRATCH, Tempo, next_target, settle, steps};
use super::{Event, JUMPS, Panel, ROLLS};
use crate::deck::{FlipMode, HOT_CUES, LOOPS, ROLL_SLOT, STEMS};
use crate::dsp::FX;
use crate::engine::{Command, DECKS, DeckCommand as C, SAMPLES, State};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

/// What a control can do. The ones that belong to a deck go inside `Target::Deck`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeckTarget {
    Play,
    Cue,
    Sync,
    Load,
    Phones,
    Brake,
    Quantize,
    Slip,
    KeyLock,
    FlipRecord,
    FlipPlay,
    Loop,
    LoopHalf,
    LoopDouble,
    LoopIn,
    LoopOut,
    HotCue(usize),
    Jump(usize),
    Slice(usize),
    Roll(usize),
    SavedLoop(usize),
    Stem(usize),
    Fx(usize),
    FxTarget,
    Volume,
    Tempo,
    Gain,
    High,
    Low,
    Filter,
    Wheel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Deck(usize, DeckTarget),
    Crossfader,
    Master,
    Headphones,
    CueMix,
    Browse,
    Focus,
    Expand,
    Assistant,
    Sample(usize),
}

impl DeckTarget {
    pub fn all() -> Vec<Self> {
        use DeckTarget as T;
        let mut all = vec![
            T::Play,
            T::Cue,
            T::Sync,
            T::Load,
            T::Phones,
            T::Brake,
            T::Quantize,
            T::Slip,
            T::KeyLock,
            T::FlipRecord,
            T::FlipPlay,
            T::Loop,
            T::LoopHalf,
            T::LoopDouble,
            T::LoopIn,
            T::LoopOut,
        ];
        all.extend((0..HOT_CUES).map(T::HotCue));
        all.extend((0..JUMPS.len()).map(T::Jump));
        all.extend((0..JUMPS.len()).map(T::Slice));
        all.extend((0..ROLLS.len()).map(T::Roll));
        all.extend((0..LOOPS).map(T::SavedLoop));
        all.extend((0..STEMS).map(T::Stem));
        all.extend((0..FX).map(T::Fx));
        all.extend([
            T::FxTarget,
            T::Volume,
            T::Tempo,
            T::Gain,
            T::High,
            T::Low,
            T::Filter,
            T::Wheel,
        ]);
        all
    }
}

impl Target {
    /// The ones that belong to no deck.
    pub fn shared() -> Vec<Self> {
        let mut all = vec![
            Self::Crossfader,
            Self::Master,
            Self::Headphones,
            Self::CueMix,
            Self::Browse,
            Self::Focus,
            Self::Expand,
            Self::Assistant,
        ];
        all.extend((0..SAMPLES).map(Self::Sample));
        all
    }

    fn all() -> impl Iterator<Item = Self> {
        let decks = (0..DECKS).flat_map(|d| DeckTarget::all().into_iter().map(move |t| Self::Deck(d, t)));
        decks.chain(Self::shared())
    }

    /// Name in the settings: renaming a target loses what the user assigned to it.
    fn id(self) -> String {
        format!("{self:?}")
    }

    /// Moves by steps.
    fn turns(self) -> bool {
        matches!(self, Self::Browse | Self::Deck(_, DeckTarget::Wheel))
    }

    /// Has a position.
    fn slides(self) -> bool {
        use DeckTarget as T;
        matches!(
            self,
            Self::Crossfader
                | Self::Master
                | Self::Headphones
                | Self::CueMix
                | Self::Deck(_, T::Volume | T::Tempo | T::Gain | T::High | T::Low | T::Filter)
        )
    }

    /// Whether its light is on. `None` when it has nothing to tell.
    fn lit(self, state: &State, panel: &Panel) -> Option<bool> {
        use DeckTarget as T;
        let (d, target) = match self {
            Self::Deck(d, target) => (d, target),
            Self::Sample(i) => return Some(state.samples[i].get()),
            Self::Assistant => return Some(panel.assist()),
            _ => return None,
        };
        let deck = &state.decks[d];
        Some(match target {
            T::Play => deck.playing.get(),
            T::Cue => !deck.playing.get() && deck.track().is_some(),
            T::Sync => deck.synced.get(),
            T::Phones => deck.pfl.get(),
            T::Brake => deck.braking.get(),
            T::Quantize => deck.quantize.get() > 0.0,
            T::Slip => deck.slip.get(),
            T::KeyLock => deck.key_lock.get(),
            T::FlipRecord => deck.flip_mode() == FlipMode::Recording,
            T::FlipPlay => deck.flip_mode() == FlipMode::Playing,
            T::Loop => deck.looping.get(),
            T::HotCue(i) => deck.cue(i).is_some(),
            T::Slice(i) => deck.slice() == Some(i),
            T::Roll(i) => deck.slice() == Some(ROLL_SLOT + i),
            T::SavedLoop(i) => deck.saved_loop(i).is_some(),
            T::Stem(i) => deck.has_stems.get() && !deck.muted[PAD_STEMS[i]].get(),
            T::Fx(i) => deck.fx[i].get(),
            T::FxTarget => deck.fx_target().is_some(),
            _ => return None,
        })
    }

    /// What pressing or releasing it does.
    fn press(self, down: bool, state: &State) -> Option<Action> {
        use DeckTarget as T;
        let (d, target) = match self {
            Self::Deck(d, target) => (d, target),
            _ if !down => return None,
            Self::Sample(i) => return Some(Action::Engine(Command::PlaySample(i))),
            Self::Focus => return Some(Action::App(Event::Focus)),
            Self::Expand => return Some(Action::App(Event::Expand)),
            Self::Assistant => return Some(Action::App(Event::Assist)),
            _ => return None,
        };
        let deck = &state.decks[d];
        let command = match target {
            T::Cue => C::Cue(down),
            T::HotCue(i) => C::HotCue(i, down),
            T::Slice(i) => C::Slice(i, 1.0, down),
            T::Roll(i) => C::Roll(i, ROLLS[i], down),
            _ if !down => return None,
            T::Play => C::PlayPause,
            T::Sync => C::Sync,
            T::Load => return Some(Action::App(Event::Load(d))),
            T::Phones => C::Pfl,
            T::Brake => C::Brake,
            T::Quantize => C::Quantize(if deck.quantize.get() > 0.0 { 0.0 } else { 1.0 }),
            T::Slip => C::Slip(!deck.slip.get()),
            T::KeyLock => C::KeyLock(!deck.key_lock.get()),
            T::FlipRecord => C::FlipRecord,
            T::FlipPlay => C::FlipPlay,
            T::Loop => C::ToggleLoop,
            T::LoopHalf => C::ScaleLoop(0.5),
            T::LoopDouble => C::ScaleLoop(2.0),
            T::LoopIn => C::LoopIn,
            T::LoopOut => C::LoopOut,
            T::Jump(i) => C::BeatJump(JUMPS[i]),
            T::SavedLoop(i) => C::SavedLoop(i),
            T::Stem(_) if !deck.has_stems.get() => return Some(Action::App(Event::Separate(d))),
            T::Stem(i) => C::Mute(PAD_STEMS[i], !deck.muted[PAD_STEMS[i]].get()),
            T::Fx(i) => C::Fx(i, !deck.fx[i].get()),
            T::FxTarget => C::FxTarget(next_target(deck.fx_target())),
            _ => return None,
        };
        Some(Action::Engine(Command::Deck(d, command)))
    }
}

/// Button, knob or wheel of a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    device: String,
    /// Kind of message and channel.
    status: u8,
    number: u8,
}

impl std::fmt::Display for Control {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let channel = (self.status & 0x0F) + 1;
        match self.status & 0xF0 {
            0x90 => write!(f, "Note {} · {channel}", self.number),
            0xE0 => write!(f, "Bend · {channel}"),
            _ => write!(f, "CC {} · {channel}", self.number),
        }
    }
}

/// What a control says.
#[derive(Clone, Copy)]
struct Value {
    byte: u8,
    /// From 0 to 1.
    position: f32,
    down: bool,
}

/// A press and its release are the same control.
fn read(message: &[u8]) -> Option<(u8, u8, Value)> {
    let &[status, number, byte] = message else {
        return None;
    };
    let position = f32::from(byte) / 127.0;
    let value = |down| Value { byte, position, down };
    Some(match status & 0xF0 {
        0x80 => (status | 0x10, number, value(false)),
        0x90 => (status, number, value(byte > 0)),
        0xB0 => (status, number, value(byte >= 64)),
        0xE0 => (
            status,
            0,
            Value {
                position: fine(byte, number),
                ..value(false)
            },
        ),
        _ => return None,
    })
}

fn fine(high: u8, low: u8) -> f32 {
    f32::from(u16::from(high) << 7 | u16::from(low)) / 16_383.0
}

#[derive(Default)]
struct Bindings {
    all: Vec<(Control, Target)>,
    /// Waits for a control to move.
    learning: Option<Target>,
    revision: u64,
}

/// Everything assigned by hand, shared by the interface and the devices.
#[derive(Default)]
pub struct Mapping(Mutex<Bindings>);

impl Mapping {
    fn get(&self) -> MutexGuard<'_, Bindings> {
        self.0.lock().unwrap()
    }

    fn change(&self, edit: impl FnOnce(&mut Vec<(Control, Target)>)) {
        let mut bindings = self.get();
        edit(&mut bindings.all);
        bindings.revision += 1;
    }

    /// Moves when something is assigned or removed.
    pub fn revision(&self) -> u64 {
        self.get().revision
    }

    pub fn learning(&self) -> Option<Target> {
        self.get().learning
    }

    /// The next control that moves gets this target.
    pub fn learn(&self, target: Option<Target>) {
        self.get().learning = target;
    }

    pub fn control(&self, target: Target) -> Option<Control> {
        self.get().all.iter().find(|b| b.1 == target).map(|b| b.0.clone())
    }

    pub fn clear(&self, target: Target) {
        self.change(|all| all.retain(|b| b.1 != target));
    }

    pub fn reset(&self) {
        self.change(Vec::clear);
    }

    pub fn is_empty(&self) -> bool {
        self.get().all.is_empty()
    }

    /// Whether a device has something to do here.
    pub(super) fn wants(&self, device: &str) -> bool {
        let bindings = self.get();
        bindings.learning.is_some() || bindings.all.iter().any(|b| b.0.device == device)
    }

    /// One line for each control.
    pub fn text(&self) -> String {
        let line = |(c, t): &(Control, Target)| format!("{}\t{}\t{}\t{}\n", c.status, c.number, t.id(), c.device);
        self.get().all.iter().map(line).collect()
    }

    /// Leaves out what it does not understand.
    pub fn read(&self, text: &str) {
        let targets: Vec<_> = Target::all().map(|t| (t.id(), t)).collect();
        let line = |line: &str| {
            let mut parts = line.splitn(4, '\t');
            let (status, number) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
            let id = parts.next()?;
            let target = targets.iter().find(|t| t.0 == id)?.1;
            let device = parts.next()?.to_owned();
            let control = Control { device, status, number };
            Some((control, target))
        };
        self.change(|all| *all = text.lines().filter_map(line).collect());
    }

    fn target(&self, device: &str, status: u8, number: u8) -> Option<Target> {
        let bindings = self.get();
        let found = bindings
            .all
            .iter()
            .find(|(c, _)| c.status == status && c.number == number && c.device == device);
        found.map(|b| b.1)
    }

    /// Gives the control to the target that waits for one. Returns whether it did.
    fn assign(&self, device: &str, status: u8, number: u8, value: Value) -> bool {
        let mut bindings = self.get();
        let fits = |target: &Target| match status & 0xF0 {
            0x90 => !target.turns() && !target.slides() && value.down,
            0xE0 => target.slides(),
            // A knob on its way would pass for a button.
            _ => target.turns() || target.slides() || value.byte == 0x7F,
        };
        let Some(target) = bindings.learning.take_if(|t| fits(t)) else {
            return false;
        };
        let control = Control {
            device: device.to_owned(),
            status,
            number,
        };
        bindings.all.retain(|(c, t)| *c != control && *t != target);
        bindings.all.push((control, target));
        bindings.revision += 1;
        true
    }

    /// Lights of the controls of a device.
    pub(super) fn lights(&self, device: &str, state: &State, panel: &Panel) -> Vec<[u8; 3]> {
        let bindings = self.get();
        let ours = bindings.all.iter().filter(|(c, _)| c.device == device);
        ours.filter_map(|(c, t)| Some([c.status, c.number, if t.lit(state, panel)? { 0x7F } else { 0 }]))
            .collect()
    }
}

/// What a device needs to remember between messages.
#[derive(Default)]
pub(super) struct Hands {
    tempo: [Tempo; DECKS],
    /// Last message of a knob, which may be half of a finer one.
    high: Option<(u8, u8, u8)>,
    /// Knobs that send both halves.
    fine: Vec<(u8, u8)>,
}

impl Hands {
    /// Returns whether the message was of a control assigned by hand.
    pub fn handle(
        &mut self,
        device: &str,
        message: &[u8],
        state: &State,
        panel: &Panel,
        at: Instant,
        act: impl FnOnce(Action),
    ) -> bool {
        let Some((status, number, mut value)) = read(message) else {
            return false;
        };
        let mapping = &panel.mapping;
        if mapping.assign(device, status, number, value) {
            return true;
        }
        let knob = status & 0xF0 == 0xB0;
        let target = match mapping.target(device, status, number) {
            Some(target) => {
                if knob && number < 0x20 && target.slides() {
                    self.high = Some((status, number, value.byte));
                    if self.fine.contains(&(status, number)) {
                        return true;
                    }
                }
                target
            }
            None => {
                let coarse = number.wrapping_sub(0x20);
                let Some((_, _, high)) = self.high.filter(|h| knob && (h.0, h.1) == (status, coarse)) else {
                    return false;
                };
                let Some(target) = mapping.target(device, status, coarse) else {
                    return false;
                };
                if !self.fine.contains(&(status, coarse)) {
                    self.fine.push((status, coarse));
                }
                value.position = fine(high, value.byte);
                target
            }
        };
        if let Some(action) = self.action(target, value, state, panel, at) {
            act(action);
        }
        true
    }

    fn action(&mut self, target: Target, value: Value, state: &State, panel: &Panel, at: Instant) -> Option<Action> {
        use DeckTarget as T;
        let x = value.position;
        Some(Action::Engine(match target {
            Target::Browse => return Some(Action::App(Event::Browse(steps(value.byte) as i32))),
            Target::Crossfader => Command::Crossfader(settle(x)),
            Target::Master => Command::Master(x),
            Target::Headphones => Command::Phones(x),
            Target::CueMix => Command::CueMix(x),
            Target::Deck(d, target) if Target::Deck(d, target).slides() => Command::Deck(
                d,
                match target {
                    T::Volume => C::Volume(x),
                    T::Gain => C::Trim(x),
                    T::High => C::Eq(1, x),
                    T::Low => C::Eq(0, x),
                    T::Filter => C::Filter(x),
                    _ => {
                        let now = state.decks[d].tempo.get();
                        C::Tempo(self.tempo[d].moved(f64::from(x), panel, now, at)?)
                    }
                },
            ),
            Target::Deck(d, T::Wheel) => {
                let steps = steps(value.byte);
                let playing = state.decks[d].playing.get();
                Command::Deck(
                    d,
                    if playing {
                        C::Nudge(steps * NUDGE)
                    } else {
                        C::Scratch(steps * SCRATCH)
                    },
                )
            }
            _ => return target.press(value.down, state),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, Remote};
    use std::sync::Arc;

    const PAD: &str = "Some pads";

    struct Device {
        engine: Engine,
        remote: Arc<Remote>,
        panel: Panel,
        hands: Hands,
        events: Vec<Event>,
    }

    impl Device {
        fn new() -> Self {
            let (engine, remote) = Engine::new(44_100);
            Self {
                engine,
                remote,
                panel: Panel::default(),
                hands: Hands::default(),
                events: vec![],
            }
        }

        fn send(&mut self, message: &[u8]) -> bool {
            let (remote, events) = (&self.remote, &mut self.events);
            let act = |action| match action {
                Action::Engine(c) => remote.send(c),
                Action::App(e) => events.push(e),
            };
            let taken = self
                .hands
                .handle(PAD, message, &remote.state, &self.panel, Instant::now(), act);
            self.engine.process(&mut [0.0; 882], 2);
            taken
        }

        fn learn(&mut self, target: Target, message: &[u8]) {
            self.panel.mapping.learn(Some(target));
            assert!(self.send(message));
            assert_eq!(self.panel.mapping.learning(), None);
        }
    }

    #[test]
    fn buttons_and_wheels_are_learned() {
        let mut d = Device::new();
        assert!(!d.send(&[0x90, 5, 127]));
        d.learn(Target::Deck(1, DeckTarget::Phones), &[0x90, 5, 127]);
        // Learning it does not press it.
        assert!(!d.remote.state.decks[1].pfl.get());
        assert!(d.send(&[0x90, 5, 127]) && d.send(&[0x80, 5, 0]));
        assert!(d.remote.state.decks[1].pfl.get());
        let light = |d: &Device| d.panel.mapping.lights(PAD, &d.remote.state, &d.panel);
        assert_eq!(light(&d), [[0x90, 5, 127]]);
        assert!(d.panel.mapping.lights("Other", &d.remote.state, &d.panel).is_empty());
        d.learn(Target::Browse, &[0xB0, 9, 1]);
        d.send(&[0xB0, 9, 127]);
        assert_eq!(d.events, [Event::Browse(-1)]);
        // A control does a single thing, and a thing has a single control.
        d.learn(Target::Sample(2), &[0x90, 5, 127]);
        assert_eq!(d.panel.mapping.control(Target::Deck(1, DeckTarget::Phones)), None);
        d.learn(Target::Sample(2), &[0x91, 6, 127]);
        assert!(!d.send(&[0x90, 5, 127]));
    }

    #[test]
    fn a_button_is_not_learned_from_a_knob_on_its_way() {
        let mut d = Device::new();
        let play = Target::Deck(0, DeckTarget::Play);
        d.panel.mapping.learn(Some(play));
        assert!(!d.send(&[0xB0, 1, 90]) && !d.send(&[0x90, 1, 0]));
        assert_eq!(d.panel.mapping.learning(), Some(play));
        d.panel.mapping.learn(Some(Target::Crossfader));
        assert!(!d.send(&[0x90, 1, 127]));
        assert!(d.send(&[0xE2, 0, 64]));
        assert_eq!(
            d.panel.mapping.control(Target::Crossfader).unwrap().to_string(),
            "Bend · 3"
        );
        d.send(&[0xE2, 0x7F, 0x7F]);
        assert_eq!(d.remote.state.crossfader.get(), 1.0);
    }

    #[test]
    fn knobs_of_one_and_two_halves() {
        let mut d = Device::new();
        d.learn(Target::Master, &[0xB0, 3, 10]);
        d.send(&[0xB0, 3, 127]);
        assert_eq!(d.remote.state.master.get(), 1.0);
        d.send(&[0xB0, 3, 64]);
        assert!(d.send(&[0xB0, 0x23, 0]));
        assert!((d.remote.state.master.get() - 8192.0 / 16_383.0).abs() < 1e-6);
        // Now it waits for the other half, instead of moving twice.
        d.send(&[0xB0, 3, 0]);
        assert!(d.remote.state.master.get() > 0.4);
        d.send(&[0xB0, 0x23, 0]);
        assert_eq!(d.remote.state.master.get(), 0.0);
        // The low half of another knob belongs to nobody.
        assert!(!d.send(&[0xB0, 0x24, 5]));
    }

    #[test]
    fn mapping_is_saved_as_text() {
        let mut d = Device::new();
        d.learn(Target::Deck(0, DeckTarget::HotCue(3)), &[0x97, 40, 1]);
        d.learn(Target::Deck(1, DeckTarget::Tempo), &[0xE1, 0, 9]);
        let text = d.panel.mapping.text();
        let copy = Mapping::default();
        copy.read(&format!("nonsense\n{text}1\t2\tGone\tx\n"));
        assert_eq!(copy.text(), text);
        assert!(copy.wants(PAD) && !copy.wants("Other"));
        copy.clear(Target::Deck(1, DeckTarget::Tempo));
        assert_eq!(copy.get().all.len(), 1);
        // Every target can be told from the others.
        let mut ids: Vec<_> = Target::all().map(Target::id).collect();
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count);
    }
}
