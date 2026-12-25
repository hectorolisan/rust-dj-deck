//! The mixer that runs in the audio callback, and the `Remote` that everything else uses to drive it.
//! The callback never locks, allocates or frees: commands come in and old sounds go out through lock-free queues.

use crate::deck::{
    Audio, Bounds, Curve, Deck, FLIP, FlipMode, Grid, HOT_CUES, LOOPS, Leap, MAX_MOTOR, Motor, STEMS, Stems, Track,
};
use crate::dsp::{Eq, FX, Filter, Frame, Fx, Limiter, SILENT, Smooth, add, scale};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, OnceLock};

pub const DECKS: usize = 2;
pub const SAMPLES: usize = 8;
/// Beat length for the echo of a track without BPM.
const DEFAULT_BEAT: f64 = 0.5;

pub enum DeckCommand {
    Load(Option<Arc<Track>>),
    /// Stems of the track with this id, ignored if another one was loaded meanwhile.
    Stems(i64, Arc<Stems>),
    Grid(i64, Option<Grid>),
    PlayPause,
    /// Slows down to a stop like a turntable, or takes the track back.
    Brake,
    Motor(Motor),
    /// Plays from the cue point.
    Stutter,
    Cue(bool),
    Seek(f64),
    HotCue(usize, bool),
    ClearCue(usize),
    /// Beats, negative to go back.
    BeatJump(f64),
    /// Slot of the bar, beats that repeat, and whether the pad is held.
    Slice(usize, f64, bool),
    SavedLoop(usize),
    ClearLoop(usize),
    /// Beats that cues, loops and jumps are rounded to, 0 for off.
    Quantize(f64),
    /// Starts or stops.
    FlipRecord,
    FlipPlay,
    FlipStop,
    FlipAuto(bool),
    FlipClear,
    KeyLock(bool),
    /// Semitones.
    KeyShift(i32),
    ToggleLoop,
    /// Changes the size of the loop by a factor.
    ScaleLoop(f64),
    LoopIn,
    LoopOut,
    Sync,
    Tempo(f64),
    Touch(bool),
    Scratch(f64),
    Nudge(f64),
    /// Knobs go from 0 to 1 with the neutral position in the middle.
    Trim(f32),
    Eq(usize, f32),
    Filter(f32),
    Volume(f32),
    Pfl,
    Fx(usize, bool),
    /// Next stem for the effects, after the last one comes the whole track.
    FxTarget(Option<usize>),
    Mute(usize, bool),
    /// Only this stem, or all of them if it already was alone.
    Solo(usize),
}

pub enum Command {
    Deck(usize, DeckCommand),
    /// 0 is the left deck, 1 the right one.
    Crossfader(f32),
    Crossfade(Crossfade),
    Master(f32),
    /// Volume of the headphones.
    Phones(f32),
    LoadSample(usize, Option<Arc<Audio>>),
    PlaySample(usize),
    StopSample(usize),
    /// Queue that gets the mix, until there is none.
    Record(Option<Producer<Frame>>),
    SyncMode(SyncMode),
}

/// Sounds the callback is done with, freed elsewhere.
#[expect(dead_code, reason = "only held to be dropped")]
enum Trash {
    Track(Arc<Track>),
    Stems(Arc<Stems>),
    Audio(Arc<Audio>),
    Record(Producer<Frame>),
}

#[derive(Default)]
pub struct F64(AtomicU64);

impl F64 {
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Relaxed))
    }

    fn set(&self, v: f64) {
        self.0.store(v.to_bits(), Relaxed);
    }
}

#[derive(Default)]
pub struct F32(AtomicU32);

impl F32 {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }

    fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed);
    }
}

#[derive(Default)]
pub struct Flag(AtomicBool);

impl Flag {
    pub fn get(&self) -> bool {
        self.0.load(Relaxed)
    }

    pub(crate) fn set(&self, v: bool) {
        self.0.store(v, Relaxed);
    }
}

struct Leaps {
    all: [(F64, F64); FLIP],
    count: AtomicU32,
    revision: AtomicU32,
}

impl Default for Leaps {
    fn default() -> Self {
        Self {
            all: std::array::from_fn(|_| Default::default()),
            count: Default::default(),
            revision: Default::default(),
        }
    }
}

/// Optional times are NaN when missing.
#[derive(Default)]
pub struct DeckState {
    /// 0 when empty.
    track: AtomicU64,
    pub position: F64,
    pub seconds: F64,
    pub playing: Flag,
    pub braking: Flag,
    brake: F32,
    spin_up: F32,
    curve: AtomicU32,
    pub tempo: F64,
    pub synced: Flag,
    bpm: F64,
    first_beat: F64,
    cues: [F64; HOT_CUES],
    loops: [(F64, F64); LOOPS],
    /// Beats, 0 when it is off.
    pub quantize: F64,
    slice: AtomicU32,
    flip: Leaps,
    flip_mode: AtomicU32,
    pub flip_auto: Flag,
    pub key_lock: Flag,
    key_shift: AtomicI32,
    pub looping: Flag,
    pub loop_beats: F64,
    loop_start: F64,
    loop_end: F64,
    pub trim: F32,
    pub eq: [F32; 2],
    pub filter: F32,
    pub volume: F32,
    pub pfl: Flag,
    pub fx: [Flag; FX],
    fx_target: AtomicU32,
    pub has_stems: Flag,
    pub muted: [Flag; STEMS],
    /// Peak of the last block, after the trim.
    pub level: F32,
}

fn some(v: f64) -> Option<f64> {
    (!v.is_nan()).then_some(v)
}

