//! Filters and effects of the audio thread. Everything is allocated up front.

use std::f32::consts::{FRAC_1_SQRT_2, PI, TAU};

pub type Frame = [f32; 2];

pub fn add(a: Frame, b: Frame) -> Frame {
    [a[0] + b[0], a[1] + b[1]]
}

pub fn scale(a: Frame, gain: f32) -> Frame {
    [a[0] * gain, a[1] * gain]
}

/// Value that glides to its target, so knobs do not click.
#[derive(Clone, Copy)]
pub struct Smooth {
    value: f32,
    pub target: f32,
    step: f32,
}

impl Smooth {
    pub fn new(value: f32, ms: f32, rate: f32) -> Self {
        Self {
            value,
            target: value,
            step: 1.0 - (-1000.0 / (ms * rate)).exp(),
        }
    }

    pub fn next(&mut self) -> f32 {
        self.value += (self.target - self.value) * self.step;
        // Lands on the target: a killed band must be silent.
        if (self.target - self.value).abs() < 1e-5 {
            self.value = self.target;
        }
        self.value
    }

    pub fn value(&self) -> f32 {
        self.value
    }
}

#[derive(Clone, Copy, Default)]
struct Coeffs {
    b: [f32; 3],
    a: [f32; 2],
}

/// Stereo biquad (RBJ cookbook), transposed direct form II.
#[derive(Clone, Copy, Default)]
struct Biquad {
    c: Coeffs,
    z: [[f32; 2]; 2],
}

enum Shape {
    Low,
    High,
}

impl Biquad {
    fn new(shape: Shape, freq: f32, rate: f32) -> Self {
        let w = TAU * freq / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * FRAC_1_SQRT_2);
        let b = match shape {
            Shape::Low => [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0],
            Shape::High => [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0],
        };
        let a0 = 1.0 + alpha;
        Self {
            c: Coeffs {
                b: b.map(|v| v / a0),
                a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            },
            z: [[0.0; 2]; 2],
        }
    }

    fn run(&mut self, x: Frame) -> Frame {
        let Coeffs { b, a } = self.c;
        std::array::from_fn(|ch| {
            let z = &mut self.z[ch];
            let y = b[0] * x[ch] + z[0];
            z[0] = b[1] * x[ch] - a[0] * y + z[1];
            z[1] = b[2] * x[ch] - a[1] * y;
            y
        })
    }
}

const SPLIT: f32 = 250.0;

/// Two band isolator with a Linkwitz-Riley crossover, like the LOW and HIGH knobs of the board:
/// flat at unity gain, silent at zero.
pub struct Eq {
    low: [Biquad; 2],
    high: [Biquad; 2],
    pub gains: [Smooth; 2],
}

impl Eq {
    pub fn new(rate: f32) -> Self {
        Self {
            low: [Biquad::new(Shape::Low, SPLIT, rate); 2],
            high: [Biquad::new(Shape::High, SPLIT, rate); 2],
            gains: [Smooth::new(1.0, 5.0, rate); 2],
        }
    }

    pub fn run(&mut self, x: Frame) -> Frame {
        fn twice(f: &mut [Biquad; 2], x: Frame) -> Frame {
            let y = f[0].run(x);
            f[1].run(y)
        }
        let low = twice(&mut self.low, x);
        let high = twice(&mut self.high, x);
        let [l, h] = &mut self.gains;
        add(scale(low, l.next()), scale(high, h.next()))
    }
}

/// One knob filter: low pass to the left, high pass to the right, off in the center.
pub struct Filter {
    rate: f32,
    pub knob: Smooth,
    /// Where the knob was for `g` and `amount`: they are slow to work out.
    tuned: f32,
    g: f32,
    amount: f32,
    s: [[f32; 2]; 2],
}

/// Travel around the center where the filter stays off.
const FILTER_DEAD: f32 = 0.03;

