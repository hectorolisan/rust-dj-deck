//! Hercules DJControl Inpulse 200 MK2.
//!
//! The low nibble of the status byte tells the part of the board: 0 the shared controls, 1 and 2 the decks, 3 to 5 the
//! same with SHIFT held, 6 and 7 the pads. Knobs and faders send 14 bits: the low half comes 0x20 controls above.

use super::{Bank, Event, FAR, JUMPS, LONG, PadMode, Panel, ROLLS};
use crate::deck::{FlipMode, ROLL_SLOT, STEMS};
use crate::dsp::FX;
use crate::engine::{Command, DECKS, DeckCommand as C, DeckState, State};
use std::time::{Duration, Instant};

/// Part of the MIDI port name, in lowercase.
pub const PORT: &str = "inpulse 200 mk2";
/// Makes the board send the position of every knob and fader.
pub const HELLO: [u8; 3] = [0xB0, 0x7F, 0x7F];

/// Steps of the jog wheel in a turn.
const TICKS: f64 = 248.0;
/// A record turns 33 and a third times a minute.
pub(super) const SCRATCH: f64 = 1.8 / TICKS;
/// The jog wheel moves this much faster with SHIFT.
const SEARCH: f64 = 8.0;
/// Seconds of nudge per step.
pub(super) const NUDGE: f64 = 0.0015;

/// Stem of each pad: vocals, melody, bass and drums.
pub const PAD_STEMS: [usize; STEMS] = [3, 2, 1, 0];

pub enum Action {
    Engine(Command),
    App(Event),
}

pub struct Mapper {
    /// Touching the top of the jog wheel stops the record, instead of nudging it.
    vinyl: [bool; DECKS],
    /// High halves waiting for the low ones.
    high: [[u8; 0x20]; 16],
    tempo: [Tempo; DECKS],
}

/// The tempo fader does nothing until it meets the tempo of the deck, which sync may have changed.
#[derive(Clone, Copy, Default)]
pub(super) struct Tempo {
    fader: Option<f64>,
    sent: Option<(f64, Instant)>,
    /// Tempo at the top, which changes with the settings.
    top: f64,
}

/// The engine shows a new tempo after a block of audio.
const TEMPO_LAG: Duration = Duration::from_millis(100);

impl Tempo {
    /// The new tempo, if the fader has the deck. `now` is the tempo of the deck.
    pub fn moved(&mut self, fader: f64, panel: &Panel, now: f64, at: Instant) -> Option<f64> {
        let last = self.fader.replace(fader).map(|last| panel.tempo(last));
        let (tempo, top) = (panel.tempo(fader), panel.tempo(1.0));
        let ours = self.top == top
            && self
                .sent
                .is_some_and(|(sent, when)| at - when < TEMPO_LAG || (sent - now).abs() < 1e-6);
        let met = last.is_none_or(|last| {
            let slack = panel.tempo_range() * 0.01;
            (last.min(tempo) - slack..=last.max(tempo) + slack).contains(&now)
        });
        if !ours && !met {
            return None;
        }
        self.sent = Some((tempo, at));
        self.top = top;
        Some(tempo)
    }
}

/// The crossfader has no notches, and one that stops just before its end would let the other deck through.
pub(super) fn settle(fader: f32) -> f32 {
    [0.0, 0.5, 1.0]
        .into_iter()
        .find(|stop| (fader - stop).abs() < 0.015)
        .unwrap_or(fader)
}

/// Signed steps of a wheel.
pub(super) fn steps(value: u8) -> f64 {
    let v = f64::from(value);
    if value < 0x40 { v } else { v - 128.0 }
}

impl Default for Mapper {
    fn default() -> Self {
        Self {
            vinyl: [true; DECKS],
            high: [[0; 0x20]; 16],
            tempo: Default::default(),
        }
    }
}