impl DeckState {
    pub fn track(&self) -> Option<i64> {
        Some(self.track.load(Relaxed) as i64).filter(|id| *id != 0)
    }

    pub fn grid(&self) -> Option<Grid> {
        some(self.bpm.get()).map(|bpm| Grid {
            bpm,
            first: self.first_beat.get(),
        })
    }

    pub fn motor(&self) -> Motor {
        Motor {
            brake: self.brake.get(),
            spin_up: self.spin_up.get(),
            curve: Curve::from(self.curve.load(Relaxed)),
        }
    }

    pub fn cue(&self, slot: usize) -> Option<f64> {
        some(self.cues[slot].get())
    }

    pub fn saved_loop(&self, slot: usize) -> Option<Bounds> {
        let (start, end) = &self.loops[slot];
        some(start.get()).map(|start| (start, end.get()))
    }

    pub fn flip_mode(&self) -> FlipMode {
        match self.flip_mode.load(Relaxed) {
            1 => FlipMode::Recording,
            2 => FlipMode::Playing,
            _ => FlipMode::Off,
        }
    }

    pub fn flip_len(&self) -> usize {
        self.flip.count.load(Relaxed) as usize
    }

    pub fn flip(&self) -> Vec<Leap> {
        let all = self.flip.all.iter().take(self.flip_len());
        all.map(|(at, to)| (at.get(), to.get())).collect()
    }

    /// Semitones that the key was moved.
    pub fn key_shift(&self) -> i32 {
        self.key_shift.load(Relaxed)
    }

    /// Slot of the slicer that is held.
    pub fn slice(&self) -> Option<usize> {
        (self.slice.load(Relaxed) as usize).checked_sub(1)
    }

    pub fn bounds(&self) -> Option<Bounds> {
        some(self.loop_start.get()).map(|start| (start, self.loop_end.get()))
    }

    pub fn fx_target(&self) -> Option<usize> {
        Some(self.fx_target.load(Relaxed) as usize).filter(|t| *t < STEMS)
    }
}

#[derive(Default)]
pub struct State {
    pub decks: [DeckState; DECKS],
    pub crossfader: F32,
    fade_power: Flag,
    fade_speed: F32,
    fade_reverse: Flag,
    fade_off: Flag,
    pub master: F32,
    pub phones: F32,
    /// The sound card of the board applies its own master and headphone knobs: here they are only shown.
    pub board_volume: Flag,
    pub level: F32,
    pub samples: [Flag; SAMPLES],
    /// The disk was too slow and the recording lost some sound.
    pub record_gap: Flag,
    sync: AtomicU32,
    /// Commands done.
    done: AtomicU64,
}

impl State {
    /// Something changes without anyone touching it.
    pub fn moving(&self) -> bool {
        // Under this the meters are empty.
        let heard = |level: &F32| level.get() > 0.005;
        let deck = |d: &DeckState| d.playing.get() || d.braking.get() || heard(&d.level);
        self.decks.iter().any(deck) || heard(&self.level) || self.samples.iter().any(Flag::get)
    }

    pub fn crossfade(&self) -> Crossfade {
        Crossfade {
            power: self.fade_power.get(),
            speed: self.fade_speed.get(),
            reverse: self.fade_reverse.get(),
            off: self.fade_off.get(),
        }
    }

    pub fn sync(&self) -> SyncMode {
        self.sync.load(Relaxed).into()
    }
}

/// Handle to the engine, shared by the interface and the controller.
pub struct Remote {
    commands: Mutex<Producer<Command>>,
    trash: Mutex<Consumer<Trash>>,
    pub rate: u32,
    pub state: Arc<State>,
    /// Commands sent.
    sent: AtomicU64,
    changed: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Remote {
    pub fn send(&self, command: Command) {
        // Full only when the audio is stopped: there is nobody to drive.
        if self.commands.lock().unwrap().push(command).is_ok() {
            self.sent.fetch_add(1, Relaxed);
        }
        self.wake();
    }

    /// `wake` is called when there may be something new to show, from any thread but the one of the sound.
    pub fn on_change(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.changed.set(Box::new(wake));
    }

    pub fn wake(&self) {
        if let Some(wake) = self.changed.get() {
            wake();
        }
    }

    /// Some commands are not in `state` yet.
    pub fn pending(&self) -> bool {
        self.state.done.load(Acquire) != self.sent.load(Relaxed)
    }

    pub fn deck(&self, deck: usize, command: DeckCommand) {
        self.send(Command::Deck(deck, command));
    }

    /// Frees the sounds the engine let go.
    pub fn collect(&self) {
        while self.trash.lock().unwrap().pop().is_ok() {}
    }
}

/// Gain of a knob: silence, unity in the middle, `max` at the end.
fn knob_gain(knob: f32, max: f32) -> f32 {
    let k = knob.clamp(0.0, 1.0) * 2.0;
    if k <= 1.0 { k * k } else { 1.0 + (k - 1.0) * (max - 1.0) }
}

/// How the crossfader goes from one deck to the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossfade {
    /// One deck gives way to the other with the same loudness, instead of both in full in the middle.
    pub power: bool,
    /// From 0, a change along the whole way, to 1, a cut: at the ends, or in the middle with constant power.
    pub speed: f32,
    pub reverse: bool,
    /// Both decks play in full wherever it is.
    pub off: bool,
}

impl Default for Crossfade {
    /// Both decks play in full in the middle.
    fn default() -> Self {
        Self {
            power: false,
            speed: 0.5,
            reverse: false,
            off: false,
        }
    }
}

