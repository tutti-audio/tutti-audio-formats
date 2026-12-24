//! The inverse modified discrete cosine transform.
//!
//! The real and the imaginary parts are in separate vectors, and are calculated [`LANES`] at a time,
//! so that the compiler uses vector instructions.

use alloc::vec;
use alloc::vec::Vec;
use core::array;
use core::f64::consts::PI;

#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;

/// The number of elements that are calculated at a time.
const LANES: usize = 4;

type Lanes = [f32; LANES];

#[inline(always)]
fn add(a: Lanes, b: Lanes) -> Lanes {
    array::from_fn(|lane| a[lane] + b[lane])
}

#[inline(always)]
fn sub(a: Lanes, b: Lanes) -> Lanes {
    array::from_fn(|lane| a[lane] - b[lane])
}

/// Complex numbers.
#[derive(Clone, Copy, Debug)]
struct Complex {
    re: Lanes,
    im: Lanes,
}

impl Complex {
    /// Returns the numbers with magnitude 1 and the angle in radians that `angle` returns for each
    /// lane.
    fn from_angles(angle: impl Fn(usize) -> f64) -> Self {
        Self {
            re: array::from_fn(|lane| angle(lane).cos() as f32),
            im: array::from_fn(|lane| angle(lane).sin() as f32),
        }
    }

    #[inline(always)]
    fn add(self, other: Self) -> Self {
        Self {
            re: add(self.re, other.re),
            im: add(self.im, other.im),
        }
    }

    #[inline(always)]
    fn sub(self, other: Self) -> Self {
        Self {
            re: sub(self.re, other.re),
            im: sub(self.im, other.im),
        }
    }

    #[inline(always)]
    fn mul(self, other: Self) -> Self {
        let (a, b) = (self, other);
        Self {
            re: array::from_fn(|lane| a.re[lane] * b.re[lane] - a.im[lane] * b.im[lane]),
            im: array::from_fn(|lane| a.re[lane] * b.im[lane] + a.im[lane] * b.re[lane]),
        }
    }

    /// Returns the sums of a Fourier transform of four elements.
    #[inline(always)]
    fn join([a, b, c, d]: [Self; 4]) -> [Self; 4] {
        let (even_sum, even_difference) = (a.add(c), a.sub(c));
        let (odd_sum, odd_difference) = (b.add(d), b.sub(d));
        // Multiplied by `-i`.
        let odd_difference = Self {
            re: odd_difference.im,
            im: odd_difference.re.map(|value| -value),
        };
        [
            even_sum.add(odd_sum),
            even_difference.add(odd_difference),
            even_sum.sub(odd_sum),
            even_difference.sub(odd_difference),
        ]
    }
}

/// Transforms the spectra of one size.
///
/// The transform of a spectrum `X` with `n` elements is a block `x` with `2 * n` samples:
///
/// `x[i] = sum(X[k] * cos(pi / n * (i + 1/2 + n/2) * (k + 1/2)))`
#[derive(Debug)]
pub(crate) struct Transform {
    /// The factors before and after the Fourier transform.
    twiddles: Vec<Complex>,
    fourier: Fourier,
    input: Vec<Complex>,
    output: Vec<Complex>,
    /// The transform of type IV, from which the block is assembled.
    cosine: Vec<f32>,
}

impl Transform {
    /// Creates the transform of spectra with `len` elements, a power of two of at least 32.
    pub(crate) fn new(len: usize) -> Self {
        debug_assert!(len.is_power_of_two() && len >= 32);
        let empty = Complex {
            re: [0.0; LANES],
            im: [0.0; LANES],
        };
        let lanes_len = len / 2 / LANES;
        Self {
            twiddles: (0..lanes_len)
                .map(|index| {
                    Complex::from_angles(|lane| {
                        -PI * (8 * (index * LANES + lane) + 1) as f64 / (8 * len) as f64
                    })
                })
                .collect(),
            fourier: Fourier::new(len / 2),
            input: vec![empty; lanes_len],
            output: vec![empty; lanes_len],
            cosine: vec![0.0; len],
        }
    }

