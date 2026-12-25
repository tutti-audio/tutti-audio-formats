//! Compression of one channel of a frame (RFC 9639, section 9.2).

use alloc::vec::Vec;

use crate::bit_writer::BitWriter;
use crate::linear_prediction::{Predictor, PredictorFinder, log2};
use crate::residual_coding::{ResidualCoder, ResidualCoding};

/// The maximum order of the fixed predictors.
const MAX_FIXED_ORDER: usize = 4;

/// How much is tried to make a subframe small.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Effort {
    /// The maximum order of linear predictors, or zero to only use the fixed ones.
    pub(crate) max_order: usize,
    /// Linear predictors are also fitted to the halves of a block, and so on up to this number of
    /// parts.
    pub(crate) max_part_count: usize,
}

/// How the samples of a subframe are stored.
#[derive(Clone, Copy, Debug, Default)]
enum Method {
    /// All samples have the same value.
    #[default]
    Constant,
    /// The samples are not compressed.
    Verbatim,
    /// The samples are predicted from this number of previous ones, with fixed coefficients.
    Fixed(usize),
    /// The samples are predicted with the given coefficients.
    Linear(Predictor),
}

/// A channel of a frame, and how it is stored.
#[derive(Clone, Debug, Default)]
pub(crate) struct Subframe {
    /// The samples without the wasted bits.
    samples: Vec<i32>,
    /// The number of bits per sample without the wasted ones.
    bits_per_sample: u32,
    /// The number of bits that are zero in every sample.
    wasted_bits: u32,
    method: Method,
    /// The folded differences of the samples and their prediction.
    residual: Vec<u32>,
    coding: ResidualCoding,
    /// The size in bits.
    bit_count: u64,
}

impl Subframe {
    /// Returns the samples to replace them. [`SubframeEncoder::encode`] must be called afterwards.
    pub(crate) fn samples_mut(&mut self) -> &mut Vec<i32> {
        &mut self.samples
    }

    /// Returns the size in bits.
    pub(crate) fn bit_count(&self) -> u64 {
        self.bit_count
    }

    pub(crate) fn write(&self, bits: &mut BitWriter<'_>) {
        let subframe_type = match self.method {
            Method::Constant => 0,
            Method::Verbatim => 1,
            Method::Fixed(order) => 8 + order,
            Method::Linear(predictor) => 31 + predictor.coefficients().len(),
        };
        bits.write(subframe_type as u64, 7);
        bits.write((self.wasted_bits > 0).into(), 1);
        if self.wasted_bits > 0 {
            bits.write(1, self.wasted_bits);
        }
        let warm_up_len = match self.method {
            Method::Constant => 1,
            Method::Verbatim => self.samples.len(),
            Method::Fixed(order) => order,
            Method::Linear(predictor) => predictor.coefficients().len(),
        };
        for &sample in &self.samples[..warm_up_len] {
            bits.write_signed(sample, self.bits_per_sample);
        }
        if let Method::Linear(predictor) = self.method {
            bits.write((predictor.precision - 1).into(), 4);
            bits.write(predictor.shift.into(), 5);
            for &coefficient in predictor.coefficients() {
                bits.write_signed(coefficient, predictor.precision);
            }
        }
        if let Method::Fixed(_) | Method::Linear(_) = self.method {
            self.coding.write(&self.residual, self.samples.len(), bits);
        }
    }
}

/// Finds the smallest way to store a subframe. This is a struct to reuse the allocations.
#[derive(Clone, Debug, Default)]
pub(crate) struct SubframeEncoder {
    predictor_finder: PredictorFinder,
    residual_coder: ResidualCoder,
    /// The residual and its coding of a method that may be better than the best one so far.
    residual: Vec<u32>,
    coding: ResidualCoding,
}

