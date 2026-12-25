//! One turntable: transport, loops, hot cues and jog wheel. Positions are seconds of the track.

use crate::dsp::{Frame, Smooth, add, scale};
use crate::stretch::{Grain, OVERLAP};
use std::sync::Arc;

/// As many as the pads of the board.
pub const HOT_CUES: usize = 8;
/// Loops saved with each track.
pub const LOOPS: usize = 4;
/// First slot of the rolls.
pub const ROLL_SLOT: usize = 4;
pub const STEMS: usize = 4;

/// Decoded sound, stereo. 16 bits: floats take twice the memory and nobody can hear the difference.
pub struct Audio {
    pub rate: u32,
    pub frames: Vec<[i16; 2]>,
    /// Of the highest value, a power of two: compressed files go past full scale.
    top: f32,
}

impl Audio {
    pub fn new(rate: u32, frames: impl IntoIterator<Item = Frame>) -> Self {
        let mut audio = Self {
            rate,
            frames: vec![],
            top: 1.0,
        };
        audio.extend(frames);
        audio
    }

    pub fn extend(&mut self, frames: impl IntoIterator<Item = Frame>) {
        let frames = frames.into_iter();
        self.frames.reserve(frames.size_hint().0);
        let mut scale = 32_768.0 / self.top;
        for frame in frames {
            // The limit is for broken files.
            while frame.iter().any(|v| v.abs() > self.top) && self.top < 64.0 {
                self.top *= 2.0;
                scale /= 2.0;
                self.frames.iter_mut().flatten().for_each(|v| *v /= 2);
            }
            // `round` is a slow call, and there are millions of them.
            let short = |v: f32| (v * scale + 0.5f32.copysign(v)) as i16;
            self.frames.push(frame.map(short));
        }
    }

    pub fn frame(&self, i: usize) -> Option<Frame> {
        self.frames.get(i).map(|f| scale(f.map(f32::from), self.unit()))
    }

    /// Between two frames. Silence outside the sound.
    pub fn at(&self, index: f64) -> Frame {
        scale(read(&self.frames, index), self.unit())
    }

    pub fn iter(&self) -> impl Iterator<Item = Frame> {
        self.frames.iter().map(|f| scale(f.map(f32::from), self.unit()))
    }

    /// What 1 is worth in `frames`.
    fn unit(&self) -> f32 {
        self.top / 32_768.0
    }

    pub fn seconds(&self) -> f64 {
        self.frames.len() as f64 / f64::from(self.rate)
    }
}

/// Semitones that the key can be moved.
pub const MAX_SHIFT: i32 = 12;

/// Jumps that a flip can hold.
pub const FLIP: usize = 256;
/// Jump of a flip: when the track gets to the first second it goes on from the other one.
pub type Leap = (f64, f64);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum FlipMode {
    #[default]
    Off,
    Recording,
    /// Makes the jumps again.
    Playing,
}

/// Start and end of a loop.
pub type Bounds = (f64, f64);

/// Beats of a bar.
pub const BAR: f64 = 4.0;
/// Tempos that a grid can have, in BPM.
pub const MIN_GRID: f64 = 40.0;
pub const MAX_GRID: f64 = 250.0;

/// Constant tempo grid: `first` is the time of a beat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub bpm: f64,
    pub first: f64,
}

impl Grid {
    pub fn beat(&self) -> f64 {
        60.0 / self.bpm
    }

    /// Beats since `first`.
    pub fn beats_at(&self, pos: f64) -> f64 {
        (pos - self.first) / self.beat()
    }

    /// The same beats, with `first` in the first bar of the track. Bars start on it.
    pub fn tidy(self) -> Self {
        Self {
            first: self.first.rem_euclid(BAR * self.beat()),
            ..self
        }
    }

    /// Moves the beat at `at` by `by` seconds, stretching the grid around the beat closest to `anchor`.
    pub fn stretch(self, anchor: f64, at: f64, by: f64) -> Self {
        let anchor = self.first + self.beats_at(anchor).round() * self.beat();
        let (from, to) = (at - anchor, at - anchor + by);
        // Too close to the anchor a pixel would change the tempo a lot.
        if from.abs() < 0.2 || to / from <= 0.0 {
            return self;
        }
        let bpm = (self.bpm * from / to).clamp(MIN_GRID, MAX_GRID);
        let beats = self.beats_at(anchor).round();
        Self {
            bpm,
            first: anchor - beats * 60.0 / bpm,
        }
    }
}

pub struct Track {
    pub id: i64,
    pub audio: Audio,
    pub grid: Option<Grid>,
    pub cues: [Option<f64>; HOT_CUES],
    pub loops: [Option<Bounds>; LOOPS],
    pub flip: Vec<Leap>,
    /// The flip starts with the track.
    pub flip_auto: bool,
    /// In LUFS.
    pub loudness: Option<f32>,
}

/// Drums, bass, other and vocals, the order of the Demucs model.
pub struct Stems {
    pub rate: u32,
    pub parts: [Vec<[i16; 2]>; STEMS],
}

/// Sample at a fractional index, cubic Hermite. Silence outside the sound.
fn read(frames: &[[i16; 2]], at: f64) -> Frame {
    let i = at.floor();
    let t = (at - i) as f32;
    let i = i as i64;
    let get = |k: i64| {
        usize::try_from(i + k)
            .ok()
            .and_then(|k| frames.get(k))
            .map_or([0.0; 2], |f| f.map(f32::from))
    };
    let (a, b, c, d) = (get(-1), get(0), get(1), get(2));
    std::array::from_fn(|ch| {
        let (a, b, c, d) = (a[ch], b[ch], c[ch], d[ch]);
        let c1 = 0.5 * (c - a);
        let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
        let c3 = 0.5 * (d - a) + 1.5 * (b - c);
        ((c3 * t + c2) * t + c1) * t + b
    })
}

/// Records follow the hand like a stiff critically damped spring (rad/s).
const HAND: f64 = 150.0;
/// Time for the platter to reach its speed.
const SPIN: f64 = 0.004;
/// Time for a nudge of the jog wheel to fade out.
const BEND_FADE: f64 = 0.15;
const MAX_BEND: f64 = 0.4;
/// Seconds that a synced deck takes to get back on the beat, and the most that it bends for that.
const CATCH_UP: f64 = 0.15;
const MAX_CATCH_UP: f64 = 0.04;
/// Crossfade that hides jumps.
const JUMP: f64 = 0.005;
pub const LOOP_BEATS: std::ops::RangeInclusive<f64> = 0.125..=32.0;

