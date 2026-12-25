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

/// White noise.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// One blast: two horns almost in tune that start high and settle. Short presses in a row make the usual pattern.
fn airhorn() -> Audio {
    const LONG: f32 = 1.6;
    const HORNS: [f32; 2] = [300.0, 302.7];
    /// Level of each harmonic: the even ones and the second and third octaves make it sound like metal.
    const HARMONICS: [f32; 20] = [
        0.3, 0.8, 0.35, 1.0, 0.7, 0.6, 0.65, 0.9, 0.7, 0.45, 0.42, 0.38, 0.33, 0.3, 0.24, 0.22, 0.2, 0.16, 0.14, 0.12,
    ];
    let mut phases = [0.0f32; 2];
    let mut noise = Noise(0x2545_F491);
    let frames = render(LONG, |t| {
        let bend = 1.0 + 0.24 * (-t / 0.07).exp() + 0.02 * (-t / 0.5).exp();
        let horns: [f32; 2] = std::array::from_fn(|i| {
            // The air shakes the pitch a little.
            phases[i] = (phases[i] + HORNS[i] * bend * (1.0 + 0.02 * noise.next()) / RATE as f32).fract();
            let wave = |(n, level): (usize, &f32)| (TAU * phases[i] * (n + 1) as f32).sin() * level;
            HARMONICS.iter().enumerate().map(wave).sum()
        });
        let air = noise.next() * (0.08 + 1.5 * (-t / 0.03).exp());
        let level = fade(t, LONG, 0.004, 0.06);
        let side = |near: f32, far: f32| ((near + 0.7 * far + air) * 0.2).tanh() * level;
        [side(horns[0], horns[1]), side(horns[1], horns[0])]
    });
    finish(frames, 0.7)
}

/// Dub siren: a whoop that climbs an octave, fast at first, and comes back in echoes.
fn siren() -> Audio {
    const LONG: f32 = 5.0;
    const WHOOP: f32 = 0.95;
    let mut saw = Saw::default();
    let mut frames = render(LONG, |t| {
        let x = saw.next(1_560.0 - 780.0 * (-t / 0.13).exp());
        [x * fade(t, WHOOP, 0.008, 0.04); 2]
    });
    // A short room, or the whoops stop dead.
    echo(&mut frames, 0.09, 0.3);
    echo(&mut frames, 1.0, 0.45);
    finish(frames, 0.6)
}

/// Low tone that falls until it is only felt.
fn subdrop() -> Audio {
    const LONG: f32 = 3.2;
    let mut phase = 0.0f32;
    let frames = render(LONG, |t| {
        phase = (phase + (40.0 + 73.0 * (-t / 0.75).exp()) / RATE as f32).fract();
        // Holds, then lets go.
        let level = (-(t - 2.0).max(0.0) / 0.2).exp() * fade(t, LONG, 0.004, 0.1);
        // Some harmonics, or small speakers play nothing.
        [(TAU * phase).sin().tanh() * level; 2]
    });
    finish(frames, 0.8)
}

/// Noise and a tone that rise in pulses, the tone faster and faster, and then the noise fades under the drop.
fn sweep_up() -> Audio {
    const RISE: f32 = 6.0;
    const LONG: f32 = 8.5;
    const PULSE: f32 = 0.5;
    let mut noise = Noise(0x2545_F491);
    let mut bands: [Band; 2] = Default::default();
    let mut saw = Saw::default();
    let frames = render(LONG, |t| {
        let up = (t / RISE).min(1.0);
        let pulse = 10.0f32.powf(0.55 * ((t / PULSE).fract() - 1.0));
        let level = 10.0f32.powf(-1.7 * (1.0 - up) - (t - RISE).max(0.0)) * pulse;
        let tone = saw.next(110.0 / (1.012 - up)) * 0.3 * fade(t, RISE, 0.05, 0.01);
        let level = level * fade(t, LONG, 0.05, 0.1);
        std::array::from_fn(|side| {
            let hiss = bands[side].run(noise.next(), 500.0 * 3.6f32.powf(up), 1.0);
            (hiss * 2.5 + tone) * level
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
            assert!((1.0..10.0).contains(&audio.seconds()), "{name}");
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
        assert!(pitch(&sweep, 5.0, 5.9) > 2.0 * pitch(&sweep, 0.2, 1.0));
    }
}