impl Crossfade {
    /// Gains of both decks for a position from 0 to 1.
    pub fn gains(self, x: f32) -> [f32; DECKS] {
        if self.off {
            return [1.0; DECKS];
        }
        let x = if self.reverse { 1.0 - x } else { x };
        let way = (1.0 - self.speed).max(0.02);
        if self.power {
            let x = ((x - 0.5) / way + 0.5).clamp(0.0, 1.0);
            [1.0 - x, x].map(|open| (open * std::f32::consts::FRAC_PI_2).sin())
        } else {
            [1.0 - x, x].map(|open| (open / way).min(1.0))
        }
    }
}

/// What SYNC does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SyncMode {
    /// Takes the tempo and the beat of the other deck.
    #[default]
    Beat,
    /// Takes the tempo only.
    Tempo,
    /// Takes both and does not let go: it follows the fader, the jumps and the loops of the other deck.
    Smart,
}

impl From<u32> for SyncMode {
    fn from(v: u32) -> Self {
        match v {
            1 => Self::Tempo,
            2 => Self::Smart,
            _ => Self::Beat,
        }
    }
}

/// Frames of silence after which the filters of a deck rest.
const RING: u32 = 1000;

struct Channel {
    deck: Deck,
    synced: bool,
    /// The jog wheel moved the beat on purpose: SYNC leaves it there.
    slipped: bool,
    trim: f32,
    trim_level: Smooth,
    eq_knobs: [f32; 2],
    eq: Eq,
    filter: Filter,
    volume: f32,
    level: Smooth,
    pfl: bool,
    fx_on: [bool; FX],
    fx_target: Option<usize>,
    fx: Fx,
    peak: f32,
    /// Frames without any sound.
    quiet: u32,
}

impl Channel {
    fn new(rate: f32) -> Self {
        Self {
            deck: Deck::new(rate),
            synced: false,
            slipped: false,
            trim: 0.5,
            trim_level: Smooth::new(1.0, 5.0, rate),
            eq_knobs: [0.5; 2],
            eq: Eq::new(rate),
            filter: Filter::new(rate),
            volume: 1.0,
            level: Smooth::new(1.0, 3.0, rate),
            pfl: false,
            fx_on: [false; FX],
            fx_target: None,
            fx: Fx::new(rate),
            peak: 0.0,
            quiet: 0,
        }
    }

    /// Sound before the fader.
    fn run(&mut self, beat: f32) -> Frame {
        let (wet, dry) = self.deck.run(self.fx_target.filter(|_| self.deck.stems.is_some()));
        let x = add(self.fx.run(wet, beat), dry);
        // The filters ring for a moment and then go down to numbers so small that they are very slow.
        let silent = x == [0.0; 2];
        if silent && self.quiet > RING {
            return x;
        }
        let x = scale(x, self.trim_level.next());
        self.peak = self.peak.max(x[0].abs()).max(x[1].abs());
        let x = self.eq.run(x);
        let x = self.filter.run(x);
        self.quiet = if silent && x.iter().all(|v| v.abs() < SILENT) {
            self.quiet + 1
        } else {
            0
        };
        x
    }
}

struct Sampler {
    sound: Option<Arc<Audio>>,
    at: Option<f64>,
}

/// Channels 3-4 are the headphones of a controller. With more channels they are speakers of a home theater.
// shortcut: studio cards with 6 outputs or more have no headphones, let the user choose the pair when asked.
pub fn has_phones(channels: usize) -> bool {
    channels == 4
}

pub struct Engine {
    rate: f32,
    commands: Consumer<Command>,
    trash: Producer<Trash>,
    state: Arc<State>,
    channels: [Channel; DECKS],
    crossfader: f32,
    crossfade: Crossfade,
    fade: [Smooth; DECKS],
    master: f32,
    master_level: Smooth,
    phones_volume: f32,
    phones_level: Smooth,
    samplers: [Sampler; SAMPLES],
    limiter: Limiter,
    phones: Limiter,
    record: Option<Producer<Frame>>,
    sync: SyncMode,
    done: u64,
}

impl Engine {
    pub fn new(rate: u32) -> (Self, Arc<Remote>) {
        let hz = rate;
        let rate = rate as f32;
        let (tx, rx) = RingBuffer::new(1024);
        let (trash_tx, trash_rx) = RingBuffer::new(256);
        let state = Arc::new(State::default());
        let mut engine = Self {
            rate,
            commands: rx,
            trash: trash_tx,
            state: state.clone(),
            channels: std::array::from_fn(|_| Channel::new(rate)),
            crossfader: 0.5,
            crossfade: Crossfade::default(),
            fade: [Smooth::new(1.0, 2.0, rate); DECKS],
            master: 1.0,
            master_level: Smooth::new(1.0, 5.0, rate),
            phones_volume: 1.0,
            phones_level: Smooth::new(1.0, 5.0, rate),
            samplers: std::array::from_fn(|_| Sampler { sound: None, at: None }),
            limiter: Limiter::new(rate),
            phones: Limiter::new(rate),
            record: None,
            sync: SyncMode::default(),
            done: 0,
        };
        engine.publish(1.0, 0.0);
        let remote = Remote {
            commands: Mutex::new(tx),
            trash: Mutex::new(trash_rx),
            rate: hz,
            state,
            sent: Default::default(),
            changed: OnceLock::new(),
        };
        (engine, Arc::new(remote))
    }

    fn discard(&mut self, trash: Trash) {
        // Leaking beats freeing in the callback; it takes 256 loads without a `collect`.
        if let Err(rtrb::PushError::Full(t)) = self.trash.push(trash) {
            std::mem::forget(t);
        }
    }