/// Longest brake or spin-up, in seconds.
pub const MAX_MOTOR: f32 = 4.0;
/// The brake button stops in this time when pausing is instant.
const DEFAULT_BRAKE: f32 = 1.0;

/// How the platter loses speed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Curve {
    Linear,
    /// Falls fast and lingers, like a tape.
    Exponential,
    /// Heavy at first and at the end, like a turntable.
    #[default]
    Turntable,
}

impl From<u32> for Curve {
    fn from(index: u32) -> Self {
        match index {
            0 => Self::Linear,
            1 => Self::Exponential,
            _ => Self::Turntable,
        }
    }
}

impl Curve {
    /// Speed left, from 1 to 0, after a part of the braking time.
    fn left(self, t: f64) -> f64 {
        const TAIL: f64 = 0.018_315_638_888_734_18;
        match self {
            Self::Linear => 1.0 - t,
            // e^-4t, shifted so it reaches zero.
            Self::Exponential => ((-4.0 * t).exp() - TAIL) / (1.0 - TAIL),
            Self::Turntable => 0.5 + 0.5 * (std::f64::consts::PI * t).cos(),
        }
    }
}

/// Seconds that the platter takes to stop and to start, 0 for at once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motor {
    pub brake: f32,
    pub spin_up: f32,
    pub curve: Curve,
}

/// A brake or spin-up under way.
#[derive(Clone, Copy)]
struct Ramp {
    from: f64,
    elapsed: f64,
    seconds: f64,
}

/// Piece that repeats while a pad is held. The track goes on underneath, up to `slip`.
#[derive(Clone, Copy)]
struct Slice {
    slot: usize,
    start: f64,
    end: f64,
    slip: f64,
}

pub struct Deck {
    out_rate: f64,
    pub track: Option<Arc<Track>>,
    pub stems: Option<Arc<Stems>>,
    pub grid: Option<Grid>,
    pub cues: [Option<f64>; HOT_CUES],
    pub pos: f64,
    pub playing: bool,
    /// Playback speed set by the tempo fader or sync, 1 is the original.
    pub tempo: f64,
    speed: f64,
    bend: f64,
    pub motor: Motor,
    ramp: Option<Ramp>,
    pub cue: f64,
    /// CUE or a hot cue is held on a stopped deck: where to go back on release.
    preview: Option<f64>,
    pub bounds: Option<Bounds>,
    pub loops: [Option<Bounds>; LOOPS],
    slice: Option<Slice>,
    /// Beats that cues, loops and jumps are rounded to, 0 when they are not.
    pub quantize: f64,
    pub looping: bool,
    pub loop_beats: f64,
    loop_in: Option<f64>,
    /// Loops, held hot cues and the hand leave the track going on underneath, and it comes back there after them.
    slip: bool,
    /// Where the track goes on meanwhile.
    under: Option<f64>,
    /// Hot cue that is held while it plays.
    held: Option<usize>,
    /// Where the hand on the jog wheel wants the record.
    hand: Option<f64>,
    /// Keeps the pitch when the tempo changes, except under the hand and while the motor stops or starts.
    pub key_lock: bool,
    shift: i32,
    /// What `shift` does to the speed.
    transpose: f64,
    grain: Option<Grain>,
    /// Has room for all of them from the start: it must not grow in the callback.
    flip: Vec<Leap>,
    flip_mode: FlipMode,
    pub flip_auto: bool,
    flip_next: usize,
    /// Goes up when the flip changes.
    pub flip_revision: u32,
    /// Position before the last jump and seconds of crossfade left.
    fade: (f64, f64),
    pub muted: [bool; STEMS],
    stem_level: [Smooth; STEMS],
}

impl Deck {
    pub fn new(out_rate: f32) -> Self {
        Self {
            out_rate: f64::from(out_rate),
            track: None,
            stems: None,
            grid: None,
            cues: [None; HOT_CUES],
            pos: 0.0,
            playing: false,
            tempo: 1.0,
            speed: 0.0,
            bend: 0.0,
            motor: Motor::default(),
            ramp: None,
            cue: 0.0,
            preview: None,
            bounds: None,
            loops: [None; LOOPS],
            slice: None,
            quantize: 0.0,
            looping: false,
            loop_beats: 4.0,
            loop_in: None,
            slip: false,
            under: None,
            held: None,
            hand: None,
            key_lock: false,
            shift: 0,
            transpose: 1.0,
            grain: None,
            flip: Vec::with_capacity(FLIP),
            flip_mode: FlipMode::Off,
            flip_auto: false,
            flip_next: 0,
            flip_revision: 0,
            fade: (0.0, 0.0),
            muted: [false; STEMS],
            stem_level: [Smooth::new(1.0, 5.0, out_rate); STEMS],
        }
    }

    /// Puts a track on the platter and returns what was there. The tempo stays: it belongs to the fader.
    pub fn load(&mut self, track: Option<Arc<Track>>) -> (Option<Arc<Track>>, Option<Arc<Stems>>) {
        self.grid = track.as_ref().and_then(|t| t.grid);
        self.cues = track.as_ref().map_or([None; HOT_CUES], |t| t.cues);
        self.loops = track.as_ref().map_or([None; LOOPS], |t| t.loops);
        self.slice = None;
        self.flip.clear();
        self.flip_revision += 1;
        self.flip_next = 0;
        self.flip_auto = false;
        if let Some(track) = &track {
            self.flip.extend(track.flip.iter().take(FLIP));
            self.flip_auto = track.flip_auto;
        }
        self.flip_mode = if self.flip_auto {
            FlipMode::Playing
        } else {
            FlipMode::Off
        };
        self.cue = self.grid.map_or(0.0, |g| g.first.max(0.0));
        self.pos = self.cue;
        self.playing = false;
        self.speed = 0.0;
        self.bend = 0.0;
        self.ramp = None;
        self.preview = None;
        self.bounds = None;
        self.looping = false;
        self.loop_in = None;
        self.under = None;
        self.held = None;
        self.hand = None;
        self.grain = None;
        self.set_shift(0);
        self.fade.1 = 0.0;
        self.muted = [false; STEMS];
        (std::mem::replace(&mut self.track, track), self.stems.take())
    }

    pub fn seconds(&self) -> f64 {
        self.track.as_ref().map_or(0.0, |t| t.audio.seconds())
    }