    /// Transforms the two halves of a block to `spectrum`.
    ///
    /// The inverse of the spectrum is the block and its aliases, which the adjacent blocks cancel.
    pub(crate) fn forward(&mut self, first: &[f32], second: &[f32], spectrum: &mut [f32]) {
        let half = spectrum.len() / 2;
        let (low, high) = spectrum.split_at_mut(half);
        for (index, (low, high)) in low.iter_mut().zip(high).enumerate() {
            *low = -second[half - 1 - index] - second[half + index];
            *high = first[index] - first[2 * half - 1 - index];
        }
        self.transform_cosine(spectrum);
        let scale = 1.0 / half as f32;
        for (element, value) in spectrum.iter_mut().zip(&self.cosine) {
            *element = value * scale;
        }
    }

    /// Transforms `spectrum`, and writes the two halves of the block.
    pub(crate) fn invert(&mut self, spectrum: &[f32], first: &mut [f32], second: &mut [f32]) {
        self.transform_cosine(spectrum);
        // The rest of the block follows from the symmetry of the cosine.
        let half = self.cosine.len() / 2;
        let (low, high) = self.cosine.split_at(half);
        first[..half].copy_from_slice(high);
        for (sample, value) in first[half..].iter_mut().zip(high.iter().rev()) {
            *sample = -value;
        }
        for (sample, value) in second[..half].iter_mut().zip(low.iter().rev()) {
            *sample = -value;
        }
        for (sample, value) in second[half..].iter_mut().zip(low) {
            *sample = -value;
        }
    }

    /// Writes the discrete cosine transform of type IV of `spectrum` to `cosine`.
    fn transform_cosine(&mut self, spectrum: &[f32]) {
        const PAIRS: usize = 2 * LANES;
        // A complex transform of half the size. The real parts are the elements with an even index,
        // and the imaginary parts the others in reverse.
        let spectrum = spectrum.as_chunks::<PAIRS>().0;
        let pairs = spectrum.iter().zip(spectrum.iter().rev());
        let values = self.input.iter_mut().zip(&self.twiddles);
        for ((value, twiddle), (even, odd)) in values.zip(pairs) {
            let input = Complex {
                re: array::from_fn(|lane| even[2 * lane]),
                im: array::from_fn(|lane| odd[PAIRS - 1 - 2 * lane]),
            };
            *value = input.mul(*twiddle);
        }
        self.fourier.transform(&self.input, &mut self.output);
        for value in self.output.iter_mut().zip(&self.twiddles) {
            let (value, twiddle) = value;
            *value = value.mul(*twiddle);
        }
        let cosine = self.cosine.as_chunks_mut::<PAIRS>().0;
        let values = self.output.iter().zip(self.output.iter().rev());
        for (elements, (even, odd)) in cosine.iter_mut().zip(values) {
            for (lane, pair) in elements.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                *pair = [even.re[lane], -odd.im[LANES - 1 - lane]];
            }
        }
    }
}

/// The discrete Fourier transform of one size, which is a power of two.
#[derive(Debug)]
struct Fourier {
    /// The position of the result of each group of four in the first stage: the reversed bits of its
    /// index.
    positions: Vec<[u32; LANES]>,
    /// The factors `[w, w², w³]` of each stage that joins four parts, except for the first one.
    stages: Vec<Vec<[Complex; 3]>>,
    /// The factors of a last stage that joins two parts, or empty if there is none.
    last_stage: Vec<Complex>,
}

impl Fourier {
    fn new(len: usize) -> Self {
        let quarter = len / 4;
        let unused_bits = u32::BITS - quarter.trailing_zeros();
        let position = |index: usize| (index as u32).reverse_bits() >> unused_bits;
        let factors = |part_len: usize, part_count: usize, index: usize, power: usize| {
            Complex::from_angles(|lane| {
                let index = (index * LANES + lane) * power;
                -2.0 * PI * index as f64 / (part_count * part_len) as f64
            })
        };
        let mut stages = Vec::new();
        let mut part_len = 4;
        while part_len * 4 <= len {
            stages.push(
                (0..part_len / LANES)
                    .map(|index| [1, 2, 3].map(|power| factors(part_len, 4, index, power)))
                    .collect(),
            );
            part_len *= 4;
        }
        let last_stage = if part_len < len {
            (0..part_len / LANES)
                .map(|index| factors(part_len, 2, index, 1))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            positions: (0..quarter / LANES)
                .map(|index| array::from_fn(|lane| position(index * LANES + lane)))
                .collect(),
            stages,
            last_stage,
        }
    }