    /// Tempo of the other deck for this one, at half or double time if that is closer.
    fn follow(&mut self, d: usize) {
        let other = &self.channels[1 - d].deck;
        let (Some(theirs), Some(ours)) = (other.grid, self.channels[d].deck.grid) else {
            return;
        };
        let mut tempo = theirs.bpm * other.tempo / ours.bpm;
        while tempo > std::f64::consts::SQRT_2 {
            tempo /= 2.0;
        }
        while tempo < std::f64::consts::FRAC_1_SQRT_2 {
            tempo *= 2.0;
        }
        self.channels[d].deck.tempo = tempo;
    }

    /// Beats that a deck is behind the other one, less than half of one. `None` without a beat to share.
    fn gap(&self, d: usize) -> Option<f64> {
        let (ours, theirs) = (&self.channels[d].deck, &self.channels[1 - d].deck);
        let (a, b) = (ours.grid?, theirs.grid?);
        // Beats of ours for each of theirs: one, or two or a half when it follows at double or half time.
        let ratio = (a.bpm * ours.tempo / (b.bpm * theirs.tempo)).log2().round().exp2();
        let mut step = ratio.min(1.0);
        for (deck, grid, scale) in [(ours, a, 1.0), (theirs, b, ratio)] {
            if let Some((start, end)) = deck.bounds.filter(|_| deck.looping) {
                let beats = (end - start) / grid.beat();
                // A loop shorter than a beat only has its own length in common, and one cut by hand, nothing.
                if beats < 0.99 {
                    step = step.min(beats * scale);
                } else if (beats - beats.round()).abs() > 0.01 {
                    return None;
                }
            }
        }
        let gap = b.beats_at(theirs.pos) * ratio - a.beats_at(ours.pos);
        Some(gap - (gap / step).round() * step)
    }

    /// Keeps a deck on the beat of the other one, whatever they do.
    fn lock(&mut self, d: usize) {
        let ch = &self.channels[d];
        if ch.slipped || !ch.deck.steady() || !self.channels[1 - d].deck.steady() {
            return;
        }
        let (Some(gap), Some(grid)) = (self.gap(d), ch.deck.grid) else {
            return;
        };
        if gap.abs() > 0.1 {
            self.align(d);
        } else {
            self.channels[d].deck.catch_up(gap * grid.beat());
        }
    }

    /// Moves a deck less than half a beat, onto the beat of the other one.
    fn align(&mut self, d: usize) {
        let (Some(gap), Some(ours)) = (self.gap(d), self.channels[d].deck.grid) else {
            return;
        };
        if self.sync == SyncMode::Tempo || !self.channels[1 - d].deck.playing {
            return;
        }
        let deck = &mut self.channels[d].deck;
        let to = deck.pos + gap * ours.beat();
        // Before the start of the track there is no room: take the next beat.
        deck.jump(if to < 0.0 { to + ours.beat() } else { to });
        if deck.looping {
            deck.wrap();
        }
    }