    pub fn jump(&mut self, to: f64) {
        self.fade = (self.grain.take().map_or(self.pos, |g| g.at), JUMP);
        let to = to.clamp(0.0, self.seconds());
        let played = self.playing && self.preview.is_none() && self.hand.is_none();
        if self.flip_mode == FlipMode::Recording && played {
            if self.flip.len() == FLIP {
                self.flip_mode = FlipMode::Off;
            } else {
                self.flip.push((self.pos, to));
                self.flip_revision += 1;
            }
        }
        self.pos = to;
        if let Some(hand) = &mut self.hand {
            *hand = self.pos;
        }
    }

    pub fn flip(&self) -> &[Leap] {
        &self.flip
    }

    pub fn flip_mode(&self) -> FlipMode {
        self.flip_mode
    }

    /// Records the jumps from now on, over the ones that there were, or stops.
    pub fn record_flip(&mut self) {
        if self.flip_mode == FlipMode::Recording {
            self.flip_mode = FlipMode::Off;
        } else if self.track.is_some() {
            self.clear_flip();
            self.flip_mode = FlipMode::Recording;
        }
    }

    pub fn play_flip(&mut self) {
        self.flip_mode = if self.flip_mode == FlipMode::Playing || self.flip.is_empty() {
            FlipMode::Off
        } else {
            FlipMode::Playing
        };
        self.flip_from_here();
    }

    /// Neither records nor plays, and keeps the jumps.
    pub fn stop_flip(&mut self) {
        self.flip_mode = FlipMode::Off;
    }

    pub fn clear_flip(&mut self) {
        self.flip.clear();
        self.flip_revision += 1;
        self.flip_mode = FlipMode::Off;
    }

    /// A jump by hand goes on with the first leap that is still ahead.
    fn flip_from_here(&mut self) {
        let ahead = self.flip.iter().position(|leap| leap.0 >= self.pos);
        self.flip_next = ahead.unwrap_or(self.flip.len());
    }

    /// Makes the next leap when its time comes.
    fn leap(&mut self, before: f64) {
        if self.flip_mode == FlipMode::Playing
            && self.hand.is_none()
            && let Some((at, to)) = self.flip.get(self.flip_next).copied()
            && (before..self.pos).contains(&at)
        {
            self.jump(to + self.pos - at);
            self.flip_next += 1;
        }
    }

    /// Semitones up or down, without changing the tempo.
    pub fn set_shift(&mut self, semitones: i32) {
        self.shift = semitones.clamp(-MAX_SHIFT, MAX_SHIFT);
        self.transpose = (f64::from(self.shift) / 12.0).exp2();
    }

    pub fn shift(&self) -> i32 {
        self.shift
    }

    /// Reads the track apart from its position when the pitch does not go with the speed.
    fn tune(&mut self) {
        let free = self.playing && self.hand.is_none() && self.ramp.is_none();
        let wanted = self.key_lock || self.shift != 0;
        let Some(track) = self.track.as_ref().filter(|_| free && wanted) else {
            if let Some(grain) = self.grain.take() {
                self.fade = (grain.at, JUMP);
            }
            return;
        };
        let rate = if self.key_lock { 1.0 } else { self.tempo } * self.transpose;
        if self.grain.is_none() && (rate - self.speed).abs() > 1e-5 {
            self.grain = Some(Grain::new(self.pos));
        }
        if let Some(grain) = &mut self.grain {
            let audio = &track.audio;
            grain.advance(
                1.0 / self.out_rate,
                rate,
                self.pos,
                &audio.frames,
                f64::from(audio.rate),
            );
        }
    }

    pub fn slip(&self) -> bool {
        self.slip
    }

    /// Turned off in the middle of something, the track stays where it sounds.
    pub fn set_slip(&mut self, on: bool) {
        self.slip = on;
        self.under = None;
    }

    /// The track goes on from here underneath, if it was not already.
    fn dive(&mut self) {
        if self.slip && self.playing && self.under.is_none() {
            self.under = Some(self.pos);
        }
    }

    /// Goes back to the track once nothing holds it.
    fn surface(&mut self) {
        if !self.looping
            && self.held.is_none()
            && self.hand.is_none()
            && let Some(at) = self.under.take()
        {
            self.jump(at);
            self.flip_from_here();
        }
    }

    pub fn seek(&mut self, to: f64) {
        self.slice = None;
        self.under = None;
        self.jump(to);
        self.flip_from_here();
        // Out of the loop on purpose: it must not pull the track back.
        if self.bounds.is_some_and(|(a, b)| !(a..b).contains(&self.pos)) {
            self.looping = false;
        }
    }

    pub fn play_pause(&mut self) {
        if self.track.is_none() {
            return;
        }
        self.slice = None;
        self.under = None;
        // PLAY while CUE is held keeps the track going.
        if self.preview.take().is_none() {
            self.playing = !self.playing;
            let seconds = if self.playing {
                self.motor.spin_up
            } else {
                self.motor.brake
            };
            self.start_ramp(seconds);
        }
    }

    /// The brake button: stops slowly even if pausing is instant. Again, or PLAY, takes the track back.
    pub fn brake(&mut self) {
        let instant = self.motor.brake <= 0.0;
        self.play_pause();
        if !self.playing && instant {
            self.start_ramp(DEFAULT_BRAKE);
        }
    }

    /// Plays at its tempo, with nobody holding it back.
    pub fn steady(&self) -> bool {
        self.playing && self.slice.is_none() && self.preview.is_none() && self.ramp.is_none() && self.hand.is_none()
    }

    /// Speeds up or slows down until `seconds` are made up.
    pub fn catch_up(&mut self, seconds: f64) {
        self.bend = (seconds / CATCH_UP).clamp(-MAX_CATCH_UP, MAX_CATCH_UP);
    }

    pub fn braking(&self) -> bool {
        self.ramp.is_some() && !self.playing
    }

    fn start_ramp(&mut self, seconds: f32) {
        self.ramp = (seconds > 0.0 && self.track.is_some()).then_some(Ramp {
            from: self.speed,
            elapsed: 0.0,
            seconds: f64::from(seconds.min(MAX_MOTOR)),
        });
    }

    /// Plays from the cue point, again and again with each press.
    pub fn stutter(&mut self) {
        if self.track.is_some() {
            self.preview = None;
            self.ramp = None;
            self.seek(self.cue);
            self.playing = true;
        }
    }

    fn preview(&mut self, at: f64) {
        self.jump(at);
        self.preview = Some(at);
        self.ramp = None;
        self.playing = true;
    }