impl Filter {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            knob: Smooth::new(0.0, 15.0, rate),
            tuned: f32::NAN,
            g: 0.0,
            amount: 0.0,
            s: [[0.0; 2]; 2],
        }
    }

    pub fn run(&mut self, x: Frame) -> Frame {
        let knob = self.knob.next();
        if knob != self.tuned {
            self.tuned = knob;
            self.amount = ((knob.abs() - FILTER_DEAD) / (1.0 - FILTER_DEAD)).max(0.0);
            let freq = if knob < 0.0 {
                20_000.0 * (80.0f32 / 20_000.0).powf(self.amount)
            } else {
                20.0 * (8_000.0f32 / 20.0).powf(self.amount)
            };
            self.g = (PI * (freq / self.rate).min(0.49)).tan();
        }
        // Topology preserving state variable filter: stable while the knob moves.
        let (g, amount) = (self.g, self.amount);
        let k = 1.2;
        let a1 = 1.0 / (1.0 + g * (g + k));
        // Fades in just out of the center, so entering the filter does not click.
        let wet = (amount * 20.0).min(1.0);
        std::array::from_fn(|ch| {
            let s = &mut self.s[ch];
            let v3 = x[ch] - s[1];
            let v1 = a1 * s[0] + a1 * g * v3;
            let v2 = s[1] + g * v1;
            s[0] = 2.0 * v1 - s[0];
            s[1] = 2.0 * v2 - s[1];
            let y = if knob < 0.0 { v2 } else { x[ch] - k * v1 - v2 };
            x[ch] + (y - x[ch]) * wet
        })
    }
}

/// Feedback below this is dropped: denormal numbers are very slow on some CPUs.
fn flush(x: f32) -> f32 {
    if x.abs() < 1e-15 { 0.0 } else { x }
}

/// -120 dB.
pub const SILENT: f32 = 1e-6;

pub const FX: usize = 3;
pub const FX_NAMES: [&str; FX] = ["Echo", "Reverb", "Crush"];
/// How much of each effect, from 0 to 1, until the user changes it.
pub const FX_AMOUNT: f32 = 0.5;
/// Beats between two repeats of the echo.
pub const ECHO_BEATS: f64 = 0.5;

/// Longest echo: one beat at 40 BPM.
const ECHO_SECONDS: f32 = 1.5;
/// Freeverb delays at 44.1 kHz.
const COMBS: [usize; 4] = [1116, 1277, 1422, 1557];
const ALLPASSES: [usize; 2] = [556, 225];
const SPREAD: usize = 23;

struct Line {
    buf: Vec<f32>,
    at: usize,
    damp: f32,
}

impl Line {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            at: 0,
            damp: 0.0,
        }
    }

    fn push(&mut self, x: f32) {
        self.buf[self.at] = flush(x);
        self.at += 1;
        if self.at == self.buf.len() {
            self.at = 0;
        }
    }

    fn comb(&mut self, x: f32) -> f32 {
        let y = self.buf[self.at];
        self.damp = flush(y * 0.8 + self.damp * 0.2);
        self.push(x + self.damp * 0.84);
        y
    }

    fn allpass(&mut self, x: f32) -> f32 {
        let y = self.buf[self.at];
        self.push(x + y * 0.5);
        y - x
    }
}

/// Echo, reverb and bitcrusher. The tails of the echo and the reverb ring out after they are turned off, and after the
/// fader is closed: they come after it.
pub struct Fx {
    rate: f32,
    on: [Smooth; FX],
    amount: [Smooth; FX],
    pub echo_beats: f64,
    echo: Vec<Frame>,
    echo_at: usize,
    combs: [[Line; 4]; 2],
    allpasses: [[Line; 2]; 2],
    held: Frame,
    hold: u32,
    /// Frames since something was heard.
    quiet: usize,
}

impl Fx {
    pub fn new(rate: f32) -> Self {
        let line = |len: usize, ch: usize| Line::new(((len + ch * SPREAD) as f32 * rate / 44_100.0) as usize);
        let len = (ECHO_SECONDS * rate) as usize;
        Self {
            rate,
            on: [Smooth::new(0.0, 10.0, rate); FX],
            amount: [Smooth::new(FX_AMOUNT, 10.0, rate); FX],
            echo_beats: ECHO_BEATS,
            quiet: len,
            echo: vec![[0.0; 2]; len],
            echo_at: 0,
            combs: std::array::from_fn(|ch| COMBS.map(|len| line(len, ch))),
            allpasses: std::array::from_fn(|ch| ALLPASSES.map(|len| line(len, ch))),
            held: [0.0; 2],
            hold: 0,
        }
    }

