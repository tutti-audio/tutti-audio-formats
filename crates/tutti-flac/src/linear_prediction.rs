//! Finding the linear predictors of a block of samples.
//!
//! This only adds, multiplies and divides, so the results are the same on every computer.

use alloc::vec::Vec;

use crate::residual_coding::fold;

/// The maximum order that the encoder uses. Files with sample rates of up to 48 kHz are only in the
/// streamable subset with orders up to 12 (RFC 9639, section 7).
pub(crate) const MAX_ORDER: usize = 12;
/// The maximum number of parts of a block that have their own predictors.
pub(crate) const MAX_PART_COUNT: usize = 3;
/// The number of bits of a coefficient, including the sign, which is the maximum.
const PRECISION: u32 = 15;
/// The maximum number of bits by which the sum is shifted, which is stored in 5 bits with a sign.
const MAX_SHIFT: i32 = 15;

/// A predictor, which multiplies the previous samples by integers and shifts the sum.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Predictor {
    /// The factors of the previous samples, starting with the last one.
    coefficients: [i32; MAX_ORDER],
    order: usize,
    /// The number of bits of each coefficient.
    pub(crate) precision: u32,
    pub(crate) shift: u32,
}

impl Predictor {
    pub(crate) fn coefficients(&self) -> &[i32] {
        &self.coefficients[..self.order]
    }

    /// Returns one of the fixed predictors (RFC 9639, section 9.2.5), whose order is up to 4.
    pub(crate) fn fixed(order: usize) -> Self {
        let fixed: &[i32] = match order {
            0 => &[],
            1 => &[1],
            2 => &[2, -1],
            3 => &[3, -3, 1],
            _ => &[4, -6, 4, -1],
        };
        let mut coefficients = [0; MAX_ORDER];
        coefficients[..fixed.len()].copy_from_slice(fixed);
        Self {
            coefficients,
            order: fixed.len(),
            ..Self::default()
        }
    }

    /// Rounds `coefficients` to integers.
    ///
    /// Returns `None` if all of them are almost zero or if one is too large to be useful.
    fn quantize(coefficients: &[f64]) -> Option<Self> {
        let max = coefficients
            .iter()
            .fold(0.0f64, |max, value| max.max(value.abs()));
        if !(max > 1e-9 && max < 1e9) {
            return None;
        }
        // The largest coefficient uses all bits.
        let shift = (PRECISION as i32 - 2 - exponent(max)).min(MAX_SHIFT);
        // A negative shift is forbidden, but coefficients that need it are unusable anyway.
        let shift = shift.max(0).cast_unsigned();
        let limit = (1 << (PRECISION - 1)) - 1;
        let mut predictor = Self {
            order: coefficients.len(),
            precision: PRECISION,
            shift,
            ..Self::default()
        };
        // The error of each coefficient is added to the next one.
        let mut error = 0.0;
        for (result, value) in predictor.coefficients.iter_mut().zip(coefficients) {
            let value = value * f64::from(1 << shift) + error;
            let rounded = (value + if value < 0.0 { -0.5 } else { 0.5 }) as i32;
            *result = rounded.clamp(-limit - 1, limit);
            error = value - f64::from(*result);
        }
        Some(predictor)
    }

    /// Writes the folded difference of each sample after the first ones and its prediction to
    /// `residual`.
    ///
    /// No sample may have a larger absolute value than `max`. Returns `false` if a residual is too
    /// large to be stored.
    pub(crate) fn residual(&self, samples: &[i32], max: u32, residual: &mut Vec<u32>) -> bool {
        residual.clear();
        if self.order == 0 {
            residual.extend(samples.iter().map(|&sample| fold(sample)));
            return max <= i32::MAX.cast_unsigned();
        }
        /// Calls the method for the order, which is much faster than one method for all orders.
        macro_rules! dispatch {
            ($($order:literal)*) => {
                match self.order {
                    $($order => self.residual_of_order::<$order>(samples, max, residual),)*
                    _ => false,
                }
            };
        }
        dispatch!(1 2 3 4 5 6 7 8 9 10 11 12)
    }

    fn residual_of_order<const ORDER: usize>(
        &self,
        samples: &[i32],
        max: u32,
        residual: &mut Vec<u32>,
    ) -> bool {
        let Some(coefficients) = self.coefficients.first_chunk::<ORDER>() else {
            return false;
        };
        // The first coefficient is the one of the first sample.
        let mut reversed = *coefficients;
        reversed.reverse();
        let pairs = samples.array_windows::<ORDER>().zip(&samples[ORDER..]);
        let sum: u64 = coefficients
            .iter()
            .map(|value| u64::from(value.unsigned_abs()))
            .sum();
        let shift = self.shift;
        // With this limit, no result is larger than 31 bits and a sign.
        if u64::from(max) * (sum + (1 << shift)) <= i32::MAX as u64 {
            residual.extend(pairs.map(|(before, &sample)| {
                let mut sum = 0;
                for index in 0..ORDER {
                    sum += before[index] * reversed[index];
                }
                fold(sample - (sum >> shift))
            }));
            return true;
        }
        let mut is_in_range = true;
        residual.extend(pairs.map(|(before, &sample)| {
            let mut sum = 0;
            for index in 0..ORDER {
                sum += i64::from(before[index]) * i64::from(reversed[index]);
            }
            let value = i64::from(sample) - (sum >> shift);
            // The specification forbids -2^31.
            is_in_range &= value.unsigned_abs() <= i32::MAX as u64;
            fold(value as i32)
        }));
        is_in_range
    }
}

