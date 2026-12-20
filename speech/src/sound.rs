//! Sound as the listener's model takes it.
//!
//! That's how loud each of 128 bands of pitch is, every hundredth of a second.
//! The numbers are the model's own (NVIDIA's `NeMo`, 16 kHz): another window,
//! filter or scale is heard as other words.

use std::f64::consts::PI;

/// Samples in a second.
pub const RATE: usize = 16_000;
/// Samples from one frame to the next: a hundredth of a second.
pub const HOP: usize = 160;
/// Bands of pitch.
pub const BANDS: usize = 128;
/// Samples looked at together.
const SPAN: usize = 512;
/// Samples of those that count: 25 ms, in the middle.
const HEARD: usize = 400;
/// How much of the sample before is taken from each, which lifts the high ones.
const LIFT: f64 = 0.97;

/// The filters and tables, made once.
pub struct Bands {
    /// The weight of each step of pitch, for each band.
    filters: Vec<Vec<f64>>,
    /// How much each of the [`HEARD`] samples counts.
    window: Vec<f64>,
    /// The turns the transform uses, as (cos, sin).
    turns: Vec<(f64, f64)>,
}

impl Default for Bands {
    fn default() -> Self {
        let top = to_mel(real(RATE) / 2.0);
        let edges: Vec<f64> = (0..BANDS + 2)
            .map(|i| to_hertz(top * real(i) / real(BANDS + 1)))
            .collect();
        let filters = edges
            .windows(3)
            .map(|edge| match edge {
                [low, peak, high] => (0..=SPAN / 2)
                    .map(|step| {
                        let hertz = real(step) * real(RATE) / real(SPAN);
                        let up = (hertz - low) / (peak - low);
                        let down = (high - hertz) / (high - peak);
                        up.min(down).max(0.0) * 2.0 / (high - low)
                    })
                    .collect(),
                _ => Vec::new(),
            })
            .collect();
        let window = (0..HEARD)
            .map(|i| 0.5f64.mul_add(-(2.0 * PI * real(i) / real(HEARD - 1)).cos(), 0.5))
            .collect();
        let turns = (0..SPAN / 2)
            .map(|i| {
                let turn = -2.0 * PI * real(i) / real(SPAN);
                (turn.cos(), turn.sin())
            })
            .collect();
        Self {
            filters,
            window,
            turns,
        }
    }
}

impl Bands {
    /// How loud each band of `sound` is at each frame, band after band, each
    /// evened out to a mean of 0 and a spread of 1; and how many frames there
    /// are. None of either for less than two frames, which can't be evened out.
    #[must_use]
    pub fn of(&self, sound: &[f32]) -> (Vec<f32>, usize) {
        let frames = sound.len() / HOP;
        if frames < 2 {
            return (Vec::new(), 0);
        }
        let mut before = 0.0;
        let lifted: Vec<f64> = sound
            .iter()
            .map(|sample| {
                let sample = f64::from(*sample);
                let lifted = LIFT.mul_add(-before, sample);
                before = sample;
                lifted
            })
            .collect();
        // Frame after frame, then turned to band after band.
        let loud: Vec<Vec<f64>> = (0..frames)
            .map(|frame| self.frame(&lifted, frame * HOP))
            .collect();
        let bands = (0..BANDS)
            .flat_map(|band| {
                even(
                    loud.iter()
                        .filter_map(move |frame| frame.get(band))
                        .copied(),
                )
            })
            .collect();
        (bands, frames)
    }

    /// The bands of the frame whose middle is at `middle` in `lifted`.
    fn frame(&self, lifted: &[f64], middle: usize) -> Vec<f64> {
        let mut line: Vec<(f64, f64)> = vec![(0.0, 0.0); SPAN];
        let first = (SPAN - HEARD) / 2;
        for (i, (slot, weight)) in line.iter_mut().skip(first).zip(&self.window).enumerate() {
            // Before the start and after the end is silence.
            let sample = (middle + i)
                .checked_sub(HEARD / 2)
                .and_then(|at| lifted.get(at));
            slot.0 = sample.map_or(0.0, |sample| sample * weight);
        }
        let pitches = transform(&line, &self.turns);
        self.filters
            .iter()
            .map(|filter| {
                let sum: f64 = filter
                    .iter()
                    .zip(&pitches)
                    .map(|(weight, (a, b))| weight * a.mul_add(*a, b * b))
                    .sum();
                (sum + 2f64.powi(-24)).ln()
            })
            .collect()
    }
}