    pub fn set(&mut self, slot: usize, on: bool) {
        self.on[slot].target = f32::from(u8::from(on));
    }

    pub fn set_amount(&mut self, slot: usize, amount: f32) {
        self.amount[slot].target = amount.clamp(0.0, 1.0);
    }

    pub fn amount(&self, slot: usize) -> f32 {
        self.amount[slot].target
    }

    /// The bitcrusher. It has no tail and its steps depend on the volume: it goes before the fader.
    pub fn crush(&mut self, x: Frame) -> Frame {
        let on = self.on[2].next();
        if on == 0.0 {
            return x;
        }
        let amount = self.amount[2].next();
        if self.hold == 0 {
            // From 8 bits to 4, and from 12 kHz to 3 kHz.
            let steps = (7.0 - 4.0 * amount).exp2();
            self.held = x.map(|v| (v * steps).round() / steps);
            self.hold = (self.rate / (12_000.0 * (-2.0 * amount).exp2())).max(1.0) as u32;
        }
        self.hold -= 1;
        std::array::from_fn(|ch| x[ch] + (self.held[ch] - x[ch]) * on)
    }

    /// Echo and reverb. `beat` is the length of a beat in seconds as it sounds now.
    pub fn run(&mut self, x: Frame, beat: f32) -> Frame {
        let [echo, reverb, _] = &mut self.on;
        let (echo, reverb) = (echo.next(), reverb.next());

        let len = self.echo.len();
        let idle = (echo == 0.0 && reverb == 0.0) || x == [0.0; 2];
        // Once the tails are gone there is nothing to do.
        if idle && self.quiet >= len {
            return x;
        }
        let [repeats, room, _] = &mut self.amount;
        let (repeats, room) = (repeats.next(), room.next());
        let delay = ((beat * self.echo_beats as f32 * self.rate) as usize).clamp(1, len - 1);
        let wet = self.echo[(self.echo_at + len - delay) % len];
        let fed = add(scale(x, echo), scale(wet, 0.3 + 0.6 * repeats));
        self.echo[self.echo_at] = fed.map(flush);
        self.echo_at = (self.echo_at + 1) % len;
        let mut y = add(x, scale(wet, 1.2 * repeats));

        let send = (y[0] + y[1]) * reverb * 0.12 * room;
        for (ch, out) in y.iter_mut().enumerate() {
            let mut tail = 0.0;
            for comb in &mut self.combs[ch] {
                tail += comb.comb(send);
            }
            for allpass in &mut self.allpasses[ch] {
                tail = allpass.allpass(tail);
            }
            *out += tail;
        }
        let heard = !idle || (0..2).any(|ch| (y[ch] - x[ch]).abs() > SILENT);
        self.quiet = if heard { 0 } else { self.quiet + 1 };
        y
    }
}

/// Keeps the output under full scale: instant attack, slow release.
pub struct Limiter {
    gain: f32,
    release: f32,
}

impl Limiter {
    pub fn new(rate: f32) -> Self {
        Self {
            gain: 1.0,
            release: 1.0 - (-1.0 / (0.15 * rate)).exp(),
        }
    }

