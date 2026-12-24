//! The noise that the ear does not hear next to the signal.
//!
//! The format does not define this. The model is a simple version of the one that is usual for audio
//! codecs: the energy of each critical band of the ear masks noise in the band and in those around
//! it, and a tone masks less noise than noise does.

use alloc::vec;
use alloc::vec::Vec;

#[cfg(not(any(feature = "std", test)))]
use crate::float::{Float, SingleFloat};

/// The width of a band in Bark, the scale of the critical bands.
const BAND_WIDTH: f64 = 1.4;
/// The minimum number of spectral elements in a band.
const MIN_BAND_LEN: usize = 4;
/// The decrease of the masking for each Bark below and above the masking band, in decibels.
const SLOPES: [f64; 2] = [27.0, 15.0];
/// The distance between a tone, and noise, and the noise that they mask, in decibels.
const TONE_DISTANCE: f32 = 18.0;
const NOISE_DISTANCE: f32 = 6.0;
/// The additional distance at the lowest frequency. It decreases to zero at the highest one: accuracy
/// needs few bits at low frequencies, which have few elements.
const LOW_DISTANCE: f32 = 18.0;
/// The lowest level of the noise that is taken into account, in decibels.
const MIN_LEVEL: f32 = -110.0;

/// Calculates the accuracy that each part of a spectrum needs.
#[derive(Debug)]
pub(crate) struct Masking {
    /// The end of each band. The first one starts at 0.
    ends: Vec<usize>,
    /// The part of the energy of each band that masks noise in each band.
    spreading: Vec<Vec<f32>>,
    /// The increase of the accuracy, in decibels.
    distance: f32,
}

impl Masking {
    /// Creates the model for spectra with `len` elements.
    pub(crate) fn new(len: usize, sample_rate: u32, distance: f32) -> Self {
        let bark = |position: f64| {
            let frequency = position * f64::from(sample_rate) / 2.0 / len as f64;
            13.0 * (0.000_76 * frequency).atan()
                + 3.5 * (frequency / 7500.0 * (frequency / 7500.0)).atan()
        };
        let mut ends = Vec::new();
        let mut start = 0;
        for position in 1..=len {
            let is_wide = bark(position as f64) - bark(start as f64) >= BAND_WIDTH;
            if position - start >= MIN_BAND_LEN && is_wide && len - position >= MIN_BAND_LEN {
                ends.push(position);
                start = position;
            }
        }
        ends.push(len);
        let mut start = 0;
        let centers: Vec<_> = ends
            .iter()
            .map(|&end| bark((core::mem::replace(&mut start, end) + end) as f64 / 2.0))
            .collect();
        let spreading = centers
            .iter()
            .map(|masked| {
                let decibels = |masking: &f64| {
                    let slope = SLOPES[usize::from(masked > masking)];
                    -slope * (masked - masking).abs()
                };
                let factor = |masking| (decibels(masking) * core::f64::consts::LN_10 / 10.0).exp();
                centers.iter().map(|center| factor(center) as f32).collect()
            })
            .collect();
        Self {
            ends,
            spreading,
            distance,
        }
    }

    /// Returns the center of each band.
    pub(crate) fn centers(&self) -> Vec<usize> {
        let mut start = 0;
        self.ends
            .iter()
            .map(|&end| (core::mem::replace(&mut start, end) + end) / 2)
            .collect()
    }

    /// Returns the size of the steps for quantizing each band of `spectrum`, in decibels.
    pub(crate) fn step_levels(&self, spectrum: &[f32]) -> Vec<f32> {
        // The transform depends on the phase of a tone. The difference of the adjacent elements is
        // approximately the missing part.
        let power = |index: usize| {
            let previous = spectrum[index.saturating_sub(1)];
            let next = spectrum[(index + 1).min(spectrum.len() - 1)];
            let difference = previous - next;
            spectrum[index] * spectrum[index] + difference * difference / 4.0 + 1e-30
        };
        let mut start = 0;
        let mut energies = Vec::with_capacity(self.ends.len());
        let mut distances = Vec::with_capacity(self.ends.len());
        for &end in &self.ends {
            let len = (end - start) as f32;
            let (sum, sum_of_logarithms) = (start..end)
                .map(power)
                .fold((0.0, 0.0), |(sum, logarithms), power| {
                    (sum + power, logarithms + power.ln())
                });
            // The ratio of the geometric and the arithmetic mean is small for a tone.
            let flatness = decibels((sum_of_logarithms / len - (sum / len).ln()).exp());
            let tonality = ((-flatness - 3.0) / 12.0).clamp(0.0, 1.0);
            energies.push(sum);
            let position = (end as f32 / spectrum.len() as f32).sqrt();
            distances.push(
                tonality * TONE_DISTANCE
                    + (1.0 - tonality) * NOISE_DISTANCE
                    + (1.0 - position) * LOW_DISTANCE,
            );
            start = end;
        }
        let mut start = 0;
        let mut levels = vec![0.0; self.ends.len()];
        for (index, level) in levels.iter_mut().enumerate() {
            let masked: f32 = self.spreading[index]
                .iter()
                .zip(&energies)
                .zip(&distances)
                .map(|((factor, energy), distance)| {
                    factor * energy * (-distance * core::f32::consts::LN_10 / 10.0).exp()
                })
                .sum();
            let len = (self.ends[index] - start) as f32;
            start = self.ends[index];
            let noise = decibels(masked / len) - self.distance;
            // The energy of the rounding errors is a twelfth of the squared step.
            *level = noise.max(MIN_LEVEL) + 10.8;
        }
        levels
    }
}

fn decibels(power: f32) -> f32 {
    10.0 / core::f32::consts::LN_10 * power.max(1e-37).ln()
}
