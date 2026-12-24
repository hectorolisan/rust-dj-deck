//! One turntable: transport, loops, hot cues and jog wheel. Positions are seconds of the track.

use crate::dsp::{Frame, Smooth, add, scale};
use std::sync::Arc;

pub const HOT_CUES: usize = 8;
pub const STEMS: usize = 4;

/// Decoded sound, stereo.
pub struct Audio {
    pub rate: u32,
    pub frames: Vec<Frame>,
}

impl Audio {
    pub fn seconds(&self) -> f64 {
        self.frames.len() as f64 / f64::from(self.rate)
    }
}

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
}

pub struct Track {
    pub id: i64,
    pub audio: Audio,
    pub grid: Option<Grid>,
    pub cues: [Option<f64>; HOT_CUES],
}

/// Drums, bass, other and vocals, the order of the Demucs model. 16 bits: four float copies would not fit in memory.
pub struct Stems {
    pub rate: u32,
    pub parts: [Vec<[i16; 2]>; STEMS],
}

trait Sound: Copy {
    fn frame(self) -> Frame;
}

impl Sound for Frame {
    fn frame(self) -> Frame {
        self
    }
}

impl Sound for [i16; 2] {
    fn frame(self) -> Frame {
        self.map(|v| f32::from(v) / 32_768.0)
    }
}