/// Finds predictors. This is a struct to reuse the allocations.
#[derive(Clone, Debug, Default)]
pub(crate) struct PredictorFinder {
    /// The factors of the samples, which fade in and out so that the ends matter less. The first is
    /// for a whole block, the second for half of one, and so on.
    windows: [Vec<f32>; MAX_PART_COUNT],
    windowed: Vec<f64>,
}

impl PredictorFinder {
    /// Returns the predictor for one of `part_count` parts of a block that probably needs the fewest
    /// bits for the whole block, or `None` if there is none.
    ///
    /// Parts are useful for blocks in which the signal changes. The order is up to `max_order`.
    pub(crate) fn find(
        &mut self,
        block: &[i32],
        part: usize,
        part_count: usize,
        bits_per_sample: u32,
        max_order: usize,
    ) -> Option<Predictor> {
        let part_len = block.len() / part_count;
        let samples = &block[part * part_len..][..part_len];
        let max_order = max_order.min(samples.len().saturating_sub(1));
        let window = &mut self.windows[part_count - 1];
        if window.len() != samples.len() {
            set_window(window, samples.len());
        }
        self.windowed.clear();
        let values = samples.iter().zip(&*window);
        self.windowed
            .extend(values.map(|(&sample, &factor)| f64::from(sample) * f64::from(factor)));
        let correlation = autocorrelation(&self.windowed);

        // The recursion of Levinson and Durbin finds the predictor of each order from the one before.
        let mut coefficients = [0.0; MAX_ORDER];
        let mut error = correlation[0];
        let mut best = (f64::INFINITY, coefficients, 0);
        for order in 1..=max_order {
            // The rest is noise of the calculation.
            if error <= correlation[0] * 1e-14 {
                break;
            }
            let previous = coefficients;
            let known: f64 = (1..order)
                .map(|lag| previous[lag - 1] * correlation[order - lag])
                .sum();
            let reflection = (correlation[order] - known) / error;
            for lag in 1..order {
                coefficients[lag - 1] = previous[lag - 1] - reflection * previous[order - lag - 1];
            }
            coefficients[order - 1] = reflection;
            error *= 1.0 - reflection * reflection;
            let residual_len = (block.len() - order) as f64;
            // Half the logarithm of the mean square is the number of bits of a residual, except for a
            // constant.
            let bits = (0.5 * log2(error / samples.len() as f64)).max(0.0);
            let size = residual_len * bits + (order as u32 * (bits_per_sample + PRECISION)) as f64;
            if size < best.0 {
                best = (size, coefficients, order);
            }
        }
        Predictor::quantize(&best.1[..best.2])
    }
}

/// Sets `window` to `len` factors, of which the first and last quarter fade.
fn set_window(window: &mut Vec<f32>, len: usize) {
    let fade_len = (len / 4).max(1);
    window.clear();
    window.extend((0..len).map(|index| {
        let distance = index.min(len - 1 - index);
        let position = ((distance as f32 + 0.5) / fade_len as f32).min(1.0);
        // This is close to a cosine.
        position * position * (3.0 - 2.0 * position)
    }));
}

/// Returns the sums of the products of all samples with those that are up to [`MAX_ORDER`] later.
fn autocorrelation(samples: &[f64]) -> [f64; MAX_ORDER + 1] {
    let mut sums = [0.0; MAX_ORDER + 1];
    let mut windows = samples.windows(MAX_ORDER + 1);
    for window in &mut windows {
        if let Some(window) = window.first_chunk::<{ MAX_ORDER + 1 }>() {
            for lag in 0..=MAX_ORDER {
                sums[lag] += window[0] * window[lag];
            }
        }
    }
    let end = &samples[samples.len().saturating_sub(MAX_ORDER)..];
    for (index, sample) in end.iter().enumerate() {
        for (sum, later) in sums.iter_mut().zip(&end[index..]) {
            *sum += sample * later;
        }
    }
    sums
}

/// Returns the largest integer that is not larger than the logarithm of `value` to base 2.
///
/// `value` must be positive, and neither subnormal nor infinite.
fn exponent(value: f64) -> i32 {
    (value.to_bits() >> 52) as i32 - 1023
}

/// Returns the logarithm of `value` to base 2 with an error of less than 1e-6.
///
/// Values that are not positive have the result for the smallest positive one.
pub(crate) fn log2(value: f64) -> f64 {
    let value = value.max(f64::MIN_POSITIVE);
    let exponent = exponent(value);
    let mantissa = f64::from_bits(value.to_bits() & ((1 << 52) - 1) | 1023 << 52);
    // The series is accurate around 1, so the mantissa is between 1/√2 and √2.
    let ratio = mantissa * core::f64::consts::FRAC_1_SQRT_2;
    let position = (ratio - 1.0) / (ratio + 1.0);
    let square = position * position;
    let series = 1.0 + square * (1.0 / 3.0 + square * (1.0 / 5.0 + square * (1.0 / 7.0)));
    f64::from(exponent) + 0.5 + 2.0 * position * series * core::f64::consts::LOG2_E
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logarithms() {
        for power in -40..40 {
            for part in 0..50 {
                let logarithm = f64::from(power) + f64::from(part) / 50.0;
                let value = power_of_two(logarithm);
                assert!((log2(value) - logarithm).abs() < 1e-6, "{logarithm}");
            }
        }
        assert!(log2(0.0) < -1000.0);
        assert!(log2(-1.0) < -1000.0);
    }

    fn power_of_two(value: f64) -> f64 {
        extern crate std;
        value.exp2()
    }
}
