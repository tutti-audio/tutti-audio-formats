//! The inverse modified discrete cosine transform.

use std::f64::consts::PI;

/// A complex number.
#[derive(Clone, Copy, Debug, Default)]
struct Complex {
    re: f32,
    im: f32,
}

impl Complex {
    /// Returns the number with magnitude 1 and the given angle in radians.
    fn from_angle(angle: f64) -> Self {
        let (sin, cos) = angle.sin_cos();
        Self {
            re: cos as f32,
            im: sin as f32,
        }
    }

    #[inline]
    fn add(self, other: Self) -> Self {
        Self {
            re: self.re + other.re,
            im: self.im + other.im,
        }
    }

    #[inline]
    fn sub(self, other: Self) -> Self {
        Self {
            re: self.re - other.re,
            im: self.im - other.im,
        }
    }

    #[inline]
    fn mul(self, other: Self) -> Self {
        Self {
            re: self.re * other.re - self.im * other.im,
            im: self.re * other.im + self.im * other.re,
        }
    }

    /// Multiplies the number by `-i`.
    #[inline]
    fn turn(self) -> Self {
        Self {
            re: self.im,
            im: -self.re,
        }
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
    buffer: Vec<Complex>,
    /// The transform of type IV, from which the block is assembled.
    cosine: Vec<f32>,
}

impl Transform {
    /// Creates the transform of spectra with `len` elements, a power of two of at least 8.
    pub(crate) fn new(len: usize) -> Self {
        let half = len / 2;
        Self {
            twiddles: (0..half)
                .map(|index| Complex::from_angle(-PI * (8 * index + 1) as f64 / (8 * len) as f64))
                .collect(),
            fourier: Fourier::new(half),
            buffer: vec![Complex::default(); half],
            cosine: vec![0.0; len],
        }
    }

    /// Transforms `spectrum`, and writes the two halves of the block.
    pub(crate) fn invert(&mut self, spectrum: &[f32], first: &mut [f32], second: &mut [f32]) {
        let len = self.cosine.len();
        let half = len / 2;
        // A discrete cosine transform of type IV, as a complex transform of half the size.
        for (index, (value, twiddle)) in self.buffer.iter_mut().zip(&self.twiddles).enumerate() {
            let input = Complex {
                re: spectrum[2 * index],
                im: spectrum[len - 1 - 2 * index],
            };
            *value = input.mul(*twiddle);
        }
        self.fourier.transform(&mut self.buffer);
        for (index, (value, twiddle)) in self.buffer.iter().zip(&self.twiddles).enumerate() {
            let output = value.mul(*twiddle);
            self.cosine[2 * index] = output.re;
            self.cosine[len - 1 - 2 * index] = -output.im;
        }
        // The rest of the block follows from the symmetry of the cosine.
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
}

/// The discrete Fourier transform of one size, which is a power of two.
#[derive(Debug)]
struct Fourier {
    /// The pairs of elements to swap before the first stage.
    swaps: Vec<(u32, u32)>,
    /// The factors `[w, w², w³]` of each stage that joins four parts.
    stages: Vec<Vec<[Complex; 3]>>,
    /// Whether the first stage joins pairs of elements.
    starts_with_pairs: bool,
}

impl Fourier {
    fn new(len: usize) -> Self {
        debug_assert!(len.is_power_of_two() && len > 1);
        let bits = len.trailing_zeros();
        let swaps = (0..len as u32)
            .map(|index| (index, index.reverse_bits() >> (u32::BITS - bits)))
            .filter(|(index, reversed)| index < reversed)
            .collect();
        let starts_with_pairs = !bits.is_multiple_of(2);
        let mut stages = Vec::new();
        let mut part_len = if starts_with_pairs { 2 } else { 1 };
        while part_len < len {
            let factor = |index: usize, power: usize| {
                Complex::from_angle(-PI * (index * power) as f64 / (2 * part_len) as f64)
            };
            stages.push(
                (0..part_len)
                    .map(|index| [1, 2, 3].map(|power| factor(index, power)))
                    .collect(),
            );
            part_len *= 4;
        }
        Self {
            swaps,
            stages,
            starts_with_pairs,
        }
    }

    fn transform(&self, values: &mut [Complex]) {
        for &(a, b) in &self.swaps {
            values.swap(a as usize, b as usize);
        }
        if self.starts_with_pairs {
            for [a, b] in values.as_chunks_mut().0 {
                (*a, *b) = (a.add(*b), a.sub(*b));
            }
        }
        for factors in &self.stages {
            let part_len = factors.len();
            for block in values.chunks_exact_mut(4 * part_len) {
                // The second and third part are exchanged, because the bits of the indices are
                // reversed. The result is in the normal order.
                let (part_0, rest) = block.split_at_mut(part_len);
                let (part_2, rest) = rest.split_at_mut(part_len);
                let (part_1, part_3) = rest.split_at_mut(part_len);
                let parts = part_0.iter_mut().zip(part_1).zip(part_2).zip(part_3);
                for ((((a, b), c), d), [factor_1, factor_2, factor_3]) in parts.zip(factors) {
                    let (b1, c1, d1) = (b.mul(*factor_1), c.mul(*factor_2), d.mul(*factor_3));
                    let (even_sum, even_difference) = (a.add(c1), a.sub(c1));
                    let (odd_sum, odd_difference) = (b1.add(d1), b1.sub(d1).turn());
                    *a = even_sum.add(odd_sum);
                    *c = even_difference.add(odd_difference);
                    *b = even_sum.sub(odd_sum);
                    *d = even_difference.sub(odd_difference);
                }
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
        for len in [32, 64, 128, 256] {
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
}