    fn release(&mut self) {
        if let Some(at) = self.preview.take() {
            self.playing = false;
            self.jump(at);
        }
    }

    pub fn cue(&mut self, down: bool) {
        if !down {
            self.release();
        } else if self.track.is_none() {
        } else if self.playing || self.braking() {
            self.preview = None;
            self.ramp = None;
            self.playing = false;
            self.seek(self.cue);
        } else {
            if (self.pos - self.cue).abs() > 0.01 {
                self.cue = self.pos;
            }
            self.preview(self.cue);
        }
    }

    pub fn hot_cue(&mut self, slot: usize, down: bool) {
        if !down {
            self.release();
            if self.held == Some(slot) {
                self.held = None;
                self.surface();
            }
        } else if self.track.is_none() {
        } else if let Some(at) = self.cues[slot] {
            if self.playing {
                self.dive();
                let under = self.under;
                self.seek(at + self.late());
                self.under = under;
                self.held = under.map(|_| slot);
            } else {
                self.preview(at);
            }
        } else {
            self.cues[slot] = Some(self.snap(self.pos));
        }
    }

    /// The closest beat, or fraction of it, when it is quantized.
    fn snap(&self, at: f64) -> f64 {
        let Some(grid) = self.grid.filter(|_| self.quantize > 0.0) else {
            return at;
        };
        let snapped = grid.first + (grid.beats_at(at) / self.quantize).round() * self.quantize * grid.beat();
        if snapped < 0.0 { at } else { snapped }
    }

    /// How far from the beat the press came. A quantized jump keeps it, so the rhythm goes on.
    fn late(&self) -> f64 {
        self.pos - self.snap(self.pos)
    }

    /// Moves by whole beats, with the loop if there is one.
    pub fn beat_jump(&mut self, beats: f64) {
        let Some(grid) = self.grid.filter(|_| self.track.is_some()) else {
            return;
        };
        let mut by = beats * grid.beat();
        if self.looping
            && let Some((start, end)) = &mut self.bounds
        {
            // The loop has to fit in the track.
            if *start + by < 0.0 || *end + by > self.track.as_ref().map_or(0.0, |t| t.audio.seconds()) {
                return;
            }
            *start += by;
            *end += by;
        } else if self.pos + by < 0.0 {
            // To the start, on the beat.
            by += (-(self.pos + by) / grid.beat()).ceil() * grid.beat();
        }
        self.jump(self.pos + by);
        self.flip_from_here();
    }

    /// Repeats a beat of the bar that plays, or the first `beats` of it, while the pad is held.
    pub fn slice(&mut self, slot: usize, beats: f64, down: bool) {
        self.repeat(slot, beats, down, |at| (at / BAR).floor() * BAR + slot as f64);
    }

    /// Repeats the `beats` that sound now, while the pad is held. Its slots come after the ones of the slicer.
    pub fn roll(&mut self, slot: usize, beats: f64, down: bool) {
        self.repeat(ROLL_SLOT + slot, beats, down, |at| (at / beats).floor() * beats);
    }

    /// `from` gives the beat where it starts, for the one that sounds.
    fn repeat(&mut self, slot: usize, beats: f64, down: bool, from: impl Fn(f64) -> f64) {
        if !down {
            if self.slice.is_some_and(|s| s.slot == slot) {
                self.end_slice();
            }
            return;
        }
        let Some(grid) = self.grid.filter(|_| self.playing) else {
            return;
        };
        let slip = self.slice.map_or(self.pos, |s| s.slip);
        let at = grid.beats_at(slip);
        let start = grid.first + from(at) * grid.beat();
        let slice = Slice {
            slot,
            start,
            end: start + beats * grid.beat(),
            slip,
        };
        self.jump(start + at.rem_euclid(beats) * grid.beat());
        self.slice = Some(slice);
    }

    /// Slot of the slice that sounds.
    pub fn slicing(&self) -> Option<usize> {
        self.slice.map(|s| s.slot)
    }

    fn end_slice(&mut self) {
        if let Some(slice) = self.slice.take() {
            self.jump(slice.slip);
            if self.looping {
                self.wrap();
            }
        }
    }

    /// Goes to a saved loop, or out of it. An empty slot keeps the loop that plays, or a new one.
    pub fn saved_loop(&mut self, slot: usize) {
        self.slice = None;
        let Some((start, end)) = self.loops[slot] else {
            if !self.looping {
                self.toggle_loop();
            }
            self.loops[slot] = self.bounds.filter(|_| self.looping);
            return;
        };
        if self.looping && self.bounds == Some((start, end)) {
            self.looping = false;
            self.surface();
            return;
        }
        self.dive();
        self.jump(start + if self.playing { self.late() } else { 0.0 });
        self.set_loop(start, end);
    }

    fn set_loop(&mut self, start: f64, end: f64) {
        self.bounds = Some((start, end));
        self.looping = true;
        self.wrap();
    }

    /// Brings a position past the end back into the loop.
    pub fn wrap(&mut self) {
        if let Some((start, end)) = self.bounds
            && self.pos >= end
        {
            self.jump(start + (self.pos - start) % (end - start));
        }
    }

    /// Loop of `loop_beats` from the current beat, or out of the loop.
    pub fn toggle_loop(&mut self) {
        if self.looping {
            self.looping = false;
            self.surface();
            return;
        }
        let Some(grid) = self.grid.filter(|_| self.track.is_some()) else {
            return;
        };
        // Short loops start on their own fraction of the beat. A press slightly early takes the next one.
        let step = self.loop_beats.min(1.0);
        let start = grid.first + (grid.beats_at(self.pos) / step + 0.15).floor() * step * grid.beat();
        self.dive();
        self.set_loop(start, start + self.loop_beats * grid.beat());
    }

    pub fn scale_loop(&mut self, factor: f64) {
        let beats = self.loop_beats * factor;
        if !LOOP_BEATS.contains(&beats) {
            return;
        }
        self.loop_beats = beats;
        if let Some((start, end)) = self.bounds.filter(|_| self.looping) {
            self.set_loop(start, start + (end - start) * factor);
        }
    }

    pub fn loop_in(&mut self) {
        self.loop_in = self.track.is_some().then_some(self.snap(self.pos));
        self.looping = false;
        self.under = None;
    }

    pub fn loop_out(&mut self) {
        let end = self.snap(self.pos);
        if let Some(start) = self.loop_in.filter(|s| end - s > 0.02) {
            self.dive();
            self.set_loop(start, end);
        }
    }

