//! Changing the number of frames per second, with a low-pass filter: a sinc
//! function that a Blackman window ends after `HALF` zero crossings on each side.
//! Only integers at run time; programs have no fast floating point.
use crate::Frame;
use alloc::vec::Vec;

const HALF: usize = 16;
/// Entries of `FILTER` from one zero crossing to the next
const STEPS: usize = 256;
/// What the weights of one output frame add up to
const ONE: i64 = 1 << 20;
/// Most different positions between two input frames, which limits the memory for
/// strange rates. The usual ones need up to 640.
const MAX_PHASES: u64 = 1280;

const PI: f64 = core::f64::consts::PI;

/// For any angle that is not huge
pub const fn sin(x: f64) -> f64 {
    let turns = x / (2.0 * PI);
    let x = (turns - (turns + if turns < 0.0 { -0.5 } else { 0.5 }) as i64 as f64) * 2.0 * PI;
    let (mut term, mut sum, mut n) = (x, x, 1.0);
    while n < 13.0 {
        term *= -x * x / ((2.0 * n) * (2.0 * n + 1.0));
        sum += term;
        n += 1.0;
    }
    sum
}

/// One half of it, which is symmetric; the last entry is 0.
static FILTER: [i32; HALF * STEPS + 1] = {
    let mut out = [0; HALF * STEPS + 1];
    out[0] = ONE as i32;
    let mut i = 1;
    while i < HALF * STEPS {
        let x = PI * i as f64 / STEPS as f64;
        let c = sin(x / HALF as f64 + PI / 2.0);
        let window = 0.42 + 0.5 * c + 0.08 * (2.0 * c * c - 1.0);
        out[i] = (sin(x) / x * window * ONE as f64) as i32;
        i += 1;
    }
    out
};

/// `filter` at `n / d` zero crossings from the middle
fn filter(n: u64, d: u64) -> i64 {
    let at = (n * STEPS as u64 * 65536 / d) as usize;
    let (i, rest) = (at >> 16, (at & 0xFFFF) as i64);
    match FILTER.get(i..i + 2) {
        Some(f) => f[0] as i64 + ((f[1] - f[0]) as i64 * rest >> 16),
        None => 0,
    }
}

pub struct Resampler {
    /// After each output frame, go on by `step / phases` input frames.
    step: usize,
    phases: usize,
    /// Input frames for one output frame
    taps: usize,
    /// `taps` for each phase; none if nothing has to change
    weights: Vec<i32>,
    phase: usize,
}

impl Resampler {
    /// None if the rates do not fit together.
    pub fn new(from: u64, to: u64) -> Option<Self> {
        if !(8_000..=192_000).contains(&from) {
            return None;
        }
        let (mut a, mut b) = (from, to);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let (step, phases) = (from / a, to / a);
        if phases > MAX_PHASES {
            return None;
        }
        // With fewer frames in the output, cut off what it cannot contain.
        let widest = step.max(phases);
        let reach = (HALF as u64 * widest).div_ceil(phases);
        let taps = if step == phases { 2 } else { 2 * reach as usize };
        let mut weights = Vec::new();
        if step != phases {
            weights.reserve(phases as usize * taps);
            for phase in 0..phases {
                let first = weights.len();
                for tap in 0..2 * reach {
                    let (at, middle) = (tap * phases, (reach - 1) * phases + phase);
                    weights.push(filter(at.abs_diff(middle), widest) as i32);
                }
                let sum: i64 = weights[first..].iter().map(|&w| w as i64).sum();
                weights[first..].iter_mut().for_each(|w| *w = (*w as i64 * ONE / sum) as i32);
            }
        }
        Some(Self { step: step as usize, phases: phases as usize, taps, weights, phase: 0 })
    }
    /// How many frames before the current one it needs to see
    pub fn history(&self) -> usize {
        self.taps / 2 - 1
    }
    /// How many frames it needs to see for `count` output frames
    pub fn window(&self, count: usize) -> usize {
        (self.phase + count * self.step) / self.phases + self.taps
    }
    /// The next output frame, where input[0] is `history` frames before the
    /// current one. Returns by how many frames to go on.
    pub fn next(&mut self, input: &[Frame]) -> ([i32; 2], usize) {
        let out = if self.weights.is_empty() {
            input[0].map(i32::from)
        } else {
            let weights = &self.weights[self.phase * self.taps..][..self.taps];
            let (mut l, mut r) = (ONE / 2, ONE / 2);
            for (f, &w) in input[..self.taps].iter().zip(weights) {
                l += f[0] as i64 * w as i64;
                r += f[1] as i64 * w as i64;
            }
            [(l >> ONE.ilog2()) as i32, (r >> ONE.ilog2()) as i32]
        };
        self.phase += self.step;
        let on = self.phase / self.phases;
        self.phase %= self.phases;
        (out, on)
    }
    /// What `frames` of the output are in the input
    pub fn input(&self, frames: u64) -> u64 {
        frames * self.step as u64 / self.phases as u64
    }
}
