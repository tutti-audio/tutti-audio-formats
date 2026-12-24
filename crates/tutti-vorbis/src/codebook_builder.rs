//! Creation of codebooks for the numbers of a file (Vorbis I specification, section 3).

use alloc::collections::BinaryHeap;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Reverse;

use crate::bit_reader::bit_width;
use crate::bit_writer::BitWriter;
use crate::codebook::{SYNC_PATTERN, assign_codes};

/// The maximum length of a code. The format allows 32 bits.
const MAX_CODE_LEN: u8 = 24;

/// The vectors of a codebook: all combinations of the multiples of `step` from `-radius * step` to
/// `radius * step`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lattice {
    pub(crate) radius: i32,
    pub(crate) step: i32,
    pub(crate) dimensions: usize,
}

impl Lattice {
    /// Returns the number of different values of an element.
    fn value_count(self) -> usize {
        2 * self.radius as usize + 1
    }

    pub(crate) fn entry_count(self) -> usize {
        self.value_count().pow(self.dimensions as u32)
    }

    /// Returns the number of the vector with the elements `values * step`.
    pub(crate) fn number(self, values: impl DoubleEndedIterator<Item = i32>) -> usize {
        values.rev().fold(0, |number, value| {
            number * self.value_count() + (value + self.radius) as usize
        })
    }
}

/// A codebook whose code lengths fit how often each number occurs.
#[derive(Debug)]
pub(crate) struct CodebookBuilder {
    dimensions: usize,
    lattice: Option<Lattice>,
    /// The length of the code of each number, or 0 if it is not used.
    lens: Vec<u8>,
    /// The code of each number, with the first bit as the least significant.
    codes: Vec<u32>,
}

impl CodebookBuilder {
    /// Creates a codebook for numbers that occur `counts` times.
    pub(crate) fn new(dimensions: usize, counts: &[u32]) -> Self {
        let lens = code_lens(counts);
        let mut codes = vec![0; lens.len()];
        for (code, entry) in assign_codes(&lens).expect("the lengths are those of a complete tree")
        {
            codes[entry.number as usize] = code.reverse_bits();
        }
        Self {
            dimensions,
            lattice: None,
            lens,
            codes,
        }
    }

    /// Creates a codebook for the vectors of `lattice`.
    pub(crate) fn with_lattice(lattice: Lattice, counts: &[u32]) -> Self {
        Self {
            lattice: Some(lattice),
            ..Self::new(lattice.dimensions, counts)
        }
    }

    /// Writes the code of a number that was counted.
    pub(crate) fn write_number(&self, bits: &mut BitWriter, number: usize) {
        debug_assert!(self.lens[number] > 0);
        bits.write(self.codes[number], self.lens[number].into());
    }

    /// Writes the codebook to the setup header (section 3.2.1).
    pub(crate) fn write(&self, bits: &mut BitWriter) {
        bits.write(SYNC_PATTERN, 24);
        bits.write(self.dimensions as u32, 16);
        bits.write(self.lens.len() as u32, 24);
        bits.write_flag(false); // The lengths are not in ascending order.
        let has_unused = self.lens.contains(&0);
        bits.write_flag(has_unused);
        for &len in &self.lens {
            if has_unused {
                bits.write_flag(len > 0);
            }
            if len > 0 {
                bits.write(u32::from(len) - 1, 5);
            }
        }
        let Some(lattice) = self.lattice else {
            bits.write(0, 4);
            return;
        };
        bits.write(1, 4);
        bits.write(pack_integer(-lattice.radius * lattice.step), 32);
        bits.write(pack_integer(lattice.step), 32);
        let value_bits = bit_width(lattice.value_count() - 1);
        bits.write(value_bits - 1, 4);
        bits.write_flag(false); // The elements do not depend on the previous ones.
        for value in 0..lattice.value_count() {
            bits.write(value as u32, value_bits);
        }
    }

