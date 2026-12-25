//! Sounds that the sampler has until the user loads their own. Made here, so there is no license of others to follow.

use crate::deck::Audio;
use crate::dsp::Frame;
use std::f32::consts::{PI, TAU};

const RATE: u32 = 48_000;
/// Name on the pad and how to make it.
pub type Sound = (&'static str, fn() -> Audio);

/// From the first pad on.
pub const SOUNDS: [Sound; 4] = [
    ("Airhorn", airhorn),
    ("Siren", siren),
    ("Subdrop", subdrop),
    ("Sweep up", sweep_up),
];

fn render(seconds: f32, mut f: impl FnMut(f32) -> Frame) -> Vec<Frame> {
    let len = (seconds * RATE as f32) as usize;
    (0..len).map(|i| f(i as f32 / RATE as f32)).collect()
}

/// `peak` leaves room for the music under it.
fn finish(mut frames: Vec<Frame>, peak: f32) -> Audio {
    let highest = frames.iter().flatten().fold(0.0f32, |a, x| a.max(x.abs()));
    for x in frames.iter_mut().flatten() {
        *x *= peak / highest;
    }
    Audio { rate: RATE, frames }
}

/// From 0 to 1 and back at the ends, so nothing clicks.
fn fade(t: f32, length: f32, attack: f32, release: f32) -> f32 {
    (t / attack).min((length - t) / release).clamp(0.0, 1.0)
}

/// Repeats from side to side.
fn echo(frames: &mut [Frame], seconds: f32, feedback: f32) {
    let delay = (seconds * RATE as f32) as usize;
    for i in delay..frames.len() {
        let [l, r] = frames[i - delay];
        frames[i][0] += r * feedback;
        frames[i][1] += l * feedback * 0.8;
    }
}

#[derive(Default)]
struct Saw(f32);

impl Saw {
    fn next(&mut self, freq: f32) -> f32 {
        let step = freq / RATE as f32;
        self.0 = (self.0 + step).fract();
        // Rounds the jump (polyBLEP): a raw one aliases.
        let jump = if self.0 < step {
            let x = self.0 / step;
            2.0 * x - x * x - 1.0
        } else if self.0 > 1.0 - step {
            let x = (self.0 - 1.0) / step;
            x * x + 2.0 * x + 1.0
        } else {
            0.0
        };
        2.0 * self.0 - 1.0 - jump
    }
}

/// Resonant band pass that can move while it runs.
#[derive(Default)]
struct Band([f32; 2]);

impl Band {
    fn run(&mut self, x: f32, freq: f32, width: f32) -> f32 {
        let g = (PI * freq / RATE as f32).tan();
        let s = &mut self.0;
        let v1 = (s[0] + g * (x - s[1])) / (1.0 + g * (g + width));
        let v2 = s[1] + g * v1;
        *s = [2.0 * v1 - s[0], 2.0 * v2 - s[1]];
        v1 * width
    }
}

/// Three short blasts and a long one of three horns.
fn airhorn() -> Audio {
    const BLASTS: [(f32, f32); 4] = [(0.0, 0.12), (0.17, 0.12), (0.34, 0.12), (0.51, 1.1)];
    const HORNS: [f32; 6] = [466.0, 469.0, 587.0, 584.0, 698.0, 702.0];
    let mut saws: [Saw; 6] = Default::default();
    let mut bands: [Band; 2] = Default::default();
    let mut frames = render(2.3, |t| {
        let blast = BLASTS.iter().find(|(at, long)| (*at..at + long).contains(&t));
        let Some((at, long)) = blast else {
            return [0.0; 2];
        };
        let t = t - at;
        // The air takes a moment to reach the pitch, and runs out at the end.
        let bend = 1.0 - 0.08 * (-t / 0.012).exp() - 0.05 * (1.0 - (long - t) / 0.15).max(0.0);
        let mut x = 0.0;
        for (saw, freq) in saws.iter_mut().zip(HORNS) {
            x += saw.next(freq * bend);
        }
        let x = (x * 0.8).tanh();
        let x = x * 0.35 + bands[0].run(x, 1_400.0, 0.7) + bands[1].run(x, 2_900.0, 0.6) * 0.8;
        [x * fade(t, *long, 0.006, 0.03); 2]
    });
    echo(&mut frames, 0.13, 0.22);
    finish(frames, 0.8)
}

/// Dub siren: a hollow tone that goes up and down, with echoes.
fn siren() -> Audio {
    const LONG: f32 = 2.4;
    let mut phase = 0.0f32;
    let mut frames = render(4.0, |t| {
        let swing = -(TAU * 1.25 * t).cos();
        phase = (phase + 760.0 * (0.62 * swing).exp2() / RATE as f32).fract();
        let x = ((TAU * phase).sin() * 2.5).tanh();
        [x * fade(t, LONG, 0.01, 0.05); 2]
    });
    echo(&mut frames, 0.3, 0.45);
    let len = frames.len() as f32;
    for (i, frame) in frames.iter_mut().enumerate() {
        *frame = frame.map(|x| x * fade(i as f32, len, 1.0, 0.3 * RATE as f32));
    }
    // Its peak is most of what it is: as high as the others, it would cover them.
    finish(frames, 0.5)
}

/// Low tone that falls until it is only felt.
fn subdrop() -> Audio {
    const LONG: f32 = 3.0;
    let mut phase = 0.0f32;
    let frames = render(LONG, |t| {
        phase = (phase + (32.0 + 150.0 * (-t / 0.55).exp()) / RATE as f32).fract();
        // Some harmonics, or small speakers play nothing.
        let x = ((TAU * phase).sin() * 1.6).tanh();
        [x * fade(t, LONG, 0.004, 1.6); 2]
    });
    finish(frames, 0.8)
}

/// Noise that rises and stops dead, to lead into a drop.
fn sweep_up() -> Audio {
    const LONG: f32 = 4.0;
    let mut seed = 0x2545_F491u32;
    let mut bands: [Band; 2] = Default::default();
    let mut saw = Saw::default();
    let frames = render(LONG, |t| {
        let up = t / LONG;
        let tone = saw.next(110.0 * (3.0 * up).exp2()) * 0.25;
        let level = up.powf(1.5) * fade(t, LONG, 0.05, 0.012);
        std::array::from_fn(|side| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            bands[side].run(noise + tone, 250.0 * 44.0f32.powf(up), 0.45) * level
        })
    });
    finish(frames, 0.8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Crossings of zero per second, which follow the pitch.
    fn pitch(audio: &Audio, from: f32, to: f32) -> f32 {
        let part = &audio.frames[(from * RATE as f32) as usize..(to * RATE as f32) as usize];
        let ups = part.windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count();
        ups as f32 / (to - from)
    }

    #[test]
    fn sounds_are_loud_and_do_not_click() {
        for (name, make) in SOUNDS {
            let audio = make();
            assert!((1.0..5.0).contains(&audio.seconds()), "{name}");
            let peak = audio.frames.iter().flatten().fold(0.0f32, |a, x| a.max(x.abs()));
            assert!((0.4..0.9).contains(&peak), "{name}: {peak}");
            for end in [audio.frames[0], audio.frames[audio.frames.len() - 1]] {
                assert!(end.iter().all(|x| x.abs() < 0.02), "{name}: {end:?}");
            }
        }
    }

    #[test]
    fn subdrop_falls_and_sweep_rises() {
        let (drop, sweep) = (subdrop(), sweep_up());
        assert!(pitch(&drop, 0.0, 0.3) > 2.0 * pitch(&drop, 1.5, 2.5));
        assert!(pitch(&sweep, 3.0, 3.9) > 4.0 * pitch(&sweep, 0.2, 1.0));
    }
}