impl Mapper {
    pub fn handle(&mut self, message: &[u8], state: &State, panel: &Panel, at: Instant, mut act: impl FnMut(Action)) {
        let &[status, number, value] = message else {
            return;
        };
        let part = usize::from(status & 0x0F);
        let down = status & 0xF0 == 0x90 && value > 0;
        if let Some((d, mode)) = pad_mode(part, number).filter(|_| down) {
            // Pressed again, HOT CUE goes through its own modes.
            if mode == PadMode::HotCue && part < 3 && panel.pads(d) == Some(mode) {
                panel.next_bank(d);
            }
            panel.set_pads(d, Some(mode));
        }
        match status & 0xF0 {
            0x80 | 0x90 => match part {
                0 | 3 => self.shared_button(part == 3, number, down, act),
                1 | 2 => self.deck_button(part - 1, false, number, down, state, act),
                4 | 5 => self.deck_button(part - 4, true, number, down, state, act),
                6 | 7 => pad(part - 6, number, down, state, panel, act),
                _ => {}
            },
            0xB0 => match (part, number) {
                (0, 0x01) => act(Action::App(Event::Browse(steps(value) as i32))),
                (3, 0x01) => act(Action::App(Event::Page(steps(value) as i32))),
                (1 | 2, 0x09 | 0x0A) => {
                    let steps = steps(value);
                    // The engine decides by the hand: a wheel that is not held is nudged.
                    act(Action::Engine(Command::Deck(
                        part - 1,
                        if number == 0x0A && self.scratches(part - 1, state) {
                            C::Scratch(steps * SCRATCH)
                        } else {
                            C::Nudge(steps * NUDGE)
                        },
                    )));
                }
                (4 | 5, 0x09 | 0x0A) => {
                    let seconds = steps(value) * SCRATCH * SEARCH;
                    act(Action::Engine(Command::Deck(part - 4, C::Scratch(seconds))));
                }
                (_, 0x00..0x20) => self.high[part][usize::from(number)] = value,
                (_, 0x20..0x40) => {
                    let number = number - 0x20;
                    let high = u16::from(self.high[part][usize::from(number)]);
                    let mut knob = f32::from(high << 7 | u16::from(value)) / 16_383.0;
                    // The notch in the middle is not exact.
                    if (knob - 0.5).abs() < 0.003 {
                        knob = 0.5;
                    }
                    if let Some(command) = self.knob(part, number, knob, state, panel, at) {
                        act(Action::Engine(command));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn scratches(&self, deck: usize, state: &State) -> bool {
        self.vinyl[deck] || !state.decks[deck].playing.get()
    }

    fn shared_button(&self, shift: bool, number: u8, down: bool, mut act: impl FnMut(Action)) {
        if !down {
            return;
        }
        match (shift, number) {
            (false, 0x00) => act(Action::App(Event::Focus)),
            (true, 0x00) => act(Action::App(Event::Expand)),
            (_, 0x03) => act(Action::App(Event::Assist)),
            _ => {}
        }
    }

    fn deck_button(
        &mut self,
        d: usize,
        shift: bool,
        number: u8,
        down: bool,
        state: &State,
        mut act: impl FnMut(Action),
    ) {
        let mut deck = |c| act(Action::Engine(Command::Deck(d, c)));
        // These two also matter when released.
        match (shift, number) {
            (false, 0x06) => return deck(C::Cue(down)),
            (_, 0x08) => {
                let hold = down && (shift || self.scratches(d, state));
                return deck(C::Touch(hold));
            }
            _ if !down => {
                // SHIFT was pressed while CUE was held.
                if number == 0x06 {
                    deck(C::Cue(false));
                }
                return;
            }
            _ => {}
        }
        match (shift, number) {
            (false, 0x03) => deck(C::ToggleLoop),
            (true, 0x03) => self.vinyl[d] = !self.vinyl[d],
            (false, 0x05) => deck(C::Sync),
            (true, 0x05) => deck(C::Tempo(1.0)),
            (true, 0x06) => deck(C::Seek(0.0)),
            (false, 0x07) => deck(C::PlayPause),
            (true, 0x07) => deck(C::Stutter),
            (false, 0x09) => deck(C::ScaleLoop(0.5)),
            (false, 0x0A) => deck(C::ScaleLoop(2.0)),
            (true, 0x09) => deck(C::LoopIn),
            (true, 0x0A) => deck(C::LoopOut),
            (false, 0x0C) => deck(C::Pfl),
            (true, 0x0C) => deck(C::KeyLock(!state.decks[d].key_lock.get())),
            (false, 0x0D) => act(Action::App(Event::Load(d))),
            (true, 0x0D) => act(Action::App(Event::Unload(d))),
            _ => {}
        }
    }

    /// Knobs do the same with SHIFT, so they never disagree with their position.
    fn knob(
        &mut self,
        part: usize,
        number: u8,
        knob: f32,
        state: &State,
        panel: &Panel,
        at: Instant,
    ) -> Option<Command> {
        let d = match part {
            0 | 3 => {
                return match number {
                    0x00 => Some(Command::Crossfader(settle(knob))),
                    0x03 => Some(Command::Master(knob)),
                    0x04 => Some(Command::Phones(knob)),
                    _ => None,
                };
            }
            1 | 2 => part - 1,
            4 | 5 => part - 4,
            _ => return None,
        };
        let command = match number {
            0x00 => C::Volume(knob),
            0x01 => C::Filter(knob),
            0x02 => C::Eq(0, knob),
            0x04 => C::Eq(1, knob),
            0x05 => C::Trim(knob),
            0x08 => {
                let now = state.decks[d].tempo.get();
                C::Tempo(self.tempo[d].moved(f64::from(knob), panel, now, at)?)
            }
            _ => return None,
        };
        Some(Command::Deck(d, command))
    }

    /// Every light as (status, number, value).
    pub fn lights(&self, state: &State, panel: &Panel) -> Vec<[u8; 3]> {
        let mut lights = Vec::with_capacity(100);
        let mut light = |status: u8, number: u8, on: bool| lights.push([status, number, if on { 0x7F } else { 0 }]);
        light(0x90, 0x03, panel.assist());
        for (d, deck) in state.decks.iter().enumerate() {
            let (n, playing) = (d as u8, deck.playing.get());
            light(0x91 + n, 0x07, playing);
            light(0x91 + n, 0x06, !playing && deck.track().is_some());
            light(0x91 + n, 0x05, deck.synced.get());
            light(0x91 + n, 0x03, deck.looping.get());
            light(0x94 + n, 0x03, self.vinyl[d]);
            light(0x91 + n, 0x0C, deck.pfl.get());
            light(0x94 + n, 0x0C, deck.key_lock.get());
            let [forward, back, slower, faster] = guide(deck, &state.decks[1 - d]);
            light(0x91 + n, 0x1C, forward);
            light(0x91 + n, 0x1D, back);
            // They point at the way to move the fader.
            let (slower, faster) = if panel.tempo_reverse() {
                (faster, slower)
            } else {
                (slower, faster)
            };
            light(0x91 + n, 0x1E, slower);
            light(0x91 + n, 0x1F, faster);
            for (pad, &stem) in PAD_STEMS.iter().enumerate() {
                let modes = [
                    match panel.bank(d) {
                        Bank::Cues => deck.cue(pad).is_some(),
                        Bank::More => deck.cue(pad + 4).is_some(),
                        Bank::Jump => deck.grid().is_some(),
                        Bank::Slicer => deck.slice() == Some(pad),
                        Bank::Roll => deck.slice() == Some(ROLL_SLOT + pad),
                        Bank::Loops => deck.saved_loop(pad).is_some(),
                        Bank::Flip => match pad {
                            0 => deck.flip_mode() == FlipMode::Recording,
                            1 => deck.flip_mode() == FlipMode::Playing,
                            2 => deck.flip_auto.get(),
                            _ => deck.flip_len() > 0,
                        },
                    },
                    deck.has_stems.get() && !deck.muted[stem].get(),
                    if pad < FX {
                        deck.fx[pad].get()
                    } else {
                        deck.fx_target().is_some()
                    },
                    state.samples[d * 4 + pad].get(),
                ];
                for (mode, on) in modes.into_iter().enumerate() {
                    let number = (mode * 0x10 + pad) as u8;
                    light(0x96 + n, number, on);
                    light(0x96 + n, number + 8, on);
                }
            }
        }
        // Blue.
        lights.push([0x90, 0x04, 0x05]);
        lights
    }
}

/// Mode that a button chooses. The pads tell it too, in case it changed while nobody listened.
fn pad_mode(part: usize, number: u8) -> Option<(usize, PadMode)> {
    let (d, mode) = match (part, number) {
        // The last two are the same buttons with SHIFT, which does not change the part here.
        (1 | 2, 0x0F..=0x12) => (part - 1, number - 0x0F),
        (6 | 7, _) => (part - 6, number >> 4),
        _ => return None,
    };
    Some((d, *PadMode::ALL.get(usize::from(mode))?))
}

fn pad(d: usize, number: u8, down: bool, state: &State, panel: &Panel, mut act: impl FnMut(Action)) {
    let deck = &state.decks[d];
    let (mode, shift, pad) = (number >> 4, number & 8 != 0, usize::from(number & 7));
    if pad > 3 {
        return;
    }
    let mut send = |c| act(Action::Engine(Command::Deck(d, c)));
    let bank = panel.bank(d);
    let cue = if bank == Bank::More { pad + 4 } else { pad };
    let slice = deck.slice().filter(|s| s % ROLL_SLOT == pad);
    match (mode, shift, slice) {
        // A slice ends with its pad, even if the mode changed.
        (0, _, Some(slot)) if !down => send(C::Slice(slot, 0.0, false)),
        (0, _, _) if !matches!(bank, Bank::Cues | Bank::More) => match bank {
            Bank::Roll => send(C::Roll(pad, ROLLS[pad] * if shift { LONG } else { 1.0 }, down)),
            Bank::Slicer => send(C::Slice(pad, if shift { 0.5 } else { 1.0 }, down)),
            _ if !down => {}
            Bank::Jump => send(C::BeatJump(JUMPS[pad] * if shift { FAR } else { 1.0 })),
            Bank::Flip => send(match pad {
                0 => C::FlipRecord,
                1 => C::FlipPlay,
                2 => C::FlipAuto(!deck.flip_auto.get()),
                _ => C::FlipClear,
            }),
            _ if shift => send(C::ClearLoop(pad)),
            _ => send(C::SavedLoop(pad)),
        },
        (0, true, _) if down => send(C::ClearCue(cue)),
        (0, _, _) if down => send(C::HotCue(cue, true)),
        // The bank, or SHIFT, may have changed while the pad was held.
        (0, _, _) => {
            send(C::HotCue(pad, false));
            send(C::HotCue(pad + 4, false));
        }
        // Held effects.
        (2, true, _) if pad < FX => send(C::Fx(pad, down)),
        _ if !down => {}
        (1, _, _) if !deck.has_stems.get() => act(Action::App(Event::Separate(d))),
        (1, false, _) => {
            let stem = PAD_STEMS[pad];
            send(C::Mute(stem, !deck.muted[stem].get()));
        }
        (1, true, _) => send(C::Solo(PAD_STEMS[pad])),
        (2, false, _) if pad < FX => send(C::Fx(pad, !deck.fx[pad].get())),
        (2, false, _) => send(C::FxTarget(next_target(deck.fx_target()))),
        (2, true, _) => send(C::FxTarget(None)),
        (3, false, _) => act(Action::Engine(Command::PlaySample(d * 4 + pad))),
        (3, true, _) => act(Action::Engine(Command::StopSample(d * 4 + pad))),
        _ => {}
    }
}

/// Whole track, then each stem in the order of the pads.
pub fn next_target(target: Option<usize>) -> Option<usize> {
    match target {
        None => Some(PAD_STEMS[0]),
        Some(t) => {
            let at = PAD_STEMS.iter().position(|s| *s == t)?;
            PAD_STEMS.get(at + 1).copied()
        }
    }
}

/// Arrows of the beatmatch guide: push the wheel forward or back, slow down or speed up.
/// Its button on the board turns the lights off by itself.
fn guide(deck: &DeckState, other: &DeckState) -> [bool; 4] {
    let (Some(ours), Some(theirs)) = (deck.grid(), other.grid()) else {
        return [false; 4];
    };
    let tempo = ours.bpm * deck.tempo.get() - theirs.bpm * other.tempo.get();
    let mut arrows = [false, false, tempo > 0.1, tempo < -0.1];
    if deck.playing.get() && other.playing.get() {
        let gap = ours.beats_at(deck.position.get()) - theirs.beats_at(other.position.get());
        let gap = gap - gap.round();
        arrows[0] = gap < -0.02;
        arrows[1] = gap > 0.02;
    }
    arrows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deck::{Audio, Grid, HOT_CUES, Stems, Track};
    use crate::engine::{Engine, Remote};
    use std::sync::Arc;

    struct Board {
        mapper: Mapper,
        engine: Engine,
        remote: Arc<Remote>,
        panel: Panel,
        at: Instant,
        events: Vec<Event>,
    }

    impl Board {
        fn new() -> Self {
            let (engine, remote) = Engine::new(44_100);
            for d in 0..2 {
                let track = Track {
                    id: d as i64 + 1,
                    audio: Audio::new(44_100, vec![[0.1; 2]; 44_100 * 30]),
                    grid: Some(Grid { bpm: 120.0, first: 0.0 }),
                    cues: [None; HOT_CUES],
                    loops: Default::default(),
                    flip: vec![],
                    flip_auto: false,
                    loudness: None,
                };
                remote.deck(d, C::Load(Some(Arc::new(track))));
            }
            let mut board = Self {
                mapper: Mapper::default(),
                engine,
                remote,
                panel: Panel::default(),
                at: Instant::now(),
                events: vec![],
            };
            // Up is faster in these tests, which reads better.
            board.panel.set_tempo_reverse(false);
            board.run(1);
            board
        }

        fn run(&mut self, blocks: usize) {
            let mut out = [0.0; 441 * 4];
            for _ in 0..blocks {
                self.engine.process(&mut out, 4);
                self.at += Duration::from_millis(10);
            }
        }

        fn send(&mut self, message: [u8; 3]) {
            let state = &self.remote.state;
            self.mapper.handle(&message, state, &self.panel, self.at, |a| match a {
                Action::Engine(c) => self.remote.send(c),
                Action::App(e) => self.events.push(e),
            });
            self.run(1);
        }

        fn press(&mut self, status: u8, number: u8) {
            self.send([status, number, 0x7F]);
            self.send([status, number, 0]);
        }

        fn knob(&mut self, status: u8, number: u8, value: u16) {
            self.send([status, number, (value >> 7) as u8]);
            self.send([status, number + 0x20, (value & 0x7F) as u8]);
        }

        fn deck(&self, d: usize) -> &DeckState {
            &self.remote.state.decks[d]
        }

        fn lit(&self, status: u8, number: u8) -> bool {
            let lights = self.mapper.lights(&self.remote.state, &self.panel);
            lights.iter().any(|l| l[0] == status && l[1] == number && l[2] > 0)
        }
    }

    #[test]
    fn transport_of_both_decks() {
        let mut b = Board::new();
        for (d, status) in [(0, 0x91), (1, 0x92)] {
            assert!(b.lit(status, 0x06) && !b.lit(status, 0x07));
            b.press(status, 0x07);
            assert!(b.deck(d).playing.get() && b.lit(status, 0x07));
            b.press(status, 0x0C);
            assert!(b.deck(d).pfl.get() && b.lit(status, 0x0C));
            b.press(status, 0x03);
            assert!(b.deck(d).looping.get() && b.lit(status, 0x03));
            b.press(status, 0x09);
            assert_eq!(b.deck(d).loop_beats.get(), 2.0);
            b.press(status, 0x0A);
            assert_eq!(b.deck(d).loop_beats.get(), 4.0);
            b.press(status, 0x06);
            assert!(!b.deck(d).playing.get());
        }
    }

    #[test]
    fn shift_layer() {
        let mut b = Board::new();
        b.press(0x91, 0x07);
        b.run(100);
        b.press(0x94, 0x09);
        b.run(50);
        b.press(0x94, 0x0A);
        let (start, end) = b.deck(0).bounds().unwrap();
        assert!((end - start - 0.52).abs() < 0.03);
        b.press(0x94, 0x06);
        assert!(b.deck(0).position.get() < 0.1);
        b.knob(0xB1, 0x08, 16_383);
        assert!((b.deck(0).tempo.get() - 1.08).abs() < 1e-6);
        b.press(0x94, 0x05);
        assert_eq!(b.deck(0).tempo.get(), 1.0);
        // The fader is far from the tempo now: it must come back through it.
        b.run(20);
        b.knob(0xB1, 0x08, 16_000);
        assert_eq!(b.deck(0).tempo.get(), 1.0);
        b.knob(0xB1, 0x08, 7_000);
        assert!(b.deck(0).tempo.get() < 1.0);
    }

    #[test]
    fn hot_cue_goes_through_its_modes() {
        let mut b = Board::new();
        b.panel.turn_bank(Bank::More, false);
        b.panel.turn_bank(Bank::Roll, false);
        b.press(0x91, 0x0F);
        assert_eq!(b.panel.bank(0), Bank::Cues);
        b.press(0x91, 0x0F);
        assert_eq!((b.panel.bank(0), b.panel.bank(1)), (Bank::Jump, Bank::Cues));
        b.press(0x96, 0x03);
        assert!((b.deck(0).position.get() - 2.0).abs() < 1e-6 && b.lit(0x96, 0x03));
        // SHIFT jumps further.
        b.press(0x96, 0x0A);
        assert!((b.deck(0).position.get() - 6.0).abs() < 1e-6);
        b.press(0x91, 0x0F);
        b.press(0x91, 0x07);
        b.send([0x96, 0x01, 0x7F]);
        b.run(200);
        assert!(b.lit(0x96, 0x01) && (6.4..7.1).contains(&b.deck(0).position.get()));
        // The pad still ends its slice after the mode changes.
        b.press(0x91, 0x0F);
        b.send([0x96, 0x01, 0]);
        assert!(b.deck(0).slice().is_none() && b.deck(0).position.get() > 7.9);
        b.press(0x96, 0x02);
        assert!(b.deck(0).looping.get() && b.lit(0x96, 0x02));
        b.press(0x96, 0x0A);
        assert_eq!(b.deck(0).saved_loop(2), None);
        // Other modes of the pads come back to the same one.
        b.press(0x91, 0x10);
        b.press(0x91, 0x0F);
        assert_eq!(b.panel.bank(0), Bank::Loops);
        b.press(0x91, 0x0F);
        b.press(0x96, 0x00);
        assert!(b.lit(0x96, 0x00) && !b.lit(0x96, 0x03));
        b.press(0x91, 0x03);
        b.press(0x94, 0x06);
        assert!(b.lit(0x96, 0x03));
        b.press(0x96, 0x01);
        assert!(b.lit(0x96, 0x01) && !b.lit(0x96, 0x00));
        b.press(0x96, 0x03);
        assert!(!b.lit(0x96, 0x01) && !b.lit(0x96, 0x03));
        b.press(0x91, 0x0F);
        assert_eq!(b.panel.bank(0), Bank::Cues);
    }

    #[test]
    fn more_cues_and_rolls() {
        let mut b = Board::new();
        b.panel.set_bank(0, Bank::More);
        b.press(0x96, 0x02);
        assert!(b.deck(0).cue(6).is_some() && b.deck(0).cue(2).is_none() && b.lit(0x96, 0x02));
        b.panel.set_bank(0, Bank::Cues);
        b.press(0x91, 0x07);
        assert!(!b.lit(0x96, 0x02));
        b.panel.set_bank(0, Bank::More);
        b.press(0x96, 0x0A);
        assert!(b.deck(0).cue(6).is_none());
        b.panel.set_bank(0, Bank::Roll);
        let before = b.deck(0).position.get();
        b.send([0x96, 0x01, 0x7F]);
        b.run(100);
        assert!(b.lit(0x96, 0x01) && b.deck(0).position.get() < before + 0.2);
        // It ends with its pad, whatever the mode is by then.
        b.panel.set_bank(0, Bank::Cues);
        b.send([0x96, 0x01, 0]);
        assert!(b.deck(0).slice().is_none() && b.deck(0).position.get() > before + 0.5);
    }

    #[test]
    fn hot_cue_skips_the_modes_that_are_off() {
        let mut b = Board::new();
        b.panel.set_bank(0, Bank::Slicer);
        for bank in [Bank::More, Bank::Jump, Bank::Slicer, Bank::Roll, Bank::Flip, Bank::Cues] {
            b.panel.turn_bank(bank, false);
        }
        assert!(b.panel.bank(0) == Bank::Cues && b.panel.has_bank(Bank::Cues));
        b.press(0x91, 0x0F);
        for bank in [Bank::Loops, Bank::Cues, Bank::Loops] {
            b.press(0x91, 0x0F);
            assert_eq!(b.panel.bank(0), bank);
        }
        b.panel.turn_bank(Bank::Loops, false);
        b.press(0x91, 0x0F);
        assert_eq!(b.panel.bank(0), Bank::Cues);
        b.panel.turn_bank(Bank::Flip, true);
        b.press(0x91, 0x0F);
        assert_eq!(b.panel.bank(0), Bank::Flip);
    }

    #[test]
    fn pad_mode_is_known() {
        let mut b = Board::new();
        assert_eq!(b.panel.pads(0), None);
        for (status, number, deck, mode) in [
            (0x91, 0x10, 0, PadMode::Stems),
            (0x92, 0x0F, 1, PadMode::HotCue),
            (0x91, 0x11, 0, PadMode::Fx),
            (0x92, 0x12, 1, PadMode::Sampler),
            (0x96, 0x12, 0, PadMode::Stems),
            (0x97, 0x29, 1, PadMode::Fx),
        ] {
            b.press(status, number);
            assert_eq!(b.panel.pads(deck), Some(mode));
        }
        b.press(0x91, 0x07);
        assert_eq!(b.panel.pads(0), Some(PadMode::Stems));
    }

    #[test]
    fn shift_and_headphones_lock_the_key() {
        let mut b = Board::new();
        b.press(0x95, 0x0C);
        assert!(b.deck(1).key_lock.get() && b.lit(0x95, 0x0C));
        assert!(!b.deck(0).key_lock.get() && !b.deck(1).pfl.get());
        b.press(0x95, 0x0C);
        assert!(!b.deck(1).key_lock.get() && !b.lit(0x95, 0x0C));
    }

    #[test]
    fn fast_fader_moves_are_followed() {
        let mut b = Board::new();
        for value in [8192, 4000, 0, 9000, 16_383] {
            b.knob(0xB2, 0x08, value);
        }
        assert!((b.deck(1).tempo.get() - 1.08).abs() < 1e-6);
    }

    #[test]
    fn tempo_fader_can_be_reversed() {
        assert!(Panel::default().tempo(0.0) > 1.0);
        let mut b = Board::new();
        b.knob(0xB1, 0x08, 16_383);
        b.run(20);
        let tempo = b.deck(0).tempo.get();
        assert!((tempo - 1.08).abs() < 1e-6 && b.panel.tempo_fader(tempo) > 0.999);
        b.panel.set_tempo_reverse(true);
        assert!(b.panel.tempo_fader(tempo) < 0.001);
        // The deck keeps its tempo until the fader goes through it.
        b.knob(0xB1, 0x08, 16_000);
        b.run(20);
        assert_eq!(b.deck(0).tempo.get(), tempo);
        b.knob(0xB1, 0x08, 0);
        b.run(20);
        b.knob(0xB1, 0x08, 12_287);
        assert!((b.deck(0).tempo.get() - 0.96).abs() < 1e-4);
    }

    #[test]
    fn new_tempo_range_does_not_jump() {
        let mut b = Board::new();
        b.knob(0xB1, 0x08, 16_383);
        b.run(20);
        b.panel.set_tempo_range(50);
        b.knob(0xB1, 0x08, 16_300);
        assert!((b.deck(0).tempo.get() - 1.08).abs() < 1e-6);
    }

    #[test]
    fn synced_deck_waits_for_its_fader() {
        let mut b = Board::new();
        b.knob(0xB2, 0x08, 0);
        b.knob(0xB1, 0x08, 12_000);
        b.press(0x92, 0x05);
        b.run(20);
        let synced = b.deck(1).tempo.get();
        // Far from the tempo it does nothing: it takes over when it goes through it.
        b.run(100);
        b.knob(0xB2, 0x08, 4_000);
        assert!(b.deck(1).synced.get() && b.lit(0x92, 0x05));
        assert_eq!(b.deck(1).tempo.get(), synced);
        b.knob(0xB2, 0x08, 16_383);
        assert!(!b.deck(1).synced.get());
        assert!((b.deck(1).tempo.get() - 1.08).abs() < 1e-6);
        assert!((b.deck(0).tempo.get() - synced).abs() < 1e-9);
    }

    #[test]
    fn knobs_and_faders() {
        let mut b = Board::new();
        // What the board answers to HELLO with everything in the middle.
        for number in [0x01, 0x02, 0x04, 0x05] {
            b.knob(0xB2, number, 0x40 << 7);
        }
        let d = b.deck(1);
        let knobs = [d.filter.get(), d.eq[0].get(), d.eq[1].get(), d.trim.get()];
        assert_eq!(knobs, [0.5; 4]);
        b.knob(0xB1, 0x00, 0);
        assert_eq!(b.deck(0).volume.get(), 0.0);
        b.knob(0xB0, 0x00, 16_383);
        assert_eq!(b.remote.state.crossfader.get(), 1.0);
        for (value, stop) in [(200, 0.0), (8_402, 0.5), (16_200, 1.0)] {
            b.knob(0xB0, 0x00, value);
            assert_eq!(b.remote.state.crossfader.get(), stop);
        }
        b.knob(0xB0, 0x00, 12_287);
        assert!((b.remote.state.crossfader.get() - 0.75).abs() < 1e-3);
        b.knob(0xB0, 0x03, 0);
        b.knob(0xB0, 0x04, 0);
        assert_eq!((b.remote.state.master.get(), b.remote.state.phones.get()), (0.0, 0.0));
    }

    #[test]
    fn jog_wheel() {
        let mut b = Board::new();
        b.press(0x91, 0x07);
        b.run(100);
        b.send([0x91, 0x08, 0x7F]);
        b.run(10);
        let held = b.deck(0).position.get();
        for _ in 0..124 {
            b.send([0xB1, 0x0A, 0x7F]);
        }
        b.run(10);
        // Half a turn back.
        assert!((held - b.deck(0).position.get() - 0.9).abs() < 0.03);
        b.send([0x91, 0x08, 0]);
        b.run(20);
        assert!(b.deck(0).position.get() > held - 0.9 + 0.1);
        // Without vinyl mode the top only nudges.
        b.press(0x94, 0x03);
        let before = b.deck(0).position.get();
        b.send([0x91, 0x08, 0x7F]);
        b.send([0xB1, 0x0A, 1]);
        b.run(98);
        assert!((b.deck(0).position.get() - before - 1.0).abs() < 0.05);
    }

    #[test]
    fn every_pad_mode() {
        let mut b = Board::new();
        b.press(0x97, 0x01);
        assert!(b.deck(1).cue(1).is_some() && b.lit(0x97, 0x01));
        b.press(0x97, 0x09);
        assert!(b.deck(1).cue(1).is_none() && !b.lit(0x97, 0x01));

        // Without stems the pads ask for them.
        b.press(0x96, 0x10);
        assert!(matches!(b.events[..], [Event::Separate(0)]));
        assert!(!b.deck(0).muted[3].get());
        let stems = Stems {
            rate: 44_100,
            parts: std::array::from_fn(|_| vec![]),
        };
        b.remote.deck(0, C::Stems(1, Arc::new(stems)));
        b.run(1);
        b.press(0x96, 0x10);
        assert!(b.deck(0).muted[3].get());
        b.press(0x96, 0x1B);
        let muted: Vec<bool> = b.deck(0).muted.iter().map(|m| m.get()).collect();
        assert_eq!(muted, [false, true, true, true]);

        b.press(0x96, 0x21);
        assert!(b.deck(0).fx[1].get() && b.lit(0x96, 0x21));
        b.send([0x96, 0x28, 0x7F]);
        assert!(b.deck(0).fx[0].get());
        b.send([0x96, 0x28, 0]);
        assert!(!b.deck(0).fx[0].get());
        b.press(0x96, 0x23);
        assert_eq!(b.deck(0).fx_target(), Some(3));
        b.press(0x96, 0x2B);
        assert_eq!(b.deck(0).fx_target(), None);

        let sound = Audio::new(44_100, vec![[0.1; 2]; 44_100]);
        b.remote.send(Command::LoadSample(6, Some(Arc::new(sound))));
        b.press(0x97, 0x32);
        assert!(b.remote.state.samples[6].get() && b.lit(0x97, 0x32));
        b.press(0x97, 0x3A);
        assert!(!b.remote.state.samples[6].get());
    }

    #[test]
    fn effects_go_around_the_stems() {
        let mut seen = vec![None];
        while let Some(t) = next_target(*seen.last().unwrap()) {
            seen.push(Some(t));
        }
        assert_eq!(seen, [None, Some(3), Some(2), Some(1), Some(0)]);
    }

    #[test]
    fn browser() {
        let mut b = Board::new();
        b.send([0xB0, 0x01, 0x01]);
        b.send([0xB0, 0x01, 0x7F]);
        b.send([0xB3, 0x01, 0x01]);
        for (status, number) in [(0x90, 0), (0x93, 0), (0x90, 3), (0x92, 0x0D), (0x95, 0x0D)] {
            b.press(status, number);
        }
        use Event::*;
        assert_eq!(
            b.events,
            [
                Browse(1),
                Browse(-1),
                Page(1),
                Focus,
                Expand,
                Assist,
                Load(1),
                Unload(1)
            ]
        );
    }

    #[test]
    fn guide_points_the_way() {
        let mut b = Board::new();
        b.press(0x91, 0x07);
        b.press(0x92, 0x07);
        b.knob(0xB1, 0x08, 0);
        assert!(b.lit(0x91, 0x1F) && !b.lit(0x91, 0x1E));
        assert!(b.lit(0x92, 0x1E) && !b.lit(0x92, 0x1F));
        // Deck 1 is slower and has fallen behind.
        b.run(100);
        assert!(b.lit(0x91, 0x1C) && b.lit(0x92, 0x1D));
    }

    #[test]
    fn ignores_noise() {
        let mut b = Board::new();
        let state = b.remote.state.clone();
        for message in [&[][..], &[0xF8], &[0x90, 0x00], &[0xF0, 1, 2, 3, 0xF7]] {
            b.mapper
                .handle(message, &state, &b.panel, b.at, |_| panic!("{message:?}"));
        }
        for status in 0x80..=0xFFu8 {
            for number in 0..0x80 {
                b.mapper.handle(&[status, number, 0x7F], &state, &b.panel, b.at, |_| {});
            }
        }
    }
}