    fn transform(&self, input: &[Complex], output: &mut [Complex]) {
        // The first stage has no factors, and also brings the elements in the order for the others.
        let quarter = input.len() / 4;
        let (a, rest) = input.split_at(quarter);
        let (b, rest) = rest.split_at(quarter);
        let (c, d) = rest.split_at(quarter);
        let elements = a.iter().zip(b).zip(c).zip(d);
        for ((((a, b), c), d), positions) in elements.zip(&self.positions) {
            let sums = Complex::join([*a, *b, *c, *d]);
            for (lane, &position) in positions.iter().enumerate() {
                output[position as usize] = Complex {
                    re: sums.map(|sum| sum.re[lane]),
                    im: sums.map(|sum| sum.im[lane]),
                };
            }
        }
        for factors in &self.stages {
            let part_len = factors.len();
            for block in output.chunks_exact_mut(4 * part_len) {
                // The second and third part are exchanged, because the bits of the indices are
                // reversed. The result is in the normal order.
                let (a, rest) = block.split_at_mut(part_len);
                let (c, rest) = rest.split_at_mut(part_len);
                let (b, d) = rest.split_at_mut(part_len);
                let parts = a.iter_mut().zip(b).zip(c).zip(d);
                for ((((a, b), c), d), [factor_1, factor_2, factor_3]) in parts.zip(factors) {
                    let elements = [*a, b.mul(*factor_1), c.mul(*factor_2), d.mul(*factor_3)];
                    [*a, *c, *b, *d] = Complex::join(elements);
                }
            }
        }
        if !self.last_stage.is_empty() {
            let (a, b) = output.split_at_mut(self.last_stage.len());
            for ((a, b), factor) in a.iter_mut().zip(b).zip(&self.last_stage) {
                let product = b.mul(*factor);
                (*a, *b) = (a.add(product), a.sub(product));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compares the transform with its definition.
    #[test]
    fn definition() {
        for len in [32, 64, 128, 256, 1024, 2048, 4096] {
            let spectrum: Vec<f32> = (0..len)
                .map(|index| ((index * index * 7 + 3) % 31) as f32 - 15.0)
                .collect();
            let (mut first, mut second) = (vec![0.0; len], vec![0.0; len]);
            Transform::new(len).invert(&spectrum, &mut first, &mut second);
            for (index, sample) in first.iter().chain(&second).enumerate() {
                let expected: f64 = (0..len)
                    .map(|k| {
                        let time = index as f64 + 0.5 + len as f64 / 2.0;
                        let angle = PI / len as f64 * time * (k as f64 + 0.5);
                        f64::from(spectrum[k]) * angle.cos()
                    })
                    .sum();
                assert!(
                    (f64::from(*sample) - expected).abs() < 1e-3,
                    "sample {index} of {len}: {sample}, {expected}"
                );
            }
        }
    }
    /// The spectrum is the one whose inverse is the block and its aliases: the mirror image of each
    /// half, which is subtracted from the first and added to the second.
    #[test]
    fn forward() {
        for len in [32, 64, 1024, 4096] {
            let half = |seed: usize| -> Vec<f32> {
                (0..len)
                    .map(|index| ((index * index * 7 + seed) % 31) as f32 - 15.0)
                    .collect()
            };
            let (first, second) = (half(3), half(11));
            let mut spectrum = vec![0.0; len];
            let mut transform = Transform::new(len);
            transform.forward(&first, &second, &mut spectrum);
            let mut inverse = [vec![0.0; len], vec![0.0; len]];
            let [first_inverse, second_inverse] = &mut inverse;
            transform.invert(&spectrum, first_inverse, second_inverse);
            for index in 0..len {
                let expected = [
                    first[index] - first[len - 1 - index],
                    second[index] + second[len - 1 - index],
                ];
                for (inverse, expected) in inverse.iter().zip(expected) {
                    assert!((inverse[index] - expected).abs() < 1e-3, "{index} of {len}");
                }
            }
        }
    }
}