    /// Returns the size of the codebook and all codes in bits.
    pub(crate) fn cost(&self, counts: &[u32]) -> u64 {
        let codes = self.lens.iter().zip(counts);
        let codes: u64 = codes
            .map(|(&len, &count)| u64::from(len) * u64::from(count))
            .sum();
        let used = self.lens.iter().filter(|&&len| len > 0).count();
        codes + (70 + self.lens.len() + 5 * used) as u64
    }
}

/// Returns the lengths of a Huffman code. Numbers that do not occur have the length 0.
///
/// There are at least two codes, because not all decoders accept a codebook with one.
fn code_lens(counts: &[u32]) -> Vec<u8> {
    let mut counts: Vec<u64> = counts.iter().copied().map(u64::from).collect();
    counts.resize(counts.len().max(2), 0);
    while counts.iter().filter(|&&count| count > 0).count() < 2 {
        let unused = counts.iter_mut().find(|count| **count == 0);
        *unused.expect("there are at least two numbers") = 1;
    }
    loop {
        let lens = unlimited_code_lens(&counts);
        if lens.iter().all(|&len| len <= MAX_CODE_LEN) {
            return lens;
        }
        // Counts that are more similar have shorter codes.
        for count in counts.iter_mut().filter(|count| **count > 0) {
            *count = count.div_ceil(2);
        }
    }
}

fn unlimited_code_lens(counts: &[u64]) -> Vec<u8> {
    // The numbers come first, followed by the nodes that join two others.
    let mut parents = vec![0; counts.len()];
    let mut nodes: BinaryHeap<_> = counts
        .iter()
        .enumerate()
        .filter(|&(_, &count)| count > 0)
        .map(|(number, &count)| Reverse((count, number)))
        .collect();
    while let (Some(Reverse((first_count, first))), Some(Reverse((second_count, second)))) =
        (nodes.pop(), nodes.pop())
    {
        let parent = parents.len();
        parents.push(parent);
        (parents[first], parents[second]) = (parent, parent);
        if nodes.is_empty() {
            break;
        }
        nodes.push(Reverse((first_count + second_count, parent)));
    }
    let mut depths = vec![0u8; parents.len()];
    for node in (0..parents.len() - 1).rev() {
        if node >= counts.len() || counts[node] > 0 {
            depths[node] = depths[parents[node]].saturating_add(1);
        }
    }
    depths.truncate(counts.len());
    depths
}

/// Converts an integer to the floating-point format of the setup header (section 9.2.2).
fn pack_integer(value: i32) -> u32 {
    const EXPONENT_BIAS: u32 = 788;
    debug_assert!(value.unsigned_abs() < 1 << 21);
    u32::from(value < 0) << 31 | EXPONENT_BIAS << 21 | value.unsigned_abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of the Fibonacci sequence have the longest codes.
    #[test]
    fn longest_codes() {
        let mut counts = vec![1u32, 1];
        while counts.len() < 40 {
            counts.push(counts[counts.len() - 1] + counts[counts.len() - 2]);
        }
        let lens = code_lens(&counts);
        assert!(lens.iter().all(|len| (1..=MAX_CODE_LEN).contains(len)));
        // The codes are not longer than necessary: no code is unused.
        let used: u32 = lens.iter().map(|&len| 1 << (MAX_CODE_LEN - len)).sum();
        assert_eq!(used, 1 << MAX_CODE_LEN);
    }

    /// Some decoders do not accept a codebook with fewer than two codes.
    #[test]
    fn fewest_codes() {
        for counts in [&[][..], &[5], &[0, 0, 0], &[0, 9, 0]] {
            let lens = code_lens(counts);
            assert_eq!(lens.iter().filter(|&&len| len == 1).count(), 2);
            assert!(lens.iter().all(|&len| len <= 1));
        }
    }

    /// The code with the smallest size for these counts, which is known from their entropy.
    #[test]
    fn best_codes() {
        assert_eq!(code_lens(&[8, 1, 0, 4, 1, 2]), [1, 4, 0, 2, 4, 3]);
    }
}
