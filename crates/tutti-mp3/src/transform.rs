//! The transform of a granule from frequencies to samples in 32 subbands.

use core::f64::consts::PI;

#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;
use crate::header::GRANULE_LEN;
use crate::side_info::BlockType;

/// The number of subbands.
pub(crate) const SUBBAND_COUNT: usize = 32;
/// The number of samples of each subband in a granule.
pub(crate) const SUBBAND_LEN: usize = 18;

/// The factors that reduce the aliasing between adjacent subbands.
pub(crate) const ALIASING: [f64; 8] = [
    -0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037,
];

/// The inverse transform, whose blocks overlap by half.
#[derive(Debug)]
pub(crate) struct Transform {
    /// The factors for each pair of values next to a border between subbands.
    aliasing: [[f32; 2]; 8],
    /// The windows of long blocks, by [`BlockType`]. The one of `Short` is not used.
    long_windows: [[f32; 36]; 4],
    short_window: [f32; 12],
    /// The values for each frequency at the first 9 samples of both halves of a long block.
    long_cosines: [[f32; 18]; 18],
    /// The values for each frequency at the first 3 samples of both halves of a short block.
    short_cosines: [[f32; 6]; 6],
}

impl Transform {
    pub(crate) fn new() -> Self {
        let long_windows = [
            BlockType::Long,
            BlockType::Start,
            BlockType::Short,
            BlockType::Stop,
        ]
        .map(|block_type| core::array::from_fn(|index| long_window(block_type, index) as f32));
        Self {
            aliasing: ALIASING.map(|factor| {
                let scale = (1.0 + factor * factor).sqrt();
                [(1.0 / scale) as f32, (factor / scale) as f32]
            }),
            long_windows,
            short_window: core::array::from_fn(|index| sine_window(index, 12) as f32),
            long_cosines: cosines(),
            short_cosines: cosines(),
        }
    }

    /// Converts `spectrum` to the samples of each subband.
    ///
    /// The first `normal_len` frequencies have the window of a normal long block, and values from
    /// `used_len` are zero. `overlap` contains the second halves of the previous blocks.
    pub(crate) fn invert(
        &self,
        spectrum: &mut [f32; GRANULE_LEN],
        used_len: usize,
        block_type: BlockType,
        normal_len: usize,
        overlap: &mut [[f32; SUBBAND_LEN]; SUBBAND_COUNT],
        output: &mut [[f32; SUBBAND_LEN]; SUBBAND_COUNT],
    ) {
        let normal_count = normal_len / SUBBAND_LEN;
        let long_count = match block_type {
            BlockType::Short => normal_count,
            _ => SUBBAND_COUNT,
        };
        let subbands = spectrum.as_chunks_mut::<SUBBAND_LEN>().0;
        // Reducing the aliasing also changes the subband after the last one with values.
        let used_count = (used_len.div_ceil(SUBBAND_LEN) + 1).min(SUBBAND_COUNT);
        for upper in 1..long_count.min(used_count) {
            let [lower, upper] = subbands
                .get_disjoint_mut([upper - 1, upper])
                .expect("the subbands are different and exist");
            for (index, [cosine, sine]) in self.aliasing.iter().enumerate() {
                let (low, high) = (lower[17 - index], upper[index]);
                lower[17 - index] = low * cosine - high * sine;
                upper[index] = high * cosine + low * sine;
            }
        }

        for (index, (input, (overlap, output))) in subbands
            .iter()
            .zip(overlap.iter_mut().zip(output))
            .enumerate()
        {
            if index >= used_count {
                *output = core::mem::replace(overlap, [0.0; SUBBAND_LEN]);
            } else if index < long_count {
                let window = if index < normal_count {
                    BlockType::Long
                } else {
                    block_type
                };
                self.invert_long(input, &self.long_windows[window as usize], overlap, output);
            } else {
                self.invert_short(input, overlap, output);
            }
            if index % 2 == 1 {
                // The frequencies of these subbands are in descending order.
                for sample in output.iter_mut().skip(1).step_by(2) {
                    *sample = -*sample;
                }
            }
        }
    }

    fn invert_long(
        &self,
        input: &[f32; SUBBAND_LEN],
        window: &[f32; 36],
        overlap: &mut [f32; SUBBAND_LEN],
        output: &mut [f32; SUBBAND_LEN],
    ) {
        let block = transform(input.iter(), &self.long_cosines);
        for index in 0..9 {
            let (first, second) = (block[index], block[9 + index]);
            output[index] = overlap[index] + first * window[index];
            output[17 - index] = overlap[17 - index] - first * window[17 - index];
            overlap[index] = second * window[18 + index];
            overlap[17 - index] = second * window[35 - index];
        }
    }

    fn invert_short(
        &self,
        input: &[f32; SUBBAND_LEN],
        overlap: &mut [f32; SUBBAND_LEN],
        output: &mut [f32; SUBBAND_LEN],
    ) {
        let mut samples = [0.0; 36];
        samples[..SUBBAND_LEN].copy_from_slice(overlap);
        for window in 0..3 {
            let block = transform(input.iter().skip(window).step_by(3), &self.short_cosines);
            let samples = &mut samples[6 + 6 * window..][..12];
            for index in 0..3 {
                let (first, second) = (block[index], block[3 + index]);
                samples[index] += first * self.short_window[index];
                samples[5 - index] -= first * self.short_window[5 - index];
                samples[6 + index] += second * self.short_window[6 + index];
                samples[11 - index] += second * self.short_window[11 - index];
            }
        }
        output.copy_from_slice(&samples[..SUBBAND_LEN]);
        overlap.copy_from_slice(&samples[SUBBAND_LEN..]);
    }
}

/// Returns the value of the window of a block of `len` samples.
fn sine_window(index: usize, len: usize) -> f64 {
    (PI / len as f64 * (index as f64 + 0.5)).sin()
}

/// Returns the value of the window of a long block, or zero for `BlockType::Short`.
pub(crate) fn long_window(block_type: BlockType, index: usize) -> f64 {
    match (block_type, index) {
        (BlockType::Long, _) => sine_window(index, 36),
        (BlockType::Start, 0..18) => sine_window(index, 36),
        (BlockType::Start, 18..24) => 1.0,
        (BlockType::Start, 24..30) => sine_window(index - 18, 12),
        (BlockType::Stop, _) => long_window(BlockType::Start, 35 - index),
        (BlockType::Start | BlockType::Short, _) => 0.0,
    }
}

/// Returns the values of the cosines of the transform for each frequency.
///
/// Only the first quarter of the block and the third one are necessary: the second one is the
/// first one in reverse and negated, and the fourth one is the third one in reverse.
fn cosines<const LEN: usize>() -> [[f32; LEN]; LEN] {
    core::array::from_fn(|frequency| {
        core::array::from_fn(|index| {
            let sample = if index < LEN / 2 {
                index
            } else {
                index + LEN / 2
            };
            let phase = (2 * sample + 1 + LEN) * (2 * frequency + 1);
            (PI / (4 * LEN) as f64 * (phase % (8 * LEN)) as f64).cos() as f32
        })
    })
}

fn transform<'a, const LEN: usize>(
    input: impl Iterator<Item = &'a f32>,
    cosines: &[[f32; LEN]; LEN],
) -> [f32; LEN] {
    let mut output = [0.0; LEN];
    for (value, cosines) in input.zip(cosines) {
        for (output, cosine) in output.iter_mut().zip(cosines) {
            *output += value * cosine;
        }
    }
    output
}
