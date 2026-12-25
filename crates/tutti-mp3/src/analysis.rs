//! The conversion of samples to frequencies, which is the opposite of the synthesis filter and the
//! transform of the decoder.

use core::f64::consts::PI;

#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;
use crate::header::GRANULE_LEN;
use crate::side_info::BlockType;
use crate::synthesis_window::WINDOW;
use crate::transform::{ALIASING, SUBBAND_COUNT, SUBBAND_LEN, long_window};

/// The number of samples that affect one sample of each subband.
pub(crate) const FILTER_LEN: usize = 512;

/// The samples of each subband in a granule.
pub(crate) type Subbands = [[f32; SUBBAND_LEN]; SUBBAND_COUNT];

/// The filter that divides a signal into subbands, and the transform of their samples.
#[derive(Debug)]
pub(crate) struct Analysis {
    window: [f32; FILTER_LEN],
    /// The factors of each folded value for the subbands.
    subband_cosines: [[f32; SUBBAND_COUNT]; SUBBAND_COUNT],
    aliasing: [[f32; 2]; 8],
    /// The windows of long blocks, by [`BlockType`]. The one of `Short` is not used.
    long_windows: [[f32; 36]; 4],
    short_window: [f32; 12],
    /// The factors of each sample for the frequencies.
    long_cosines: [[f32; 18]; 36],
    short_cosines: [[f32; 6]; 12],
}

impl Analysis {
    pub(crate) fn new() -> Self {
        let window = |index: usize| {
            let value = match index {
                0..=256 => WINDOW[index],
                _ if index.is_multiple_of(64) => WINDOW[512 - index],
                _ => -WINDOW[512 - index],
            };
            // The one of the synthesis is 32 times as large.
            value as f32 / 65536.0 / 32.0
        };
        Self {
            window: core::array::from_fn(window),
            subband_cosines: core::array::from_fn(|index| {
                core::array::from_fn(|subband| {
                    let phase = (2 * subband + 1) * index % 128;
                    (PI / 64.0 * phase as f64).cos() as f32
                })
            }),
            aliasing: ALIASING.map(|factor| {
                let scale = (1.0 + factor * factor).sqrt();
                [(1.0 / scale) as f32, (factor / scale) as f32]
            }),
            long_windows: [
                BlockType::Long,
                BlockType::Start,
                BlockType::Short,
                BlockType::Stop,
            ]
            .map(|block_type| core::array::from_fn(|index| long_window(block_type, index) as f32)),
            short_window: core::array::from_fn(|index| {
                (PI / 12.0 * (index as f64 + 0.5)).sin() as f32
            }),
            long_cosines: cosines(),
            short_cosines: cosines(),
        }
    }

    /// Calculates the next 18 samples of each subband.
    ///
    /// `samples` contains the 576 new samples and the 480 before them.
    pub(crate) fn split(&self, samples: &[f32]) -> Subbands {
        let mut subbands = [[0.0; SUBBAND_LEN]; SUBBAND_COUNT];
        for time in 0..SUBBAND_LEN {
            let samples = &samples[time * SUBBAND_COUNT..][..FILTER_LEN];
            // The window starts with the last sample.
            let mut sums = [0.0; 64];
            let parts = samples.as_rchunks::<64>().1.iter().rev();
            for (samples, window) in parts.zip(self.window.as_chunks::<64>().0) {
                for index in 0..64 {
                    sums[index] += samples[63 - index] * window[index];
                }
            }
            // Because of the symmetry of the cosines, half of the values are sufficient.
            let mut output = [sums[16]; SUBBAND_COUNT];
            for (index, cosines) in self.subband_cosines.iter().enumerate().skip(1) {
                let value = if index <= 16 {
                    sums[16 + index] + sums[16 - index]
                } else {
                    sums[16 + index] - sums[80 - index]
                };
                for (output, cosine) in output.iter_mut().zip(cosines) {
                    *output += value * cosine;
                }
            }
            for (subband, value) in subbands.iter_mut().zip(output) {
                subband[time] = value;
            }
        }
        // The frequencies of these subbands are in descending order.
        for subband in subbands.iter_mut().skip(1).step_by(2) {
            for sample in subband.iter_mut().skip(1).step_by(2) {
                *sample = -*sample;
            }
        }
        subbands
    }

