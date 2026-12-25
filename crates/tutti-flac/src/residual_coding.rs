//! Choosing how the residual of a subframe is stored (RFC 9639, section 9.2.7).

use alloc::vec::Vec;

use crate::bit_writer::BitWriter;

/// The largest number of partitions is two to the power of this. The format allows more, but they
/// save at most about 0.2%.
const MAX_PARTITION_ORDER: u32 = 6;
/// The largest parameter that is stored in 4 bits.
const MAX_SHORT_PARAMETER: u32 = 14;
/// The largest parameter, which is stored in 5 bits.
const MAX_PARAMETER: u32 = 30;

/// Returns a residual as a number without a sign, which is small if the absolute value is.
#[inline(always)]
pub(crate) fn fold(residual: i32) -> u32 {
    (residual << 1 ^ residual >> 31).cast_unsigned()
}

/// The partitions of a residual and their parameters.
#[derive(Clone, Debug, Default)]
pub(crate) struct ResidualCoding {
    /// The number of partitions is two to the power of this.
    partition_order: u32,
    /// The Rice parameter of each partition.
    parameters: Vec<u32>,
    /// The size of the residual in bits.
    bit_count: u64,
}

/// Finds the smallest coding of a residual. This is a struct to reuse the allocations.
#[derive(Clone, Debug, Default)]
pub(crate) struct ResidualCoder {
    /// The size of each partition with each parameter, one partition after the other.
    sizes: Vec<u64>,
    parameters: Vec<u32>,
}

impl ResidualCoder {
    /// Finds the smallest coding.
    ///
    /// `residual` has the folded residuals of a block of `block_size` samples, except for the first
    /// ones, which are not predicted.
    pub(crate) fn choose(
        &mut self,
        residual: &[u32],
        block_size: usize,
        coding: &mut ResidualCoding,
    ) {
        let warm_up_len = block_size - residual.len();
        // Each partition has the same number of samples, and the first one at least one residual.
        let mut order = MAX_PARTITION_ORDER.min(block_size.trailing_zeros());
        while order > 0 && block_size >> order <= warm_up_len {
            order -= 1;
        }
        let partition_len = block_size >> order;
        let (first, rest) = residual.split_at(partition_len - warm_up_len);
        let partitions = || core::iter::once(first).chain(rest.chunks_exact(partition_len));

        // The best parameter is close to the logarithm of the mean. This is also true for joined
        // partitions, whose mean is between those of their parts.
        let (mut min, mut max) = (MAX_PARAMETER, 0);
        for partition in partitions() {
            let sum: u64 = partition.iter().map(|&value| u64::from(value)).sum();
            let mean = sum / partition.len() as u64;
            let log = mean.checked_ilog2().unwrap_or(0);
            min = min.min(log.saturating_sub(1));
            max = max.max((log + 1).min(MAX_PARAMETER));
        }
        let parameter_count = (max - min + 1) as usize;
        self.sizes.clear();
        for partition in partitions() {
            // Most sums fit in 32 bits, which needs half as many vectors.
            let bits = partition.iter().fold(0, |bits, value| bits | value);
            let is_short = u64::from(bits) * partition.len() as u64 <= u32::MAX.into();
            for parameter in min..=max {
                let values = partition.iter().map(|&value| value >> parameter);
                let upper = if is_short {
                    values.sum::<u32>().into()
                } else {
                    values.map(u64::from).sum::<u64>()
                };
                let size = partition.len() as u64 * u64::from(parameter + 1) + upper;
                self.sizes.push(size);
            }
        }

        coding.bit_count = u64::MAX;
        loop {
            self.parameters.clear();
            let mut bit_count = 0;
            for sizes in self.sizes.chunks_exact(parameter_count) {
                let sizes = sizes.iter().zip(min..);
                let (size, parameter) = sizes.min().expect("there is at least one parameter");
                bit_count += size;
                self.parameters.push(parameter);
            }
            let parameter_len = parameter_len(&self.parameters);
            bit_count += 2 + 4 + (u64::from(parameter_len) << order);
            if bit_count < coding.bit_count {
                coding.bit_count = bit_count;
                coding.partition_order = order;
                core::mem::swap(&mut coding.parameters, &mut self.parameters);
            }
            if order == 0 {
                break;
            }
            order -= 1;
            // Join each pair of partitions.
            for partition in 0..1 << order {
                for index in 0..parameter_count {
                    let first = 2 * partition * parameter_count + index;
                    self.sizes[partition * parameter_count + index] =
                        self.sizes[first] + self.sizes[first + parameter_count];
                }
            }
            self.sizes.truncate(parameter_count << order);
        }
    }
}

/// Returns the size of each parameter in bits.
fn parameter_len(parameters: &[u32]) -> u32 {
    let is_short = parameters
        .iter()
        .all(|&parameter| parameter <= MAX_SHORT_PARAMETER);
    if is_short { 4 } else { 5 }
}

impl ResidualCoding {
    /// Returns the size of the residual in bits.
    pub(crate) fn bit_count(&self) -> u64 {
        self.bit_count
    }

    /// Writes the residual that was passed to [`ResidualCoder::choose`].
    pub(crate) fn write(&self, residual: &[u32], block_size: usize, bits: &mut BitWriter<'_>) {
        let parameter_len = parameter_len(&self.parameters);
        bits.write((parameter_len - 4).into(), 2);
        bits.write(self.partition_order.into(), 4);
        let partition_len = block_size >> self.partition_order;
        let first_len = partition_len - (block_size - residual.len());
        let (first, rest) = residual.split_at(first_len);
        let partitions = core::iter::once(first).chain(rest.chunks_exact(partition_len));
        for (partition, &parameter) in partitions.zip(&self.parameters) {
            bits.write(parameter.into(), parameter_len);
            for &value in partition {
                bits.write_rice(value, parameter);
            }
        }
    }
}