    pub fn touch(&mut self, down: bool) {
        if down {
            self.dive();
        }
        self.hand = (down && self.track.is_some()).then_some(self.pos);
        self.ramp = None;
        self.surface();
    }

    /// Moves the record under the hand, or the stopped record.
    pub fn scratch(&mut self, seconds: f64) {
        match &mut self.hand {
            Some(hand) => *hand = (*hand + seconds).max(0.0),
            None if !self.playing => self.jump(self.pos + seconds),
            None => self.nudge(seconds),
        }
    }

    /// Speeds up or slows down for a moment, moving `seconds` in total.
    pub fn nudge(&mut self, seconds: f64) {
        if self.playing {
            self.bend = (self.bend + seconds / BEND_FADE).clamp(-MAX_BEND, MAX_BEND);
        } else {
            self.jump(self.pos + seconds);
        }
    }

    fn advance(&mut self) {
        let dt = 1.0 / self.out_rate;
        let before = self.pos;
        if let Some(hand) = self.hand {
            self.speed += (HAND * HAND * (hand - self.pos) - 2.0 * HAND * self.speed) * dt;
        } else {
            let target = if self.playing {
                self.tempo * (1.0 + self.bend)
            } else {
                0.0
            };
            if let Some(ramp) = &mut self.ramp {
                ramp.elapsed += dt;
                let left = self.motor.curve.left((ramp.elapsed / ramp.seconds).min(1.0));
                self.speed = target + (ramp.from - target) * left;
                if ramp.elapsed >= ramp.seconds {
                    self.ramp = None;
                }
            } else {
                self.speed += (target - self.speed) * dt / SPIN;
                // It would get closer and closer for ever, and tiny numbers are very slow.
                if target == 0.0 && self.speed.abs() < 1e-6 {
                    self.speed = 0.0;
                }
            }
            self.bend -= self.bend * dt / BEND_FADE;
        }
        self.pos += self.speed * dt;
        let end = self.seconds();
        if self.pos >= end || self.pos < 0.0 {
            self.pos = self.pos.clamp(0.0, end);
            self.speed = 0.0;
            self.ramp = None;
            if self.hand.is_none() && self.pos > 0.0 {
                self.playing = false;
            }
        }
        if let Some(under) = &mut self.under {
            *under = (*under + self.tempo * dt).min(end);
        }
        self.leap(before);
        if let Some(slice) = &mut self.slice {
            slice.slip += self.speed * dt;
            let Slice { start, end, .. } = *slice;
            if self.pos >= end && self.hand.is_none() {
                self.jump(start + (self.pos - start) % (end - start));
            }
        } else if self.looping && self.hand.is_none() && self.bounds.is_some_and(|(_, end)| before < end) {
            self.wrap();
        }
        self.fade.0 += self.speed * dt;
        self.fade.1 = (self.fade.1 - dt).max(0.0);
    }

    /// The sound at `pos`: the stem that goes to the effects (everything when `target` is none) and the rest.
    fn sound(&self, pos: f64, target: Option<usize>) -> (Frame, Frame) {
        const SILENCE: Frame = [0.0; 2];
        let Some(track) = &self.track else {
            return (SILENCE, SILENCE);
        };
        let Some(stems) = &self.stems else {
            let audio = &track.audio;
            let frame = read(&audio.frames, pos * f64::from(audio.rate));
            return (scale(frame, audio.unit()), SILENCE);
        };
        let at = pos * f64::from(stems.rate);
        let mut sum = (SILENCE, SILENCE);
        for (i, part) in stems.parts.iter().enumerate() {
            let gain = self.stem_level[i].value() / 32_768.0;
            if gain == 0.0 {
                continue;
            }
            let to = if target.is_none_or(|t| t == i) {
                &mut sum.0
            } else {
                &mut sum.1
            };
            *to = add(*to, scale(read(part, at), gain));
        }
        sum
    }

    /// Stopped, with nothing that could move it.
    fn still(&self) -> bool {
        !self.playing && self.speed == 0.0 && self.hand.is_none() && self.slice.is_none()
    }