/// Sample at a fractional index, cubic Hermite. Silence outside the sound.
fn read<T: Sound>(frames: &[T], at: f64) -> Frame {
    let i = at.floor();
    let t = (at - i) as f32;
    let i = i as i64;
    let get = |k: i64| {
        usize::try_from(i + k)
            .ok()
            .and_then(|k| frames.get(k))
            .map_or([0.0; 2], |f| f.frame())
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
/// Crossfade that hides jumps.
const JUMP: f64 = 0.005;
pub const LOOP_BEATS: std::ops::RangeInclusive<f64> = 0.125..=32.0;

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
    pub cue: f64,
    /// CUE or a hot cue is held on a stopped deck: where to go back on release.
    preview: Option<f64>,
    pub bounds: Option<(f64, f64)>,
    pub looping: bool,
    pub loop_beats: f64,
    loop_in: Option<f64>,
    /// Where the hand on the jog wheel wants the record.
    hand: Option<f64>,
    /// Position before the last jump and seconds of crossfade left.
    fade: (f64, f64),
    pub stem_gain: [f32; STEMS],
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
            cue: 0.0,
            preview: None,
            bounds: None,
            looping: false,
            loop_beats: 4.0,
            loop_in: None,
            hand: None,
            fade: (0.0, 0.0),
            stem_gain: [1.0; STEMS],
            muted: [false; STEMS],
            stem_level: [Smooth::new(1.0, 5.0, out_rate); STEMS],
        }
    }

    /// Puts a track on the platter and returns what was there. The tempo stays: it belongs to the fader.
    pub fn load(&mut self, track: Option<Arc<Track>>) -> (Option<Arc<Track>>, Option<Arc<Stems>>) {
        self.grid = track.as_ref().and_then(|t| t.grid);
        self.cues = track.as_ref().map_or([None; HOT_CUES], |t| t.cues);
        self.cue = self.grid.map_or(0.0, |g| g.first.max(0.0));
        self.pos = self.cue;
        self.playing = false;
        self.speed = 0.0;
        self.bend = 0.0;
        self.preview = None;
        self.bounds = None;
        self.looping = false;
        self.loop_in = None;
        self.hand = None;
        self.fade.1 = 0.0;
        self.muted = [false; STEMS];
        (std::mem::replace(&mut self.track, track), self.stems.take())
    }

    pub fn seconds(&self) -> f64 {
        self.track.as_ref().map_or(0.0, |t| t.audio.seconds())
    }

    pub fn jump(&mut self, to: f64) {
        self.fade = (self.pos, JUMP);
        self.pos = to.clamp(0.0, self.seconds());
        if let Some(hand) = &mut self.hand {
            *hand = self.pos;
        }
    }

    pub fn seek(&mut self, to: f64) {
        self.jump(to);
        // Out of the loop on purpose: it must not pull the track back.
        if self.bounds.is_some_and(|(a, b)| !(a..b).contains(&self.pos)) {
            self.looping = false;
        }
    }

    pub fn play_pause(&mut self) {
        if self.track.is_none() {
            return;
        }
        // PLAY while CUE is held keeps the track going.
        if self.preview.take().is_none() {
            self.playing = !self.playing;
        }
    }

    /// Plays from the cue point, again and again with each press.
    pub fn stutter(&mut self) {
        if self.track.is_some() {
            self.preview = None;
            self.seek(self.cue);
            self.playing = true;
        }
    }

    fn preview(&mut self, at: f64) {
        self.jump(at);
        self.preview = Some(at);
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
        } else if self.playing {
            self.preview = None;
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
        } else if self.track.is_none() {
        } else if let Some(at) = self.cues[slot] {
            if self.playing {
                self.seek(at);
            } else {
                self.preview(at);
            }
        } else {
            self.cues[slot] = Some(self.pos);
        }
    }

    fn set_loop(&mut self, start: f64, end: f64) {
        self.bounds = Some((start, end));
        self.looping = true;
        self.wrap();
    }

    /// Brings a position past the end back into the loop.
    fn wrap(&mut self) {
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
            return;
        }
        let Some(grid) = self.grid.filter(|_| self.track.is_some()) else {
            return;
        };
        // Short loops start on their own fraction of the beat. A press slightly early takes the next one.
        let step = self.loop_beats.min(1.0);
        let start = grid.first + (grid.beats_at(self.pos) / step + 0.15).floor() * step * grid.beat();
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
        self.loop_in = self.track.is_some().then_some(self.pos);
        self.looping = false;
    }

    pub fn loop_out(&mut self) {
        if let Some(start) = self.loop_in.filter(|s| self.pos - s > 0.02) {
            self.set_loop(start, self.pos);
        }
    }

    pub fn touch(&mut self, down: bool) {
        self.hand = (down && self.track.is_some()).then_some(self.pos);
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
            self.speed += (target - self.speed) * dt / SPIN;
            self.bend -= self.bend * dt / BEND_FADE;
        }
        self.pos += self.speed * dt;
        let end = self.seconds();
        if self.pos >= end || self.pos < 0.0 {
            self.pos = self.pos.clamp(0.0, end);
            self.speed = 0.0;
            if self.hand.is_none() && self.pos > 0.0 {
                self.playing = false;
            }
        }
        if self.looping && self.hand.is_none() && self.bounds.is_some_and(|(_, end)| before < end) {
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
            return (read(&track.audio.frames, pos * f64::from(track.audio.rate)), SILENCE);
        };
        let at = pos * f64::from(stems.rate);
        let mut sum = (SILENCE, SILENCE);
        for (i, part) in stems.parts.iter().enumerate() {
            let gain = self.stem_level[i].value();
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

    /// Next frame, split as in `sound`.
    pub fn run(&mut self, target: Option<usize>) -> (Frame, Frame) {
        if self.track.is_none() {
            return ([0.0; 2], [0.0; 2]);
        }
        for (i, level) in self.stem_level.iter_mut().enumerate() {
            level.target = if self.muted[i] { 0.0 } else { self.stem_gain[i] };
            level.next();
        }
        self.advance();
        // A record that hardly moves is silent, instead of holding a constant value.
        let gain = (self.speed.abs() * 20.0).min(1.0) as f32;
        let (mut wet, mut dry) = self.sound(self.pos, target);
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

    fn deck(seconds: usize) -> Deck {
        let mut deck = Deck::new(RATE as f32);
        deck.load(Some(Arc::new(Track {
            id: 1,
            audio: Audio {
                rate: RATE,
                frames: vec![[0.5; 2]; seconds * RATE as usize],
            },
            grid: Some(Grid { bpm: 120.0, first: 0.0 }),
            cues: [None; HOT_CUES],
        })));
        deck
    }

    fn run(deck: &mut Deck, seconds: f64) {
        for _ in 0..(seconds * f64::from(RATE)) as usize {
            deck.run(None);
        }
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