    /// Transforms a block, which consists of two granules, to a spectrum.
    ///
    /// The three spectra of short windows are interleaved.
    pub(crate) fn transform(
        &self,
        previous: &Subbands,
        current: &Subbands,
        block_type: BlockType,
    ) -> [f32; GRANULE_LEN] {
        let mut spectrum = [0.0; GRANULE_LEN];
        let outputs = spectrum.as_chunks_mut::<SUBBAND_LEN>().0;
        for ((previous, current), output) in previous.iter().zip(current).zip(outputs.iter_mut()) {
            let mut block = [0.0; 36];
            block[..18].copy_from_slice(previous);
            block[18..].copy_from_slice(current);
            if block_type == BlockType::Short {
                for window in 0..3 {
                    let samples = &block[6 + 6 * window..][..12];
                    let values = transform(samples, &self.short_window, &self.short_cosines);
                    for (output, value) in output[window..].iter_mut().step_by(3).zip(values) {
                        *output = value;
                    }
                }
            } else {
                let window = &self.long_windows[block_type as usize];
                *output = transform(&block, window, &self.long_cosines);
            }
        }
        if block_type != BlockType::Short {
            for upper in 1..SUBBAND_COUNT {
                let [lower, upper] = outputs
                    .get_disjoint_mut([upper - 1, upper])
                    .expect("the subbands are different and exist");
                for (index, [cosine, sine]) in self.aliasing.iter().enumerate() {
                    let (low, high) = (lower[17 - index], upper[index]);
                    lower[17 - index] = low * cosine + high * sine;
                    upper[index] = high * cosine - low * sine;
                }
            }
        }
        spectrum
    }
}

/// Returns the factors of the transform for each sample of a block and each frequency.
fn cosines<const LEN: usize, const FREQUENCIES: usize>() -> [[f32; FREQUENCIES]; LEN] {
    core::array::from_fn(|index| {
        core::array::from_fn(|frequency| {
            let phase = (2 * index + 1 + FREQUENCIES) * (2 * frequency + 1) % (4 * LEN);
            let scale = 2.0 / FREQUENCIES as f64;
            (scale * (PI / (2 * LEN) as f64 * phase as f64).cos()) as f32
        })
    })
}

fn transform<const LEN: usize, const FREQUENCIES: usize>(
    samples: &[f32],
    window: &[f32; LEN],
    cosines: &[[f32; FREQUENCIES]; LEN],
) -> [f32; FREQUENCIES] {
    let mut output = [0.0; FREQUENCIES];
    for ((sample, window), cosines) in samples.iter().zip(window).zip(cosines) {
        let value = sample * window;
        for (output, cosine) in output.iter_mut().zip(cosines) {
            *output += value * cosine;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::synthesis::{SynthesisFilter, SynthesisHistory};
    use crate::transform::Transform;

    /// The decoder returns the samples that were analyzed, with the delay of both filters.
    #[test]
    fn synthesis_is_the_opposite() {
        const GRANULES: usize = 8;
        let block_types = [
            BlockType::Long,
            BlockType::Start,
            BlockType::Short,
            BlockType::Short,
            BlockType::Stop,
            BlockType::Long,
            BlockType::Long,
            BlockType::Long,
        ];
        let mut samples = vec![0.0f32; 480];
        samples.extend((0..GRANULES * GRANULE_LEN).map(|index| {
            let index = index as f32;
            0.3 * (index * 0.05).sin() + 0.2 * (index * 0.71).sin() + 0.1 * (index * 2.3).cos()
        }));
        let (analysis, transform) = (Analysis::new(), Transform::new());
        let (filter, mut history) = (SynthesisFilter::new(), SynthesisHistory::new());
        let mut overlap = [[0.0; SUBBAND_LEN]; SUBBAND_COUNT];
        let mut previous = [[0.0; SUBBAND_LEN]; SUBBAND_COUNT];
        let mut decoded = Vec::new();
        for (index, block_type) in block_types.into_iter().enumerate() {
            let current = analysis.split(&samples[index * GRANULE_LEN..][..480 + GRANULE_LEN]);
            let mut spectrum = analysis.transform(&previous, &current, block_type);
            previous = current;
            let mut subbands = [[0.0; SUBBAND_LEN]; SUBBAND_COUNT];
            transform.invert(
                &mut spectrum,
                GRANULE_LEN,
                block_type,
                0,
                &mut overlap,
                &mut subbands,
            );
            let mut output = [[0.0; SUBBAND_COUNT]; SUBBAND_LEN];
            filter.synthesize(&subbands, &mut history, &mut output);
            decoded.extend_from_slice(output.as_flattened());
        }
        let delay = 481 + GRANULE_LEN;
        for (decoded, sample) in decoded[delay..].iter().zip(&samples[480..]) {
            assert!((decoded - sample).abs() < 1e-4, "{decoded}, {sample}");
        }
    }
}
