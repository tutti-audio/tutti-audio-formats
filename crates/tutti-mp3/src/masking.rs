//! The noise that the ear does not hear next to the signal.
//!
//! The format does not define this. The model is a variant of the second example in annex D of the
//! standard: the energy in each part of the spectrum masks noise around it, and noise masks more
//! than a tone, which is recognized because its next value can be predicted.

use alloc::vec;
use alloc::vec::Vec;

#[cfg(not(any(feature = "std", test)))]
use crate::float::{Float, SingleFloat};
use crate::fourier::FourierTransform;
use crate::header::GRANULE_LEN;

/// The width of a part in Bark, the scale of the critical bands of the ear.
const PART_WIDTH: f64 = 0.33;
/// The distance between a tone and the noise that it masks, in decibels. Noise masks more.
const TONE_DISTANCE: f32 = 15.0;
/// The smallest distances at each multiple of 6 Bark. The ear distinguishes more at low
/// frequencies.
const MIN_DISTANCES: [f32; 5] = [19.0, 19.0, 12.0, 6.0, 1.0];
/// The additional distance in short blocks, in which tones are not recognized.
const SHORT_DISTANCE: f32 = 10.0;
/// The frequency above which the prediction is not used, in hertz.
const MAX_TONE_FREQUENCY: f64 = 9000.0;
/// The unpredictability of the frequencies above.
const HIGH_UNPREDICTABILITY: f32 = 0.6;
/// The level of a tone at full scale, as sound pressure in decibels.
const FULL_SCALE_LEVEL: f64 = 97.0;
/// The highest level that is not audible in silence at any frequency, in decibels. The real one is
/// much higher at the highest frequencies, but some listeners still hear them.
const MAX_SILENCE_LEVEL: f64 = 43.0;
/// The most by which the noise can increase from a granule to the next one, and from the one before
/// that. This prevents noise before the signal gets louder.
const MAX_INCREASES: [f32; 2] = [8.0, 64.0];
/// The most by which the noise can increase from a short window to the next one.
pub(crate) const MAX_SHORT_INCREASE: f32 = 40.0;

/// The masking of one kind of block.
#[derive(Debug)]
struct Parts {
    transform: FourierTransform,
    /// The end of each part. The first one starts at 0.
    ends: Vec<usize>,
    /// The part of the energy of each part that masks noise in each part.
    spreading: Vec<Vec<f32>>,
    /// The energy in each part that is not audible in silence.
    silence: Vec<f32>,
    /// The smallest distance between the energy and the noise in each part, in decibels.
    distances: Vec<f32>,
    /// The factor from the squares of the Fourier transform to those of the spectrum of a granule.
    scale: f32,
    /// The part of each frequency of a granule.
    part_of: Vec<usize>,
}

impl Parts {
    fn new(len: usize, spectrum_len: usize, sample_rate: u32) -> Self {
        let frequency = |position: f64| position * f64::from(sample_rate) / len as f64;
        let bark = |position: f64| {
            let frequency = frequency(position);
            13.0 * (0.000_76 * frequency).atan()
                + 3.5 * (frequency / 7500.0 * (frequency / 7500.0)).atan()
        };
        let count = len / 2 + 1;
        let mut ends = Vec::new();
        let mut start = 0;
        for end in 1..=count {
            if end == count || bark(end as f64) - bark(start as f64) >= PART_WIDTH {
                ends.push(end);
                start = end;
            }
        }
        let starts = || core::iter::once(0).chain(ends.iter().copied());
        let centers: Vec<f64> = starts()
            .zip(&ends)
            .map(|(start, &end)| (start + end - 1) as f64 / 2.0)
            .collect();
        let spreading: Vec<Vec<f32>> = centers
            .iter()
            .map(|&masked| {
                let decibels = |masking: f64| {
                    let distance = bark(masked) - bark(masking) + 0.474;
                    15.81 + 7.5 * distance - 17.5 * (1.0 + distance * distance).sqrt()
                };
                let factors: Vec<f64> = centers
                    .iter()
                    .map(|&masking| 10f64.powf(decibels(masking) / 10.0))
                    .collect();
                let sum: f64 = factors.iter().sum();
                factors
                    .into_iter()
                    .map(|factor| (factor / sum) as f32)
                    .collect()
            })
            .collect();
        let distances = centers
            .iter()
            .map(|&center| {
                let bark = bark(center) as f32;
                let position = (bark / 6.0).clamp(0.0, 3.999);
                let index = position as usize;
                MIN_DISTANCES[index]
                    + (MIN_DISTANCES[index + 1] - MIN_DISTANCES[index]) * (position - index as f32)
            })
            .collect();
        let silence = starts()
            .zip(&ends)
            .zip(&centers)
            .map(|((start, &end), &center)| {
                let kilohertz = (frequency(center) / 1000.0).max(0.1);
                let level = 3.64 * kilohertz.powf(-0.8)
                    - 6.5 * (-0.6 * (kilohertz - 3.3) * (kilohertz - 3.3)).exp()
                    + 0.001 * kilohertz.powf(4.0);
                let level = level.min(MAX_SILENCE_LEVEL);
                let width = (bark(end as f64) - bark(start as f64)).min(1.0);
                (10f64.powf((level - FULL_SCALE_LEVEL) / 10.0) * width) as f32
            })
            .collect();
        // White noise with a variance of 1 has squares of 1 / 288 in the spectrum of a granule, and of
        // the sum of the squares of the window in the Fourier transform.
        let scale = 1.0 / 288.0 / (0.375 * len as f32);
        let part_of = (0..spectrum_len)
            .map(|index| {
                let position = (index as f64 + 0.5) * len as f64 / 2.0 / spectrum_len as f64;
                ends.partition_point(|&end| end as f64 - 0.5 <= position)
            })
            .collect();
        Self {
            transform: FourierTransform::new(len),
            ends,
            spreading,
            silence,
            distances,
            scale,
            part_of,
        }
    }