    fn deck_command(&mut self, d: usize, command: DeckCommand) {
        use DeckCommand as C;
        // A nudge corrects the beat by hand; any jump starts again on the beat.
        match command {
            C::Nudge(_) => self.channels.iter_mut().for_each(|ch| ch.slipped = true),
            C::PlayPause
            | C::Stutter
            | C::Cue(_)
            | C::Seek(_)
            | C::HotCue(..)
            | C::SavedLoop(_)
            | C::Sync
            | C::Touch(_) => {
                self.channels.iter_mut().for_each(|ch| ch.slipped = false);
            }
            _ => {}
        }
        let ch = &mut self.channels[d];
        match command {
            C::Load(track) => {
                let (track, stems) = ch.deck.load(track);
                // The other one may be playing: it keeps its tempo.
                self.channels[1 - d].synced = false;
                if let Some(t) = track {
                    self.discard(Trash::Track(t));
                }
                if let Some(s) = stems {
                    self.discard(Trash::Stems(s));
                }
            }
            C::Stems(id, stems) => {
                let ours = ch.deck.track.as_ref().is_some_and(|t| t.id == id);
                let old = if ours {
                    ch.deck.stems.replace(stems)
                } else {
                    Some(stems)
                };
                if let Some(s) = old {
                    self.discard(Trash::Stems(s));
                }
            }
            C::Grid(id, grid) => {
                if ch.deck.track.as_ref().is_some_and(|t| t.id == id) {
                    ch.deck.grid = grid;
                }
            }
            C::PlayPause => {
                ch.deck.play_pause();
                if ch.synced && ch.deck.playing {
                    self.align(d);
                }
            }
            C::Brake => {
                ch.deck.brake();
                if ch.synced && ch.deck.playing {
                    self.align(d);
                }
            }
            C::Motor(m) => {
                ch.deck.motor = Motor {
                    brake: m.brake.clamp(0.0, MAX_MOTOR),
                    spin_up: m.spin_up.clamp(0.0, MAX_MOTOR),
                    curve: m.curve,
                }
            }
            C::Stutter => ch.deck.stutter(),
            C::Cue(down) => ch.deck.cue(down),
            C::Seek(to) => ch.deck.seek(to),
            C::HotCue(slot, down) => ch.deck.hot_cue(slot, down),
            C::ClearCue(slot) => ch.deck.cues[slot] = None,
            C::BeatJump(beats) => ch.deck.beat_jump(beats),
            C::Slice(slot, beats, down) => ch.deck.slice(slot, beats, down),
            C::SavedLoop(slot) => ch.deck.saved_loop(slot),
            C::ClearLoop(slot) => ch.deck.loops[slot] = None,
            C::FlipRecord => ch.deck.record_flip(),
            C::FlipPlay => ch.deck.play_flip(),
            C::FlipStop => ch.deck.stop_flip(),
            C::FlipAuto(on) => ch.deck.flip_auto = on,
            C::FlipClear => ch.deck.clear_flip(),
            C::KeyLock(on) => ch.deck.key_lock = on,
            C::KeyShift(semitones) => ch.deck.set_shift(semitones),
            C::Quantize(beats) => ch.deck.quantize = beats.clamp(0.0, 4.0),
            C::ToggleLoop => ch.deck.toggle_loop(),
            C::ScaleLoop(factor) => ch.deck.scale_loop(factor),
            C::LoopIn => ch.deck.loop_in(),
            C::LoopOut => ch.deck.loop_out(),
            C::Sync => {
                ch.synced = !ch.synced;
                if ch.synced {
                    // Two decks cannot follow each other.
                    self.channels[1 - d].synced = false;
                    self.follow(d);
                    if self.channels[d].deck.playing {
                        self.align(d);
                    }
                }
            }
            C::Tempo(tempo) => {
                ch.deck.tempo = tempo.clamp(0.25, 2.0);
                ch.synced = false;
                // A fader only moves its own deck, so they no longer match.
                if self.sync != SyncMode::Smart {
                    self.channels[1 - d].synced = false;
                }
            }
            C::Touch(down) => ch.deck.touch(down),
            C::Scratch(seconds) => ch.deck.scratch(seconds),
            C::Nudge(seconds) => ch.deck.nudge(seconds),
            C::Trim(knob) => {
                ch.trim = knob;
                ch.trim_level.target = knob_gain(knob, 4.0);
            }
            C::Eq(band, knob) => {
                ch.eq_knobs[band] = knob;
                ch.eq.gains[band].target = knob_gain(knob, 2.0);
            }
            C::Filter(knob) => ch.filter.knob.target = knob.clamp(0.0, 1.0) * 2.0 - 1.0,
            C::Volume(volume) => {
                ch.volume = volume;
                ch.level.target = volume * volume;
            }
            C::Pfl => ch.pfl = !ch.pfl,
            C::Fx(slot, on) => {
                ch.fx_on[slot] = on;
                ch.fx.set(slot, on);
            }
            C::FxTarget(target) => ch.fx_target = target,
            C::Mute(stem, on) => ch.deck.muted[stem] = on,
            C::Solo(stem) => {
                let alone = std::array::from_fn(|i| i != stem);
                ch.deck.muted = if ch.deck.muted == alone { [false; STEMS] } else { alone };
            }
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Deck(d, command) => self.deck_command(d, command),
            Command::Crossfader(x) => self.crossfader = x.clamp(0.0, 1.0),
            Command::Crossfade(c) => {
                self.crossfade = Crossfade {
                    speed: c.speed.clamp(0.0, 1.0),
                    ..c
                }
            }
            Command::Master(v) => self.master = v.clamp(0.0, 1.0),
            Command::Phones(v) => self.phones_volume = v.clamp(0.0, 1.0),
            Command::LoadSample(i, sound) => {
                self.samplers[i].at = None;
                if let Some(old) = std::mem::replace(&mut self.samplers[i].sound, sound) {
                    self.discard(Trash::Audio(old));
                }
            }
            Command::PlaySample(i) => self.samplers[i].at = Some(0.0),
            Command::StopSample(i) => self.samplers[i].at = None,
            Command::SyncMode(mode) => self.sync = mode,
            Command::Record(queue) => {
                if let Some(old) = std::mem::replace(&mut self.record, queue) {
                    self.discard(Trash::Record(old));
                }
            }
        }
    }

    fn samples(&mut self) -> Frame {
        let mut sum = [0.0; 2];
        for s in &mut self.samplers {
            let (Some(sound), Some(at)) = (&s.sound, s.at) else {
                continue;
            };
            match sound.frame(at as usize) {
                Some(frame) => {
                    sum = add(sum, frame);
                    s.at = Some(at + f64::from(sound.rate) / f64::from(self.rate));
                }
                None => s.at = None,
            }
        }
        sum
    }