impl SubframeEncoder {
    /// Chooses how to store the samples of `subframe`, which have `bits_per_sample` bits.
    pub(crate) fn encode(&mut self, subframe: &mut Subframe, bits_per_sample: u32, effort: Effort) {
        let samples = &mut subframe.samples;
        let used_bits = samples.iter().fold(0, |used, &sample| used | sample);
        let first = samples[0];
        if samples.iter().all(|&sample| sample == first) {
            subframe.wasted_bits = 0;
            subframe.bits_per_sample = bits_per_sample;
            subframe.method = Method::Constant;
            subframe.bit_count = 8 + u64::from(bits_per_sample);
            return;
        }
        let wasted_bits = used_bits.trailing_zeros();
        if wasted_bits > 0 {
            for sample in samples.iter_mut() {
                *sample >>= wasted_bits;
            }
        }
        subframe.wasted_bits = wasted_bits;
        subframe.bits_per_sample = bits_per_sample - wasted_bits;
        subframe.method = Method::Verbatim;
        let header_len = u64::from(8 + wasted_bits);
        let bits_per_sample = u64::from(subframe.bits_per_sample);
        subframe.bit_count = header_len + bits_per_sample * samples.len() as u64;

        let max = subframe
            .samples
            .iter()
            .fold(0, |max, sample| sample.unsigned_abs().max(max));
        let order = fixed_order(&subframe.samples, max);
        if Predictor::fixed(order).residual(&subframe.samples, max, &mut self.residual) {
            let warm_up_len = order as u64 * bits_per_sample;
            self.try_method(subframe, Method::Fixed(order), header_len + warm_up_len);
        }
        if effort.max_order == 0 {
            return;
        }
        for part_count in 1..=effort.max_part_count {
            for part in 0..part_count {
                let predictor = self.predictor_finder.find(
                    &subframe.samples,
                    part,
                    part_count,
                    subframe.bits_per_sample,
                    effort.max_order,
                );
                if let Some(predictor) = predictor
                    && predictor.residual(&subframe.samples, max, &mut self.residual)
                {
                    let order = predictor.coefficients().len() as u64;
                    let warm_up_len = order * (bits_per_sample + u64::from(predictor.precision));
                    let len = header_len + warm_up_len + 4 + 5;
                    self.try_method(subframe, Method::Linear(predictor), len);
                }
            }
        }
    }

    /// Uses `method` for `subframe` if this is smaller.
    ///
    /// `self.residual` is its residual, and `len` the size of everything before that in bits.
    fn try_method(&mut self, subframe: &mut Subframe, method: Method, len: u64) {
        self.residual_coder
            .choose(&self.residual, subframe.samples.len(), &mut self.coding);
        let bit_count = len + self.coding.bit_count();
        if bit_count < subframe.bit_count {
            subframe.bit_count = bit_count;
            subframe.method = method;
            core::mem::swap(&mut subframe.residual, &mut self.residual);
            core::mem::swap(&mut subframe.coding, &mut self.coding);
        }
    }
}

/// Returns the order of the fixed predictor that probably needs the fewest bits.
///
/// No sample may have a larger absolute value than `max`.
fn fixed_order(samples: &[i32], max: u32) -> usize {
    // Each section has its own logarithm of the mean, because each partition will have its own
    // parameter. Otherwise, a loud section would decide for all.
    const SECTION_LEN: usize = 256;
    // Each order at most doubles the values, so 32 bits are enough for the sums of a section.
    let is_short = u64::from(max) * ((SECTION_LEN as u64) << MAX_FIXED_ORDER) <= u32::MAX.into();
    let mut sizes = [0.0; MAX_FIXED_ORDER + 1];
    for start in (0..samples.len()).step_by(SECTION_LEN) {
        let end = samples.len().min(start + SECTION_LEN + MAX_FIXED_ORDER);
        let section = &samples[start..end];
        let mut sums = [0.0; MAX_FIXED_ORDER + 1];
        if is_short {
            let mut short_sums = [0u32; MAX_FIXED_ORDER + 1];
            for samples in section.array_windows() {
                let differences = differences(*samples);
                for (sum, value) in short_sums.iter_mut().zip(differences) {
                    *sum += value.unsigned_abs();
                }
            }
            sums = short_sums.map(f64::from);
        } else {
            for samples in section.array_windows() {
                let differences = differences(samples.map(i64::from));
                for (sum, value) in sums.iter_mut().zip(differences) {
                    *sum += value.unsigned_abs() as f64;
                }
            }
        }
        let len = section.len() as f64;
        for (size, sum) in sizes.iter_mut().zip(sums) {
            *size += len * log2(1.0 + sum / len);
        }
    }
    let max_order = MAX_FIXED_ORDER.min(samples.len() - 1);
    (1..=max_order).fold(0, |best, order| {
        if sizes[order] < sizes[best] {
            order
        } else {
            best
        }
    })
}

/// Returns the difference of the last sample and its prediction for each fixed predictor.
#[inline(always)]
fn differences<T: Copy + core::ops::Sub<Output = T>>([a, b, c, d, e]: [T; 5]) -> [T; 5] {
    let first = [b - a, c - b, d - c, e - d];
    let second = [
        first[1] - first[0],
        first[2] - first[1],
        first[3] - first[2],
    ];
    let third = [second[1] - second[0], second[2] - second[1]];
    [e, first[3], second[2], third[1], third[1] - third[0]]
}
