//! The Fourier transform of two real signals.

use alloc::vec::Vec;
use core::f64::consts::PI;

#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;

/// A transform for blocks of one size, which is a power of two.
#[derive(Debug)]
pub(crate) struct FourierTransform {
    window: Vec<f32>,
    /// The cosine and the sine of each fraction of a turn.
    factors: Vec<[f32; 2]>,
    /// The positions of the input values.
    order: Vec<usize>,
}

impl FourierTransform {
    pub(crate) fn new(len: usize) -> Self {
        let angle = |index: usize| 2.0 * PI * index as f64 / len as f64;
        Self {
            window: (0..len)
                .map(|index| (0.5 - 0.5 * (angle(index) + PI / len as f64).cos()) as f32)
                .collect(),
            factors: (0..len / 2)
                .map(|index| [angle(index).cos() as f32, -angle(index).sin() as f32])
                .collect(),
            order: (0..len)
                .map(|index| index.reverse_bits() >> (usize::BITS - len.ilog2()))
                .collect(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.window.len()
    }

    /// Returns the spectra of two signals, from zero to half of the sample rate.
    pub(crate) fn transform(&self, signals: [&[f32]; 2]) -> [Vec<[f32; 2]>; 2] {
        let len = self.len();
        let mut values: Vec<[f32; 2]> = self
            .order
            .iter()
            .map(|&index| signals.map(|signal| signal[index] * self.window[index]))
            .collect();
        let mut half = 1;
        while half < len {
            let step = len / 2 / half;
            for block in values.chunks_exact_mut(2 * half) {
                let (low, high) = block.split_at_mut(half);
                let factors = self.factors.iter().step_by(step);
                for ((low, high), &[cosine, sine]) in low.iter_mut().zip(high).zip(factors) {
                    let product = [
                        high[0] * cosine - high[1] * sine,
                        high[0] * sine + high[1] * cosine,
                    ];
                    *high = [low[0] - product[0], low[1] - product[1]];
                    *low = [low[0] + product[0], low[1] + product[1]];
                }
            }
            half *= 2;
        }
        // The signals are the real and the imaginary part, whose spectra have different symmetries.
        let pair = |index: usize| (values[index], values[(len - index) % len]);
        [
            (0..=len / 2)
                .map(|index| {
                    let (value, mirrored) = pair(index);
                    [
                        (value[0] + mirrored[0]) / 2.0,
                        (value[1] - mirrored[1]) / 2.0,
                    ]
                })
                .collect(),
            (0..=len / 2)
                .map(|index| {
                    let (value, mirrored) = pair(index);
                    [
                        (value[1] + mirrored[1]) / 2.0,
                        (mirrored[0] - value[0]) / 2.0,
                    ]
                })
                .collect(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spectra are the same as those of the definition.
    #[test]
    fn spectra_of_two_signals() {
        const LEN: usize = 16;
        let transform = FourierTransform::new(LEN);
        let first: [f32; LEN] = core::array::from_fn(|index| (index * index % 7) as f32 - 3.0);
        let second: [f32; LEN] = core::array::from_fn(|index| (index * 5 % 11) as f32);
        let spectra = transform.transform([&first, &second]);
        for (signal, spectrum) in [first, second].iter().zip(spectra) {
            assert_eq!(spectrum.len(), LEN / 2 + 1);
            for (frequency, found) in spectrum.into_iter().enumerate() {
                let mut expected = [0.0; 2];
                for (index, sample) in signal.iter().enumerate() {
                    let turn = 2.0 * core::f32::consts::PI / LEN as f32;
                    let window = 0.5 - 0.5 * (turn * (index as f32 + 0.5)).cos();
                    let phase = turn * (index * frequency) as f32;
                    expected[0] += sample * window * phase.cos();
                    expected[1] -= sample * window * phase.sin();
                }
                for (found, expected) in found.into_iter().zip(expected) {
                    assert!((found - expected).abs() < 1e-4, "{found}, {expected}");
                }
            }
        }
    }
}