    /// Fills an interleaved block. Channels 1-2 are the master and 3-4 the headphones.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        while let Ok(command) = self.commands.pop() {
            self.command(command);
            self.done += 1;
        }
        for d in 0..DECKS {
            if self.channels[d].synced {
                self.follow(d);
                if self.sync == SyncMode::Smart {
                    self.lock(d);
                }
            }
        }
        let volume = |v: f32| if self.state.board_volume.get() { 1.0 } else { v * v };
        self.master_level.target = volume(self.master);
        self.phones_level.target = volume(self.phones_volume);
        let gains = self.crossfade.gains(self.crossfader);
        for (fade, gain) in self.fade.iter_mut().zip(gains) {
            fade.target = gain;
        }
        let beats: [f32; DECKS] = std::array::from_fn(|d| {
            let deck = &self.channels[d].deck;
            deck.grid.map_or(DEFAULT_BEAT, |g| g.beat() / deck.tempo) as f32
        });
        let mut peak = 0.0f32;
        for frame in out.chunks_exact_mut(channels) {
            let mut master = self.samples();
            let mut cued = [0.0; 2];
            for ((ch, fade), beat) in self.channels.iter_mut().zip(&mut self.fade).zip(beats) {
                let x = ch.run(beat);
                if ch.pfl {
                    cued = add(cued, x);
                }
                master = add(master, scale(x, ch.level.next() * fade.next()));
            }
            let master = scale(master, self.master_level.next());
            let phones = scale(cued, self.phones_level.next());
            let master = self.limiter.run(master);
            peak = peak.max(master[0].abs()).max(master[1].abs());
            if self.record.as_mut().is_some_and(|r| r.push(master).is_err()) {
                self.state.record_gap.set(true);
            }
            frame.fill(0.0);
            if channels == 1 {
                frame[0] = (master[0] + master[1]) * 0.5;
                continue;
            }
            frame[..2].copy_from_slice(&master);
            if has_phones(channels) {
                frame[2..4].copy_from_slice(&self.phones.run(phones));
            }
        }
        let seconds = out.len() as f32 / channels as f32 / self.rate;
        self.publish(seconds, peak);
    }

    fn publish(&mut self, seconds: f32, peak: f32) {
        // Meters fall 20 dB in a third of a second.
        let fall = 0.001f32.powf(seconds);
        for (ch, s) in self.channels.iter_mut().zip(&self.state.decks) {
            let deck = &ch.deck;
            s.track.store(deck.track.as_ref().map_or(0, |t| t.id) as u64, Relaxed);
            s.position.set(deck.pos);
            s.seconds.set(deck.seconds());
            s.playing.set(deck.playing);
            s.braking.set(deck.braking());
            s.brake.set(deck.motor.brake);
            s.spin_up.set(deck.motor.spin_up);
            s.curve.store(deck.motor.curve as u32, Relaxed);
            s.tempo.set(deck.tempo);
            s.synced.set(ch.synced);
            s.first_beat.set(deck.grid.map_or(0.0, |g| g.first));
            s.bpm.set(deck.grid.map_or(f64::NAN, |g| g.bpm));
            for (cue, v) in s.cues.iter().zip(deck.cues) {
                cue.set(v.unwrap_or(f64::NAN));
            }
            for ((start, end), v) in s.loops.iter().zip(deck.loops) {
                let (a, b) = v.unwrap_or((f64::NAN, f64::NAN));
                end.set(b);
                start.set(a);
            }
            s.quantize.set(deck.quantize);
            // They are many and hardly ever change.
            if s.flip.revision.swap(deck.flip_revision, Relaxed) != deck.flip_revision {
                for ((at, to), leap) in s.flip.all.iter().zip(deck.flip()) {
                    at.set(leap.0);
                    to.set(leap.1);
                }
                s.flip.count.store(deck.flip().len() as u32, Relaxed);
            }
            s.flip_mode.store(deck.flip_mode() as u32, Relaxed);
            s.flip_auto.set(deck.flip_auto);
            s.key_lock.set(deck.key_lock);
            s.key_shift.store(deck.shift(), Relaxed);
            s.slice.store(deck.slicing().map_or(0, |i| i as u32 + 1), Relaxed);
            s.looping.set(deck.looping);
            s.loop_beats.set(deck.loop_beats);
            let (start, end) = deck.bounds.unwrap_or((f64::NAN, f64::NAN));
            s.loop_end.set(end);
            s.loop_start.set(start);
            s.trim.set(ch.trim);
            s.filter.set((ch.filter.knob.target + 1.0) / 2.0);
            s.volume.set(ch.volume);
            s.pfl.set(ch.pfl);
            s.fx_target.store(ch.fx_target.unwrap_or(STEMS) as u32, Relaxed);
            s.has_stems.set(deck.stems.is_some());
            for i in 0..2 {
                s.eq[i].set(ch.eq_knobs[i]);
            }
            for i in 0..FX {
                s.fx[i].set(ch.fx_on[i]);
            }
            for i in 0..STEMS {
                s.muted[i].set(deck.muted[i]);
            }
            s.level.set(ch.peak.max(s.level.get() * fall));
            ch.peak = 0.0;
        }
        let s = &self.state;
        s.crossfader.set(self.crossfader);
        s.fade_power.set(self.crossfade.power);
        s.fade_speed.set(self.crossfade.speed);
        s.fade_reverse.set(self.crossfade.reverse);
        s.fade_off.set(self.crossfade.off);
        s.sync.store(self.sync as u32, Relaxed);
        s.master.set(self.master);
        s.phones.set(self.phones_volume);
        s.level.set(peak.max(s.level.get() * fall));
        for (flag, sampler) in s.samples.iter().zip(&self.samplers) {
            flag.set(sampler.at.is_some());
        }
        // The last one: who sees it can see all of the above.
        s.done.store(self.done, Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DeckCommand as C;

    const RATE: u32 = 44_100;

    fn track(id: i64, bpm: f64) -> Option<Arc<Track>> {
        Some(Arc::new(Track {
            id,
            audio: Audio::new(RATE, vec![[0.25; 2]; 20 * RATE as usize]),
            grid: Some(Grid { bpm, first: 0.1 }),
            cues: [None; HOT_CUES],
            loops: [None; LOOPS],
            flip: vec![],
            flip_auto: false,
        }))
    }

    fn run(engine: &mut Engine, seconds: f64) -> Vec<f32> {
        let mut out = vec![0.0; 441 * 4];
        for _ in 0..(seconds * 100.0) as usize {
            engine.process(&mut out, 4);
        }
        out
    }

    #[test]
    fn crossfader_plays_both_in_the_middle() {
        let fade = Crossfade::default();
        assert_eq!(fade.gains(0.0), [1.0, 0.0]);
        assert_eq!(fade.gains(0.25), [1.0, 0.5]);
        assert_eq!(fade.gains(0.5), [1.0, 1.0]);
        assert_eq!(fade.gains(1.0), [0.0, 1.0]);
    }

    #[test]
    fn crossfader_curves() {
        let fade = |power, speed| Crossfade {
            power,
            speed,
            ..Default::default()
        };
        // The slowest ones keep the sum or the power of both decks.
        for x in [0.0, 0.3, 0.5, 0.8, 1.0] {
            let [a, b] = fade(false, 0.0).gains(x);
            assert!((a + b - 1.0).abs() < 1e-5);
            let [a, b] = fade(true, 0.0).gains(x);
            assert!((a * a + b * b - 1.0).abs() < 1e-5);
        }
        // The fastest ones cut: at the ends, or in the middle.
        assert_eq!(fade(false, 1.0).gains(0.0), [1.0, 0.0]);
        assert_eq!(fade(false, 1.0).gains(0.03), [1.0, 1.0]);
        assert_eq!(fade(true, 1.0).gains(0.48), [1.0, 0.0]);
        assert_eq!(fade(true, 1.0).gains(0.52), [0.0, 1.0]);
        // The difference can be heard with the settings of a new user.
        assert_eq!(fade(false, 0.5).gains(0.75), [0.5, 1.0]);
        assert_eq!(fade(true, 0.5).gains(0.75), [0.0, 1.0]);
        let [a, b] = fade(true, 0.5).gains(0.5);
        assert!((a - 0.707).abs() < 1e-3 && (b - 0.707).abs() < 1e-3);
    }

    #[test]
    fn crossfader_can_be_reversed_and_off() {
        let (mut e, r) = Engine::new(RATE);
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(0, C::PlayPause);
        r.send(Command::Crossfader(1.0));
        assert!(run(&mut e, 1.0)[0].abs() < 1e-3);
        let mut fade = r.state.crossfade();
        assert_eq!(fade, Crossfade::default());
        fade.reverse = true;
        r.send(Command::Crossfade(fade));
        assert!((run(&mut e, 1.0)[0] - 0.25).abs() < 0.01);
        assert_eq!(r.state.crossfade(), fade);
        r.send(Command::Crossfader(0.0));
        assert!(run(&mut e, 1.0)[0].abs() < 1e-3);
        r.send(Command::Crossfade(Crossfade { off: true, ..fade }));
        assert!((run(&mut e, 1.0)[0] - 0.25).abs() < 0.01);
    }

    #[test]
    fn knobs_are_neutral_in_the_middle() {
        assert_eq!(knob_gain(0.0, 4.0), 0.0);
        assert_eq!(knob_gain(0.5, 4.0), 1.0);
        assert_eq!(knob_gain(1.0, 4.0), 4.0);
    }

    #[test]
    fn sync_matches_tempo_and_phase() {
        let (mut e, r) = Engine::new(RATE);
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(1, C::Load(track(2, 90.0)));
        r.deck(0, C::Tempo(1.05));
        r.deck(0, C::PlayPause);
        run(&mut e, 1.33);
        r.deck(1, C::Sync);
        r.deck(1, C::PlayPause);
        run(&mut e, 3.0);
        let [a, b] = &r.state.decks;
        assert!((b.tempo.get() * 90.0 - 126.0).abs() < 1e-9);
        let beats = |d: &DeckState| d.grid().unwrap().beats_at(d.position.get());
        let gap = beats(a) - beats(b);
        assert!((gap - gap.round()).abs() < 0.02, "{gap}");
        // Half time is closer than 1.5 times faster.
        r.deck(1, C::Load(track(3, 190.0)));
        run(&mut e, 0.1);
        assert!((b.tempo.get() * 190.0 - 252.0).abs() < 1e-9);
    }

    #[test]
    fn each_tempo_moves_alone_after_a_sync() {
        let (mut e, r) = Engine::new(RATE);
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(1, C::Load(track(2, 100.0)));
        let [a, b] = &r.state.decks;
        for (moved, still) in [(0, b), (1, a)] {
            r.deck(1, C::Sync);
            run(&mut e, 0.1);
            assert!(b.synced.get());
            let before = still.tempo.get();
            r.deck(moved, C::Tempo(1.03));
            run(&mut e, 0.1);
            assert_eq!(r.state.decks[moved].tempo.get(), 1.03);
            assert_eq!(still.tempo.get(), before);
            assert!(!b.synced.get());
        }
        // Nor does a new track on the other deck.
        r.deck(1, C::Sync);
        run(&mut e, 0.1);
        let before = b.tempo.get();
        r.deck(0, C::Load(track(3, 90.0)));
        run(&mut e, 0.1);
        assert_eq!(b.tempo.get(), before);
    }

    /// Beats between both decks, less than half of one.
    fn apart(r: &Remote) -> f64 {
        let [a, b] = [0, 1].map(|d| {
            let deck = &r.state.decks[d];
            deck.grid().unwrap().beats_at(deck.position.get())
        });
        (a - b - (a - b).round()).abs()
    }

    #[test]
    fn smart_sync_does_not_let_go() {
        let (mut e, r) = Engine::new(RATE);
        r.send(Command::SyncMode(SyncMode::Smart));
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(1, C::Load(track(2, 100.0)));
        r.deck(0, C::PlayPause);
        r.deck(1, C::Sync);
        r.deck(1, C::PlayPause);
        run(&mut e, 1.0);
        assert!(apart(&r) < 0.01, "{}", apart(&r));
        let [_, b] = &r.state.decks;
        // It follows the fader of the other deck, and its jumps.
        r.deck(0, C::Tempo(1.05));
        r.deck(0, C::Seek(5.21));
        run(&mut e, 0.5);
        assert!((b.tempo.get() - 1.26).abs() < 1e-9 && b.synced.get());
        assert!(apart(&r) < 0.01, "{}", apart(&r));
        // Its own jumps land on the beat, and short loops keep their place in it.
        r.deck(1, C::Seek(3.33));
        r.deck(1, C::ScaleLoop(0.125));
        r.deck(1, C::ToggleLoop);
        run(&mut e, 2.0);
        assert!(b.looping.get());
        r.deck(1, C::ToggleLoop);
        run(&mut e, 0.5);
        assert!(apart(&r) < 0.01, "{}", apart(&r));
        // A nudge is on purpose.
        r.deck(1, C::Nudge(0.05));
        run(&mut e, 1.0);
        assert!((apart(&r) - 0.105).abs() < 0.03, "{}", apart(&r));
        // Its own fader lets it go.
        r.deck(1, C::Tempo(1.0));
        run(&mut e, 0.1);
        assert!(!b.synced.get());
    }

    #[test]
    fn tempo_sync_leaves_the_beat() {
        let (mut e, r) = Engine::new(RATE);
        r.send(Command::SyncMode(SyncMode::Tempo));
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(1, C::Load(track(2, 100.0)));
        r.deck(0, C::PlayPause);
        run(&mut e, 0.7);
        r.deck(1, C::PlayPause);
        run(&mut e, 0.1);
        let before = apart(&r);
        r.deck(1, C::Sync);
        run(&mut e, 0.01);
        assert!((r.state.decks[1].tempo.get() - 1.2).abs() < 1e-9);
        assert!((apart(&r) - before).abs() < 0.02 && before > 0.1);
    }

    #[test]
    fn headphones_are_before_the_fader() {
        let (mut e, r) = Engine::new(RATE);
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(0, C::Volume(0.0));
        r.deck(0, C::PlayPause);
        r.deck(0, C::Pfl);
        let out = run(&mut e, 1.0);
        assert!(out[0].abs() < 1e-3);
        assert!((out[2] - 0.25).abs() < 0.01);
        r.send(Command::Phones(0.5));
        assert!((run(&mut e, 1.0)[2] - 0.0625).abs() < 0.01);
    }

    #[test]
    fn volume_is_applied_once() {
        let (mut e, r) = Engine::new(RATE);
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(0, C::PlayPause);
        let full = run(&mut e, 1.0)[0];
        r.send(Command::Master(0.5));
        assert!((run(&mut e, 1.0)[0] - full / 4.0).abs() < 0.01);
        assert_eq!(r.state.master.get(), 0.5);
        // The sound card of the board does it by itself.
        r.state.board_volume.set(true);
        assert!((run(&mut e, 1.0)[0] - full).abs() < 0.01);
        assert_eq!(r.state.master.get(), 0.5);
    }

    #[test]
    fn late_stems_of_another_track_are_dropped() {
        let (mut e, r) = Engine::new(RATE);
        let stems = Arc::new(Stems {
            rate: RATE,
            parts: std::array::from_fn(|_| vec![]),
        });
        r.deck(0, C::Load(track(7, 120.0)));
        r.deck(0, C::Stems(6, stems.clone()));
        run(&mut e, 0.1);
        assert!(!r.state.decks[0].has_stems.get());
        r.deck(0, C::Stems(7, stems.clone()));
        run(&mut e, 0.1);
        assert!(r.state.decks[0].has_stems.get());
        r.deck(0, C::Load(None));
        run(&mut e, 0.1);
        r.collect();
        assert_eq!(Arc::strong_count(&stems), 1);
        assert_eq!(r.state.decks[0].track(), None);
    }

    #[test]
    fn solo_toggles() {
        let (mut e, r) = Engine::new(RATE);
        let muted = |r: &Remote| std::array::from_fn::<_, STEMS, _>(|i| r.state.decks[0].muted[i].get());
        r.deck(0, C::Solo(3));
        run(&mut e, 0.02);
        assert_eq!(muted(&r), [true, true, true, false]);
        r.deck(0, C::Solo(3));
        run(&mut e, 0.02);
        assert_eq!(muted(&r), [false; 4]);
    }

    #[test]
    fn it_tells_when_there_is_something_new() {
        let (mut e, r) = Engine::new(RATE);
        let calls = Arc::new(AtomicU32::new(0));
        let count = calls.clone();
        r.on_change(move || {
            count.fetch_add(1, Relaxed);
        });
        assert!(!r.pending() && !r.state.moving());
        r.deck(0, C::Load(track(1, 120.0)));
        r.deck(0, C::PlayPause);
        assert!(r.pending() && calls.load(Relaxed) == 2);
        run(&mut e, 0.1);
        assert!(!r.pending() && r.state.moving());
        r.deck(0, C::PlayPause);
        run(&mut e, 0.1);
        // The meters are still falling.
        assert!(r.state.moving());
        run(&mut e, 1.0);
        assert!(!r.state.moving());
    }

    #[test]
    fn a_stopped_deck_rests_and_comes_back() {
        let (mut e, r) = Engine::new(RATE);
        r.deck(0, C::Load(track(1, 120.0)));
        for _ in 0..2 {
            assert_eq!(run(&mut e, 1.0)[0], 0.0);
            r.deck(0, C::PlayPause);
            assert!((run(&mut e, 1.0)[0] - 0.25).abs() < 0.01);
            r.deck(0, C::PlayPause);
            run(&mut e, 1.0);
            assert!(e.channels[0].quiet > RING);
        }
    }

    #[test]
    fn samples_play_once() {
        let (mut e, r) = Engine::new(RATE);
        let sound = Audio::new(RATE, vec![[0.5; 2]; 4410]);
        r.send(Command::LoadSample(4, Some(Arc::new(sound))));
        r.send(Command::PlaySample(4));
        assert_eq!(run(&mut e, 0.05)[0], 0.5);
        assert!(r.state.samples[4].get());
        assert_eq!(run(&mut e, 0.2)[0], 0.0);
        assert!(!r.state.samples[4].get());
    }
}