    pub fn run(&mut self, x: Frame) -> Frame {
        const CEILING: f32 = 0.98;
        self.gain += (1.0 - self.gain) * self.release;
        let peak = x[0].abs().max(x[1].abs());
        if peak * self.gain > CEILING {
            self.gain = CEILING / peak;
        }
        scale(x, self.gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 44_100.0;

    fn level(freq: f32, mut f: impl FnMut(Frame) -> Frame) -> f32 {
        let mut peak = 0.0f32;
        for i in 0..44_100 {
            let x = (TAU * freq * i as f32 / RATE).sin() * 0.5;
            let y = f([x, x]);
            if i > 22_050 {
                peak = peak.max(y[0].abs());
            }
        }
        peak / 0.5
    }

    #[test]
    fn effects_rest_after_their_tail() {
        let mut fx = Fx::new(RATE);
        for slot in 0..2 {
            fx.set(slot, true);
        }
        for _ in 0..22_050 {
            fx.run([0.5; 2], 0.5);
        }
        for slot in 0..2 {
            fx.set(slot, false);
        }
        assert!((0..22_050).any(|_| fx.run([0.0; 2], 0.5)[0].abs() > 0.1));
        for _ in 0..20 * 44_100 {
            fx.run([0.0; 2], 0.5);
        }
        assert!(fx.quiet >= fx.echo.len());
        assert_eq!(fx.run([0.3; 2], 0.5), [0.3; 2]);
        // They wake up with the first sound.
        fx.set(0, true);
        assert!((0..44_100).any(|i| (fx.run([if i < 9000 { 0.5 } else { 0.0 }; 2], 0.5)[0]).abs() > 0.1 && i > 11_000));
    }

    #[test]
    fn amounts_change_the_effects() {
        // Loudest repeat after one hit, and when it comes.
        let echo = |amount: f32, beats: f64| {
            let mut fx = Fx::new(RATE);
            fx.set(0, true);
            fx.set_amount(0, amount);
            fx.echo_beats = beats;
            (0..8820).for_each(|_| _ = fx.run([1e-5; 2], 0.5));
            fx.run([1.0; 2], 0.5);
            let tail = (1..44_100).map(|i| (i, fx.run([0.0; 2], 0.5)[0]));
            tail.max_by(|a, b| a.1.total_cmp(&b.1)).unwrap()
        };
        assert_eq!([echo(0.5, 0.25).0, echo(0.5, 0.75).0], [5512, 16_537]);
        assert!(echo(0.0, 0.5).1 < 0.01 && (echo(1.0, 0.5).1 - 1.2).abs() < 0.01);
        let steps = |amount: f32| {
            let mut fx = Fx::new(RATE);
            fx.set(2, true);
            fx.set_amount(2, amount);
            let mut seen = std::collections::HashSet::new();
            for i in 0..88_200 {
                let y = fx.crush([(i as f32 * 0.01).sin(); 2])[0];
                if i > 44_100 {
                    seen.insert((y * 1000.0).round() as i32);
                }
            }
            seen.len()
        };
        assert!(steps(1.0) < 20 && steps(0.0) > 100);
    }

    #[test]
    fn eq_is_flat_at_unity() {
        for freq in [60.0, 250.0, 1000.0, 2500.0, 10_000.0] {
            let mut eq = Eq::new(RATE);
            let g = level(freq, |x| eq.run(x));
            assert!((g - 1.0).abs() < 0.03, "{freq} Hz: {g}");
        }
    }

    #[test]
    fn eq_kills_only_its_band() {
        let mut eq = Eq::new(RATE);
        eq.gains[0].target = 0.0;
        assert!(level(50.0, |x| eq.run(x)) < 0.01);
        assert!((level(8000.0, |x| eq.run(x)) - 1.0).abs() < 0.03);
    }

    #[test]
    fn filter_sweeps_both_ways() {
        let run = |knob: f32, freq: f32| {
            let mut f = Filter::new(RATE);
            f.knob.target = knob;
            level(freq, |x| f.run(x))
        };
        assert!((run(0.0, 1000.0) - 1.0).abs() < 1e-3);
        assert!(run(-0.8, 8000.0) < 0.05);
        assert!(run(-0.5, 60.0) > 0.9);
        assert!(run(0.8, 60.0) < 0.05);
        assert!(run(0.5, 8000.0) > 0.9);
    }

    #[test]
    fn echo_repeats_and_rings_out() {
        let mut fx = Fx::new(RATE);
        fx.set(0, true);
        for _ in 0..4410 {
            fx.run([0.0; 2], 0.5);
        }
        fx.run([1.0; 2], 0.5);
        fx.set(0, false);
        let tail: Vec<f32> = (0..22_050).map(|_| fx.run([0.0; 2], 0.5)[0]).collect();
        let loudest = tail.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        assert_eq!(loudest, 11_024);
    }

    #[test]
    fn limiter_holds_the_ceiling() {
        let mut l = Limiter::new(RATE);
        assert!(level(100.0, |x| l.run(scale(x, 8.0))) * 0.5 <= 0.981);
        let mut l = Limiter::new(RATE);
        assert!((level(100.0, |x| l.run(x)) - 1.0).abs() < 1e-3);
    }
}
