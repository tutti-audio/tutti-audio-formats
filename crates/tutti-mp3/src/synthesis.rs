//! The filter that joins the subbands.

use alloc::vec;
use alloc::vec::Vec;
use core::f64::consts::PI;

#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;
use crate::header::GRANULE_LEN;
use crate::synthesis_window::WINDOW;
use crate::transform::{SUBBAND_COUNT, SUBBAND_LEN};

/// The number of values that are added to the history for each group of 32 samples.
const STEP_LEN: usize = 64;
/// The number of values that are kept for the next granule.
const HISTORY_LEN: usize = 15 * STEP_LEN;

/// The coefficients of the filter.
#[derive(Debug)]
pub(crate) struct SynthesisFilter {
    window: [[f32; SUBBAND_COUNT]; 16],
    /// The factors of the differences in each step of [`transform`]. The ones of a step that divides
    /// `2 * half` values start at `half - 1`.
    factors: [f32; SUBBAND_COUNT - 1],
}

/// The state of the filter for one channel.
#[derive(Clone, Debug)]
pub(crate) struct SynthesisHistory {
    /// The transformed subbands, starting with the last one.
    values: Vec<f32>,
}

impl SynthesisHistory {
    pub(crate) fn new() -> Self {
        Self {
            values: vec![0.0; HISTORY_LEN + SUBBAND_LEN * STEP_LEN],
        }
    }

    pub(crate) fn clear(&mut self) {
        self.values.fill(0.0);
    }
}

impl SynthesisFilter {
    pub(crate) fn new() -> Self {
        let coefficient = |index: usize| {
            let value = match index {
                0..=256 => WINDOW[index],
                _ if index.is_multiple_of(STEP_LEN) => WINDOW[512 - index],
                _ => -WINDOW[512 - index],
            };
            value as f32 / 65536.0
        };
        Self {
            window: core::array::from_fn(|part| {
                core::array::from_fn(|index| coefficient(part * SUBBAND_COUNT + index))
            }),
            factors: core::array::from_fn(|index| {
                let half = 1 << (index + 1).ilog2();
                let phase = PI * (2 * (index + 1 - half) + 1) as f64 / (4 * half) as f64;
                (0.5 / phase.cos()) as f32
            }),
        }
    }

    /// Converts the samples of the subbands to 32 times as many samples.
    pub(crate) fn synthesize(
        &self,
        subbands: &[[f32; SUBBAND_LEN]; SUBBAND_COUNT],
        history: &mut SynthesisHistory,
        output: &mut [f32; GRANULE_LEN],
    ) {
        let values = &mut history.values;
        values.copy_within(..HISTORY_LEN, SUBBAND_LEN * STEP_LEN);
        let mut spectrum = *subbands;
        transform(
            &mut spectrum,
            &mut [[0.0; SUBBAND_LEN]; SUBBAND_COUNT],
            &self.factors,
        );
        for (time, output) in output
            .as_chunks_mut::<SUBBAND_COUNT>()
            .0
            .iter_mut()
            .enumerate()
        {
            let start = (SUBBAND_LEN - 1 - time) * STEP_LEN;
            let values = &mut values[start..start + 16 * STEP_LEN];
            store(&spectrum, time, &mut values[..STEP_LEN]);
            *output = [0.0; SUBBAND_COUNT];
            for (part, window) in self.window.iter().enumerate() {
                // Each pair of steps contributes the first quarter and the last one.
                let start = part * STEP_LEN + part % 2 * SUBBAND_COUNT;
                let values = &values[start..start + SUBBAND_COUNT];
                for ((output, value), factor) in output.iter_mut().zip(values).zip(window) {
                    *output += value * factor;
                }
            }
        }
    }
}

/// Stores the values of one time step. Half of them follow from the symmetry of the cosines.
fn store(spectrum: &[[f32; SUBBAND_LEN]; SUBBAND_COUNT], time: usize, values: &mut [f32]) {
    let values: &mut [f32; STEP_LEN] = values.try_into().expect("the length is constant");
    for index in 0..16 {
        values[index] = spectrum[16 + index][time];
        values[48 + index] = -spectrum[index][time];
    }
    values[16] = 0.0;
    for index in 17..48 {
        values[index] = -spectrum[48 - index][time];
    }
}

/// Calculates the discrete cosine transform of all time steps at once.
///
/// Each step divides it into two transforms of half the size.
fn transform(values: &mut [[f32; SUBBAND_LEN]], other: &mut [[f32; SUBBAND_LEN]], factors: &[f32]) {
    let len = values.len();
    if len == 1 {
        return;
    }
    let half = len / 2;
    let (sums, differences) = other.split_at_mut(half);
    let (low, high) = values.split_at(half);
    let pairs = low.iter().zip(high.iter().rev());
    let outputs = sums.iter_mut().zip(differences.iter_mut());
    for (((low, high), (sum, difference)), factor) in pairs.zip(outputs).zip(&factors[half - 1..]) {
        for time in 0..SUBBAND_LEN {
            sum[time] = low[time] + high[time];
            difference[time] = (low[time] - high[time]) * factor;
        }
    }
    let (first, second) = values.split_at_mut(half);
    transform(sums, first, factors);
    transform(differences, second, factors);
    for index in 0..half {
        values[2 * index] = sums[index];
        let next = differences.get(index + 1).copied().unwrap_or_default();
        for time in 0..SUBBAND_LEN {
            values[2 * index + 1][time] = differences[index][time] + next[time];
        }
    }
}
