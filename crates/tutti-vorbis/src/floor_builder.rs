//! Encoding of floors of type 1 (Vorbis I specification, section 7).

use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;

use crate::bit_reader::bit_width;
use crate::bit_writer::BitWriter;
use crate::codebook_builder::CodebookBuilder;
use crate::floor::{LineFloor, PointClass};

/// The number of points in a group.
const GROUP_LEN: usize = 8;
/// The factor of the heights, which are stored as 7 bits.
const MULTIPLIER: i32 = 2;
/// The number of codebooks: one for the first group of points, which has larger differences, and
/// one for the others.
const CODEBOOK_COUNT: usize = 2;

/// The floors of all blocks of one size.
#[derive(Debug)]
pub(crate) struct FloorBuilder {
    len: usize,
    positions: Vec<usize>,
    /// The index of the level for each point.
    levels: Vec<usize>,
    floor: LineFloor,
}

impl FloorBuilder {
    /// Creates a builder for spectra of `len` elements, with levels at the positions `centers`.
    pub(crate) fn new(len: usize, centers: &[usize]) -> Self {
        // The point in the middle of others comes before them, because it predicts them.
        let mut order = Vec::new();
        let mut ranges = VecDeque::new();
        ranges.push_back(0..centers.len());
        while let Some(range) = ranges.pop_front() {
            if !range.is_empty() {
                let middle = range.start + range.len() / 2;
                order.push(middle);
                ranges.extend([range.start..middle, middle + 1..range.end]);
            }
        }
        let mut positions = vec![0, len];
        positions.extend(order.iter().map(|&index| centers[index]));
        let mut levels = vec![0, centers.len() - 1];
        levels.extend(order);

        let point_count = positions.len() - 2;
        let mut groups = Vec::new();
        let mut classes = Vec::new();
        for start in (0..point_count).step_by(GROUP_LEN) {
            let point_count = GROUP_LEN.min(point_count - start);
            let codebook = usize::from(start > 0);
            let class = PointClass::with_codebook(point_count, codebook);
            let index = classes.iter().position(|other| *other == class);
            groups.push(index.unwrap_or(classes.len()));
            if index.is_none() {
                classes.push(class);
            }
        }
        let floor = LineFloor::new(groups, classes, MULTIPLIER, &positions)
            .expect("the positions of the points are different");
        Self {
            len,
            positions,
            levels,
            floor,
        }
    }

    /// Returns the heights to store for `levels` in decibels, and multiplies `curve` by the floor.
    pub(crate) fn encode(&self, levels: &[f32], curve: &mut [f32]) -> Vec<i32> {
        /// The distance of two adjacent values in the table of the specification, in decibels.
        const STEP: f32 = 0.546_875;
        let targets: Vec<_> = self
            .levels
            .iter()
            .map(|&index| {
                let height = 255.0 + levels[index] / STEP;
                ((height / MULTIPLIER as f32 + 0.5).max(0.0) as i32).min(255 / MULTIPLIER)
            })
            .collect();
        let heights = self.floor.encode_heights(&targets);
        self.floor.apply(&mut heights.clone(), curve);
        heights
    }

    /// Returns the counts for [`count`](Self::count), with all numbers that a codebook can contain
    /// if `initial` is not 0.
    pub(crate) fn initial_counts(initial: u64) -> [Vec<u64>; CODEBOOK_COUNT] {
        let len = if initial == 0 {
            0
        } else {
            256 / MULTIPLIER as usize
        };
        [(); CODEBOOK_COUNT].map(|()| vec![initial; len])
    }

    /// Counts the numbers that [`write_heights`](Self::write_heights) writes.
    pub(crate) fn count(
        &self,
        heights: &[i32],
        weight: u64,
        counts: &mut [Vec<u64>; CODEBOOK_COUNT],
    ) {
        for (index, &height) in heights[2..].iter().enumerate() {
            let counts = &mut counts[usize::from(index >= GROUP_LEN)];
            let height = height as usize;
            counts.resize(counts.len().max(height + 1), 0);
            counts[height] += weight;
        }
    }

    /// Writes the heights of a block (section 7.2.3).
    pub(crate) fn write_heights(
        &self,
        bits: &mut BitWriter,
        heights: &[i32],
        codebooks: &[CodebookBuilder],
    ) {
        let height_bits = bit_width(255 / MULTIPLIER as usize);
        for &height in &heights[..2] {
            bits.write(height as u32, height_bits);
        }
        for (index, &height) in heights[2..].iter().enumerate() {
            codebooks[usize::from(index >= GROUP_LEN)].write_number(bits, height as usize);
        }
    }

    /// Writes the configuration to the setup header (section 7.2.2), with the index of the first
    /// codebook.
    pub(crate) fn write(&self, bits: &mut BitWriter, first_codebook: usize) {
        bits.write(1, 16); // The type.
        self.floor.write_groups(bits, first_codebook);
        bits.write(MULTIPLIER as u32 - 1, 2);
        let position_bits = self.len.trailing_zeros();
        bits.write(position_bits, 4);
        for &position in &self.positions[2..] {
            bits.write(position as u32, position_bits);
        }
    }
}