    /// Next frame, split as in `sound`.
    pub fn run(&mut self, target: Option<usize>) -> (Frame, Frame) {
        if self.track.is_none() {
            return ([0.0; 2], [0.0; 2]);
        }
        for (i, level) in self.stem_level.iter_mut().enumerate() {
            level.target = if self.muted[i] { 0.0 } else { 1.0 };
            level.next();
        }
        if self.still() {
            self.fade.1 = 0.0;
            self.grain = None;
            return ([0.0; 2], [0.0; 2]);
        }
        self.advance();
        // A record that hardly moves is silent, instead of holding a constant value.
        let gain = (self.speed.abs() * 20.0).min(1.0) as f32;
        self.tune();
        let (mut wet, mut dry) = self.sound(self.grain.map_or(self.pos, |g| g.at), target);
        if let Some(grain) = self.grain.filter(|g| g.fade > 0.0) {
            let old = self.sound(grain.old, target);
            let t = (grain.fade / OVERLAP) as f32;
            wet = add(scale(wet, 1.0 - t), scale(old.0, t));
            dry = add(scale(dry, 1.0 - t), scale(old.1, t));
        }
        if self.fade.1 > 0.0 {
            let old = self.sound(self.fade.0, target);
            let t = (self.fade.1 / JUMP) as f32;
            wet = add(scale(wet, 1.0 - t), scale(old.0, t));
            dry = add(scale(dry, 1.0 - t), scale(old.1, t));
        }
        (scale(wet, gain), scale(dry, gain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    #[test]
    fn slip_comes_back_to_where_the_track_would_be() {
        let mut d = deck(60);
        d.grid = Some(Grid { bpm: 120.0, first: 0.0 });
        d.cues[1] = Some(20.0);
        d.set_slip(true);
        d.play_pause();
        let run = |d: &mut Deck, seconds: f64| (0..(seconds * 44_100.0) as usize).for_each(|_| _ = d.run(None));
        run(&mut d, 1.0);
        let start = d.pos;
        // A loop, a hot cue that is held inside of it, and the hand.
        d.toggle_loop();
        run(&mut d, 3.0);
        assert!(d.pos < 3.1);
        d.hot_cue(1, true);
        run(&mut d, 1.0);
        assert!((d.pos - 21.0).abs() < 0.01);
        d.hot_cue(1, false);
        assert!((d.pos - start - 4.0).abs() < 1e-3, "{}", d.pos);
        d.touch(true);
        d.scratch(-0.5);
        run(&mut d, 1.0);
        assert!(d.pos < start + 4.0);
        d.touch(false);
        run(&mut d, 1.0);
        assert!((d.pos - start - 6.0).abs() < 0.01, "{}", d.pos);
        // Two at once: the last one to end brings it back.
        d.toggle_loop();
        d.touch(true);
        run(&mut d, 3.0);
        d.toggle_loop();
        assert!(d.pos < start + 7.0);
        d.touch(false);
        assert!((d.pos - start - 9.0).abs() < 0.01, "{}", d.pos);
        // A jump on purpose stays, and without slip nothing comes back.
        d.toggle_loop();
        d.seek(40.0);
        run(&mut d, 1.0);
        d.set_slip(false);
        d.hot_cue(1, true);
        d.hot_cue(1, false);
        run(&mut d, 1.0);
        assert!((d.pos - 21.0).abs() < 0.01, "{}", d.pos);
    }

    fn deck(seconds: usize) -> Deck {
        let mut deck = Deck::new(RATE as f32);
        deck.load(Some(Arc::new(Track {
            id: 1,
            audio: Audio::new(RATE, vec![[0.5; 2]; seconds * RATE as usize]),
            grid: Some(Grid { bpm: 120.0, first: 0.0 }),
            cues: [None; HOT_CUES],
            loops: [None; LOOPS],
            flip: vec![],
            flip_auto: false,
            loudness: None,
        })));
        deck
    }

    fn run(deck: &mut Deck, seconds: f64) {
        for _ in 0..(seconds * f64::from(RATE)) as usize {
            deck.run(None);
        }
    }

    #[test]
    fn audio_keeps_what_goes_past_full_scale() {
        let sound = [[0.5, -1.0], [0.25, 1.0], [-1.5, 3.9], [f32::NAN, 0.1]];
        let audio = Audio::new(RATE, sound);
        for (kept, wanted) in audio.iter().zip(sound).take(3) {
            assert!(
                (0..2).all(|ch| (kept[ch] - wanted[ch]).abs() < 2e-4),
                "{kept:?} {wanted:?}"
            );
        }
        assert_eq!(audio.frame(3).unwrap()[0], 0.0);
        assert_eq!(audio.frame(4), None);
        // What fits stays as it is in the file.
        assert_eq!(Audio::new(RATE, [[-1.0, 0.5]]).frames, [[-32_768, 16_384]]);
    }

    /// A tone of 440 Hz, and the one that comes out of it.
    fn tone(change: impl FnOnce(&mut Deck)) -> (f64, f32) {
        let mut d = deck(20);
        let track = Track {
            audio: Audio::new(
                RATE,
                (0..20 * RATE)
                    .map(|i| [(f64::from(i) * 440.0 / f64::from(RATE) * std::f64::consts::TAU).sin() as f32; 2]),
            ),
            id: 2,
            grid: None,
            cues: [None; HOT_CUES],
            loops: [None; LOOPS],
            flip: vec![],
            flip_auto: false,
            loudness: None,
        };
        d.load(Some(Arc::new(track)));
        d.play_pause();
        change(&mut d);
        run(&mut d, 0.2);
        let (mut last, mut crossings, mut step) = (d.run(None).0[0], 0, 0.0f32);
        for _ in 0..4 * RATE {
            let x = d.run(None).0[0];
            crossings += i32::from(last < 0.0 && x >= 0.0);
            step = step.max((x - last).abs());
            last = x;
        }
        (f64::from(crossings) / 4.0, step)
    }

    #[test]
    fn flip_makes_the_same_jumps() {
        let mut d = deck(20);
        d.play_pause();
        d.record_flip();
        let mut path = vec![];
        // Measured between two jumps, not at the instant of one.
        let mut step = |d: &mut Deck| {
            run(d, 0.2);
            path.push(d.pos);
            run(d, 0.3);
        };
        step(&mut d);
        d.seek(8.0);
        step(&mut d);
        d.beat_jump(-4.0);
        step(&mut d);
        d.slice(0, 0.5, true);
        step(&mut d);
        d.slice(0, 0.5, false);
        step(&mut d);
        d.record_flip();
        let leaps = d.flip().to_vec();
        assert!(leaps.len() > 4 && d.flip_mode() == FlipMode::Off);
        // From the start it goes through the same places.
        d.seek(0.0);
        d.play_flip();
        for place in &path {
            run(&mut d, 0.2);
            assert!((d.pos - place).abs() < 0.03, "{} instead of {place}", d.pos);
            run(&mut d, 0.3);
        }
        assert_eq!(d.flip(), leaps);
        // Back to the start by hand, it starts again. Off, the track plays as it is.
        d.seek(0.0);
        run(&mut d, 0.8);
        assert!((d.pos - 8.3).abs() < 0.03, "{}", d.pos);
        d.play_flip();
        d.seek(0.0);
        run(&mut d, 1.0);
        assert!(d.pos < 1.1);
    }

    #[test]
    fn flip_never_grows_past_its_room() {
        let mut d = deck(20);
        d.play_pause();
        d.record_flip();
        for i in 0..FLIP + 10 {
            d.seek((i % 9) as f64);
        }
        assert_eq!((d.flip().len(), d.flip_mode()), (FLIP, FlipMode::Off));
        assert_eq!(d.flip.capacity(), FLIP);
    }

    #[test]
    fn key_lock_keeps_the_pitch() {
        let near = |(hz, step): (f64, f32), wanted: f64| {
            assert!((hz - wanted).abs() < 2.0, "{hz} instead of {wanted}");
            // No clicks: a tone never moves faster than its own slope.
            let slope = wanted * std::f64::consts::TAU / f64::from(RATE);
            assert!(f64::from(step) < slope * 1.3, "{step} over {slope}");
        };
        near(tone(|d| d.tempo = 1.08), 475.2);
        for tempo in [0.5, 0.92, 1.0, 1.03, 1.5] {
            let locked = |d: &mut Deck| {
                d.tempo = tempo;
                d.key_lock = true;
            };
            near(tone(locked), 440.0);
        }
        near(tone(|d| d.set_shift(3)), 440.0 * 0.25f64.exp2());
        // The tempo does not change.
        let mut d = deck(20);
        d.play_pause();
        d.set_shift(-5);
        run(&mut d, 5.0);
        assert!((d.pos - 5.0).abs() < 0.03);
        let away = d.grain.unwrap().at - d.pos;
        assert!(away.abs() < 0.03, "{away}");
        // The hand scratches the record as it is.
        d.touch(true);
        run(&mut d, 0.01);
        assert!(d.grain.is_none());
    }

    #[test]
    fn quantize_rounds_to_the_beat() {
        let mut d = deck(20);
        d.play_pause();
        d.quantize = 1.0;
        // A cue pressed late is put on the beat, and jumping to it keeps the rhythm.
        d.seek(2.1);
        d.hot_cue(0, true);
        assert_eq!(d.cues[0], Some(2.0));
        d.seek(6.4);
        d.hot_cue(0, true);
        assert!((d.pos - 1.9).abs() < 1e-9);
        d.loop_in();
        run(&mut d, 1.0);
        d.loop_out();
        assert_eq!(d.bounds, Some((2.0, 3.0)));
        d.quantize = 0.0;
        d.seek(7.13);
        d.hot_cue(1, true);
        assert_eq!(d.cues[1], Some(7.13));
    }

    #[test]
    fn beat_jump_stays_on_the_beat() {
        let mut d = deck(20);
        d.seek(1.2);
        d.beat_jump(4.0);
        assert!((d.pos - 3.2).abs() < 1e-9);
        d.beat_jump(-8.0);
        assert!((d.pos - 0.2).abs() < 1e-9);
        // The loop goes with it, if it fits.
        d.toggle_loop();
        d.beat_jump(16.0);
        assert!((d.pos - 8.2).abs() < 1e-9 && d.looping);
        assert_eq!(d.bounds, Some((8.0, 10.0)));
        d.beat_jump(32.0);
        assert_eq!(d.bounds, Some((8.0, 10.0)));
    }

    #[test]
    fn slicer_repeats_and_the_track_goes_on() {
        let mut d = deck(20);
        d.play_pause();
        run(&mut d, 0.2);
        // In the second bar.
        d.seek(3.1);
        d.slice(3, 1.0, true);
        assert_eq!(d.slicing(), Some(3));
        assert!((d.pos - 3.6).abs() < 1e-9);
        for _ in 0..30 {
            run(&mut d, 0.1);
            assert!((3.5..4.01).contains(&d.pos), "{}", d.pos);
        }
        d.slice(0, 0.5, true);
        assert_eq!(d.slice.unwrap().start, 6.0);
        // Letting go of the first pad does not stop the second one.
        d.slice(3, 1.0, false);
        assert_eq!(d.slicing(), Some(0));
        d.slice(0, 0.5, false);
        assert!((d.pos - 6.1).abs() < 1e-3, "{}", d.pos);
    }

    #[test]
    fn rolls_repeat_what_sounds() {
        let mut d = deck(20);
        d.play_pause();
        run(&mut d, 0.2);
        // Beat 6.2, inside of the quarter that starts at 6.
        d.seek(3.1);
        d.roll(1, 0.25, true);
        assert_eq!((d.slicing(), d.pos), (Some(ROLL_SLOT + 1), 3.1));
        for _ in 0..10 {
            run(&mut d, 0.1);
            assert!((3.0..3.126).contains(&d.pos), "{}", d.pos);
        }
        // Another one takes its place, from where the track would be.
        d.roll(3, 1.0, true);
        assert_eq!(d.slice.unwrap().start, 4.0);
        d.roll(1, 0.25, false);
        assert!(d.slicing().is_some());
        d.roll(3, 1.0, false);
        assert!((d.pos - 4.1).abs() < 1e-3, "{}", d.pos);
    }

    #[test]
    fn loops_are_saved_and_recalled() {
        let mut d = deck(20);
        d.play_pause();
        d.seek(4.0);
        d.saved_loop(2);
        assert_eq!((d.loops[2], d.looping), (Some((4.0, 6.0)), true));
        // The same pad lets it go.
        d.saved_loop(2);
        assert!(!d.looping);
        d.seek(12.0);
        d.saved_loop(2);
        assert!(d.looping && (d.pos - 4.0).abs() < 1e-9);
        run(&mut d, 5.0);
        assert!((4.0..6.01).contains(&d.pos));
    }

    #[test]
    fn grid_is_moved_by_hand() {
        let grid = Grid { bpm: 120.0, first: 0.1 };
        // Ten beats after the anchor the beat was 50 ms late.
        let new = grid.stretch(10.2, 15.1, 0.05);
        assert!((new.beats_at(10.1) - 20.0).abs() < 1e-9 && (new.beats_at(15.15) - 30.0).abs() < 1e-9);
        assert_eq!(grid.stretch(10.2, 10.15, 0.05), grid);
        // The bar is kept, the beat is not only one of four.
        let tidy = Grid { bpm: 120.0, first: 7.6 }.tidy();
        assert!((tidy.first - 1.6).abs() < 1e-9);
    }

    #[test]
    fn plays_at_tempo() {
        let mut d = deck(10);
        d.tempo = 1.5;
        d.play_pause();
        run(&mut d, 2.0);
        assert!((d.pos - 3.0).abs() < 0.02, "{}", d.pos);
        d.play_pause();
        run(&mut d, 1.0);
        assert!((d.pos - 3.0).abs() < 0.02);
        assert!(d.run(None).0[0].abs() < 1e-3);
    }

    /// A deck at `tempo` that has just been stopped, with what it sounds like until it is silent.
    fn stopped(curve: Curve, brake: f32, tempo: f64) -> (Deck, Vec<f32>) {
        let mut d = deck(20);
        d.motor = Motor {
            brake,
            spin_up: 0.0,
            curve,
        };
        d.tempo = tempo;
        d.play_pause();
        run(&mut d, 1.0);
        d.play_pause();
        let sound = (0..RATE * 5).map(|_| d.run(None).0[0]).collect();
        (d, sound)
    }

    #[test]
    fn pause_without_brake_is_instant() {
        let (d, sound) = stopped(Curve::Linear, 0.0, 1.0);
        // The 4 ms it moves after the stop are the ones it lost at the start. The declick is over in 50 ms.
        assert!((d.pos - 1.0).abs() < 0.001, "{}", d.pos);
        assert!(sound[2205..].iter().all(|x| x.abs() < 1e-3));
    }

    #[test]
    fn brake_slows_down_without_clicks() {
        for (curve, tempo) in [
            (Curve::Linear, 1.0),
            (Curve::Exponential, 1.08),
            (Curve::Turntable, 0.92),
        ] {
            let (d, sound) = stopped(curve, 2.0, tempo);
            // Ground covered: half of the way at full speed, less for the curve that falls first.
            let share = if curve == Curve::Exponential { 0.236 } else { 0.5 };
            let expected = tempo * (1.0 + 2.0 * share);
            assert!((d.pos - expected).abs() < 0.02, "{curve:?}: {} {expected}", d.pos);
            assert_eq!(d.speed, 0.0);
            assert!(!d.braking() && !d.playing);
            let step = sound.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(step < 0.002, "{curve:?}: {step}");
            assert_eq!(sound[RATE as usize * 3], 0.0);
        }
    }

    #[test]
    fn brake_only_goes_down() {
        for curve in [Curve::Linear, Curve::Exponential, Curve::Turntable] {
            let steps: Vec<f64> = (0..=100).map(|i| curve.left(f64::from(i) / 100.0)).collect();
            assert!((steps[0] - 1.0).abs() < 1e-9 && steps[100].abs() < 1e-9);
            assert!(steps.windows(2).all(|w| w[1] <= w[0]), "{curve:?}");
            assert_eq!(Curve::from(curve as u32), curve);
        }
    }

    #[test]
    fn play_cancels_the_brake() {
        let mut d = deck(20);
        d.motor.brake = 2.0;
        d.play_pause();
        run(&mut d, 1.0);
        d.play_pause();
        run(&mut d, 1.0);
        assert!(d.braking() && d.speed > 0.4 && d.speed < 0.6);
        d.play_pause();
        assert!(d.playing && !d.braking());
        run(&mut d, 0.1);
        assert!((d.speed - 1.0).abs() < 1e-3);
    }

    #[test]
    fn spin_up_starts_slowly() {
        let mut d = deck(20);
        d.motor.spin_up = 1.0;
        d.motor.curve = Curve::Linear;
        d.play_pause();
        run(&mut d, 1.0);
        assert!((d.pos - 0.5).abs() < 0.01, "{}", d.pos);
        run(&mut d, 1.0);
        assert!((d.pos - 1.5).abs() < 0.01);
    }

    #[test]
    fn brake_button_works_without_a_time() {
        let mut d = deck(20);
        d.play_pause();
        run(&mut d, 1.0);
        d.brake();
        run(&mut d, 0.5);
        assert!(d.braking() && d.speed > 0.4);
        // CUE goes back at once instead of moving the cue point.
        d.cue(true);
        assert_eq!((d.pos, d.playing, d.braking()), (0.0, false, false));
    }

    #[test]
    fn stops_at_the_end() {
        let mut d = deck(1);
        d.play_pause();
        run(&mut d, 1.5);
        assert!(!d.playing);
        assert_eq!(d.pos, 1.0);
    }

    #[test]
    fn cue_sets_previews_and_returns() {
        let mut d = deck(10);
        d.seek(2.0);
        d.cue(true);
        run(&mut d, 0.5);
        assert!(d.pos > 2.4);
        d.cue(false);
        assert_eq!((d.pos, d.playing), (2.0, false));
        d.cue(true);
        d.play_pause();
        d.cue(false);
        assert!(d.playing);
        run(&mut d, 1.0);
        d.cue(true);
        assert_eq!((d.pos, d.playing), (2.0, false));
        d.cue(false);
        assert!(!d.playing);
    }

    #[test]
    fn hot_cue_sets_then_jumps() {
        let mut d = deck(10);
        d.play_pause();
        run(&mut d, 1.0);
        d.hot_cue(0, true);
        d.hot_cue(0, false);
        let at = d.cues[0].unwrap();
        run(&mut d, 1.0);
        d.hot_cue(0, true);
        assert_eq!(d.pos, at);
        assert!(d.playing);
    }

    #[test]
    fn auto_loop_snaps_to_the_beat_and_repeats() {
        let mut d = deck(20);
        d.play_pause();
        run(&mut d, 1.2);
        d.toggle_loop();
        assert_eq!(d.bounds, Some((1.0, 3.0)));
        run(&mut d, 5.0);
        assert!((1.0..3.0).contains(&d.pos));
        d.scale_loop(0.5);
        assert_eq!(d.bounds, Some((1.0, 2.0)));
        assert!((1.0..2.0).contains(&d.pos));
        d.toggle_loop();
        run(&mut d, 2.0);
        assert!(d.pos > 2.5);
    }

    #[test]
    fn manual_loop_needs_both_ends() {
        let mut d = deck(20);
        d.loop_out();
        assert!(!d.looping);
        d.play_pause();
        run(&mut d, 1.0);
        d.loop_in();
        run(&mut d, 0.7);
        d.loop_out();
        let (a, b) = d.bounds.unwrap();
        assert!(d.looping && (b - a - 0.7).abs() < 0.01);
    }

    #[test]
    fn hand_holds_and_moves_the_record() {
        let mut d = deck(20);
        d.seek(5.0);
        d.play_pause();
        run(&mut d, 1.0);
        d.touch(true);
        let at = d.pos;
        run(&mut d, 0.5);
        assert!((d.pos - at).abs() < 0.02);
        d.scratch(-1.0);
        run(&mut d, 0.5);
        assert!((d.pos - at + 1.0).abs() < 0.02);
        d.touch(false);
        run(&mut d, 1.0);
        assert!((d.pos - at).abs() < 0.05);
    }

    #[test]
    fn nudge_moves_what_it_says() {
        let (mut a, mut b) = (deck(20), deck(20));
        a.play_pause();
        b.play_pause();
        run(&mut a, 1.0);
        run(&mut b, 1.0);
        a.nudge(0.02);
        run(&mut a, 2.0);
        run(&mut b, 2.0);
        assert!((a.pos - b.pos - 0.02).abs() < 0.002, "{}", a.pos - b.pos);
    }

    #[test]
    fn stems_mute_and_split() {
        let mut d = deck(5);
        d.stems = Some(Arc::new(Stems {
            rate: RATE,
            parts: std::array::from_fn(|i| vec![[1000 * (i as i16 + 1); 2]; 5 * RATE as usize]),
        }));
        d.muted = [true, false, false, false];
        d.play_pause();
        run(&mut d, 1.0);
        let unit = 1000.0 / 32_768.0;
        let (wet, dry) = d.run(Some(3));
        assert!((wet[0] - 4.0 * unit).abs() < 1e-3);
        assert!((dry[0] - 5.0 * unit).abs() < 1e-3);
    }
}