    /// Adds the masking of all parts. `energies` contains the energy of each one, weighted by what
    /// it masks.
    fn spread(&self, energies: &[f32]) -> Vec<f32> {
        self.spreading
            .iter()
            .map(|factors| {
                let products = factors
                    .iter()
                    .zip(energies)
                    .map(|(factor, energy)| factor * energy);
                products.sum()
            })
            .collect()
    }

    /// Converts the noise of each part to that of each frequency of a granule.
    fn noise_of_frequencies(&self, noise: &[f32]) -> impl Iterator<Item = f32> {
        self.part_of.iter().map(|&part| {
            let start = if part == 0 { 0 } else { self.ends[part - 1] };
            noise[part] / (self.ends[part] - start) as f32
        })
    }
}

/// The previous values for a channel.
#[derive(Clone, Debug)]
struct History {
    /// The amplitudes and the phases, as numbers with an absolute value of 1, of the last two
    /// blocks.
    blocks: [Vec<(f32, [f32; 2])>; 2],
    /// The noise of the last two blocks.
    noise: [Vec<f32>; 2],
}

/// Calculates the noise that is not audible.
#[derive(Debug)]
pub(crate) struct Masking {
    long: Parts,
    short: Parts,
    /// The first frequency of the Fourier transform that is not predicted.
    predicted_len: usize,
    histories: [History; 2],
}

/// The number of samples of the Fourier transforms for a long and a short block.
pub(crate) const LONG_LEN: usize = 1024;
pub(crate) const SHORT_LEN: usize = 256;

/// The energy of the noise at each frequency of a granule that is not audible.
pub(crate) type Noise = [f32; GRANULE_LEN];

impl Masking {
    pub(crate) fn new(sample_rate: u32) -> Self {
        let long = Parts::new(LONG_LEN, GRANULE_LEN, sample_rate);
        let block = vec![(0.0, [1.0, 0.0]); LONG_LEN / 2 + 1];
        let history = History {
            blocks: [block.clone(), block],
            noise: [long.silence.clone(), long.silence.clone()],
        };
        let predicted = MAX_TONE_FREQUENCY * LONG_LEN as f64 / f64::from(sample_rate);
        Self {
            short: Parts::new(SHORT_LEN, GRANULE_LEN / 3, sample_rate),
            predicted_len: (predicted as usize).min(LONG_LEN / 2 + 1),
            histories: [history.clone(), history],
            long,
        }
    }