/// `values` with their mean taken away, over their spread.
fn even(values: impl Iterator<Item = f64> + Clone) -> impl Iterator<Item = f32> {
    let count = real(values.clone().count());
    let mean = values.clone().sum::<f64>() / count;
    let spread = values
        .clone()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / (count - 1.0);
    let spread = spread.sqrt() + 1e-5;
    values.map(move |value| narrow((value - mean) / spread))
}

/// The discrete Fourier transform of `line`, whose length is a power of two
/// and twice the number of `turns`, or a power of two less.
fn transform(line: &[(f64, f64)], turns: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if line.len() < 2 {
        return line.to_vec();
    }
    let half =
        |from: usize| -> Vec<(f64, f64)> { line.iter().skip(from).step_by(2).copied().collect() };
    let (even, odd) = (transform(&half(0), turns), transform(&half(1), turns));
    // A line half as long turns twice as far at each step.
    let step = turns.len() * 2 / line.len();
    let turned: Vec<(f64, f64)> = odd
        .iter()
        .zip(turns.iter().step_by(step.max(1)))
        .map(|((a, b), (cos, sin))| (a.mul_add(*cos, -(b * sin)), a.mul_add(*sin, b * cos)))
        .collect();
    let pair = || even.iter().zip(&turned);
    pair()
        .map(|(one, two)| (one.0 + two.0, one.1 + two.1))
        .chain(pair().map(|(one, two)| (one.0 - two.0, one.1 - two.1)))
        .collect()
}

/// `hertz` on the mel scale as Slaney drew it: even below 1000 Hz, and by
/// ratio above.
fn to_mel(hertz: f64) -> f64 {
    if hertz < 1000.0 {
        hertz * 3.0 / 200.0
    } else {
        (hertz / 1000.0).ln().mul_add(27.0 / 6.4f64.ln(), 15.0)
    }
}

/// The other way round from [`to_mel`].
fn to_hertz(mel: f64) -> f64 {
    if mel < 15.0 {
        mel * 200.0 / 3.0
    } else {
        1000.0 * ((mel - 15.0) * 6.4f64.ln() / 27.0).exp()
    }
}

/// A count as a number to reckon with. Every one here is far below what it
/// holds.
fn real(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

/// To the model's own precision.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "std has no other way from f64 to f32, and rounding is what's wanted"
)]
const fn narrow(value: f64) -> f32 {
    value as f32
}

/// The sound in `bytes`: 16-bit samples, the lowest byte first. None if they
/// end in half a sample.
#[must_use]
pub fn from_bytes(bytes: &[u8]) -> Option<Vec<f32>> {
    let (samples, left) = bytes.as_chunks::<2>();
    left.is_empty().then(|| {
        samples
            .iter()
            .map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32768.0)
            .collect()
    })
}

/// `sound` as [`from_bytes`] takes it. What's louder than can be is as loud as
/// can be.
#[must_use]
pub fn to_bytes(sound: &[f32]) -> Vec<u8> {
    sound
        .iter()
        .flat_map(|sample| whole(sample * 32768.0).to_le_bytes())
        .collect()
}

/// To the nearest whole number there is one for.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "std has no other way from f32 to i16; this one stops at both ends"
)]
const fn whole(value: f32) -> i16 {
    value.round() as i16
}

/// Where to cut `sound`, which is longer than `most` samples: in the middle of
/// its quietest fifth of a second in the last third before `most`, so a word
/// isn't cut in two if there's any pause to cut at.
#[must_use]
pub fn pause_before(sound: &[f32], most: usize) -> usize {
    const QUIET: usize = RATE / 5;
    let from = most - most / 3;
    let Some(last) = sound.get(from..most) else {
        return most.min(sound.len());
    };
    let loudness = |piece: &[f32]| piece.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
    last.windows(QUIET)
        .step_by(HOP)
        .enumerate()
        .min_by(|(_, one), (_, two)| loudness(one).total_cmp(&loudness(two)))
        .map_or(most, |(at, _)| from + at * HOP + QUIET / 2)
}

#[cfg(test)]
#[path = "sound_tests.rs"]
mod tests;