    /// Returns the noise for the next long block of both channels, whose center is in the middle of
    /// `samples`.
    ///
    /// This must be called for each granule, because it is compared with the previous ones.
    pub(crate) fn long_noise(&mut self, samples: [&[f32]; 2]) -> [Noise; 2] {
        let mut spectra = self.long.transform.transform(samples).into_iter();
        core::array::from_fn(|channel| {
            let spectrum = spectra.next().unwrap_or_default();
            let history = &mut self.histories[channel];
            let mut energies = vec![0.0; self.long.ends.len()];
            let mut unpredictable = energies.clone();
            let [previous, before] = &mut history.blocks;
            let mut part = 0;
            for (index, value) in spectrum.iter().enumerate() {
                if index == self.long.ends[part] {
                    part += 1;
                }
                let power = value[0] * value[0] + value[1] * value[1];
                let amplitude = power.sqrt();
                let direction = if amplitude > 0.0 {
                    value.map(|value| value / amplitude)
                } else {
                    [1.0, 0.0]
                };
                let unpredictability = if index < self.predicted_len {
                    let ((last, turn), (first, start)) = (previous[index], before[index]);
                    // The phase changes by the same angle as before, and so does the amplitude.
                    let expected = 2.0 * last - first;
                    let square = [
                        turn[0] * turn[0] - turn[1] * turn[1],
                        2.0 * turn[0] * turn[1],
                    ];
                    let phase = [
                        square[0] * start[0] + square[1] * start[1],
                        square[1] * start[0] - square[0] * start[1],
                    ];
                    let error = [
                        value[0] - expected * phase[0],
                        value[1] - expected * phase[1],
                    ];
                    let error = (error[0] * error[0] + error[1] * error[1]).sqrt();
                    error / (amplitude + expected.abs()).max(1e-20)
                } else {
                    HIGH_UNPREDICTABILITY
                };
                before[index] = core::mem::replace(&mut previous[index], (amplitude, direction));
                energies[part] += power * self.long.scale;
                unpredictable[part] += power * self.long.scale * unpredictability;
            }

            let energies = self.long.spread(&energies);
            let unpredictable = self.long.spread(&unpredictable);
            let mut noise = Vec::with_capacity(energies.len());
            for (part, (energy, unpredictable)) in energies.iter().zip(unpredictable).enumerate() {
                let ratio = (unpredictable / energy.max(1e-30)).max(1e-3);
                let tonality = (-0.299 - 0.43 * ratio.ln()).clamp(0.0, 1.0);
                let distance = (tonality * TONE_DISTANCE).max(self.long.distances[part]);
                let masked = energy * power_ratio(-distance);
                let limits = history.noise.iter().zip(MAX_INCREASES);
                let limit = limits.fold(f32::INFINITY, |limit, (noise, increase)| {
                    limit.min(noise[part] * increase)
                });
                noise.push((masked, masked.min(limit).max(self.long.silence[part])));
            }
            let mut result = [0.0; GRANULE_LEN];
            let limited: Vec<f32> = noise.iter().map(|&(_, limited)| limited).collect();
            for (output, noise) in result
                .iter_mut()
                .zip(self.long.noise_of_frequencies(&limited))
            {
                *output = noise;
            }
            history.noise.swap(0, 1);
            history.noise[0] = noise
                .iter()
                .zip(&self.long.silence)
                .map(|(&(masked, _), &silence)| masked.max(silence))
                .collect();
            result
        })
    }

    /// Returns the noise for one window of a short block of both channels, whose center is in the
    /// middle of `samples`.
    pub(crate) fn short_noise(&self, samples: [&[f32]; 2]) -> [[f32; GRANULE_LEN / 3]; 2] {
        self.short.transform.transform(samples).map(|spectrum| {
            let mut start = 0;
            let energies: Vec<f32> = self
                .short
                .ends
                .iter()
                .map(|&end| {
                    let values = &spectrum[core::mem::replace(&mut start, end)..end];
                    let powers = values
                        .iter()
                        .map(|value| value[0] * value[0] + value[1] * value[1]);
                    powers.sum::<f32>() * self.short.scale
                })
                .collect();
            let noise: Vec<f32> = self
                .short
                .spread(&energies)
                .iter()
                .zip(&self.short.silence)
                .zip(&self.short.distances)
                .map(|((energy, &silence), &distance)| {
                    (energy * power_ratio(-SHORT_DISTANCE - distance)).max(silence)
                })
                .collect();
            let mut result = [0.0; GRANULE_LEN / 3];
            for (output, noise) in result
                .iter_mut()
                .zip(self.short.noise_of_frequencies(&noise))
            {
                *output = noise;
            }
            result
        })
    }
}

/// Converts decibels to a ratio of two energies.
pub(crate) fn power_ratio(decibels: f32) -> f32 {
    (decibels * core::f32::consts::LN_10 / 10.0).exp()
}
