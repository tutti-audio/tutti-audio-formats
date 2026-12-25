//! Writing of the values in a spectrum.

use alloc::boxed::Box;

use crate::bands::{Bands, long_band_start};
use crate::bit_writer::BitWriter;
use crate::header::{GRANULE_LEN, Header};
use crate::huffman::{EXTRA_BITS, PAIR_CODES};
use crate::huffman_codes::{Codes, QUADS_0, QUADS_1};
use crate::side_info::{BlockType, Granule};

/// The largest value that has a code. Larger ones are stored with additional bits.
const MAX_CODE_VALUE: u16 = 15;
/// The largest value that can be stored.
pub(crate) const MAX_VALUE: u16 = MAX_CODE_VALUE + (1 << 13) - 1;
/// The number of different codes of pairs. This is also a common size of vector registers.
const CODE_COUNT: usize = 16;
/// The length that stands for a pair that a code does not have.
const NO_CODE: u32 = 1 << 16;

/// The tables without additional bits that can store values up to the index.
const TABLES: [&[u8]; 16] = [
    &[0],
    &[1, 2, 3],
    &[2, 3],
    &[5, 6],
    &[7, 8, 9],
    &[7, 8, 9],
    &[10, 11, 12],
    &[10, 11, 12],
    &[13, 15],
    &[13, 15],
    &[13, 15],
    &[13, 15],
    &[13, 15],
    &[13, 15],
    &[13, 15],
    &[13, 15],
];

/// The Huffman codes of all tables, by the values.
#[derive(Debug)]
pub(crate) struct HuffmanEncoder {
    /// The number of bits for each pair with every code, including the signs.
    lens: Box<[[u32; CODE_COUNT]; 256]>,
    /// The bits of each pair, without the signs, and their number.
    pairs: Box<[[(u32, u32); 256]; 15]>,
    /// The bits of each group of four values, without the signs, and their number.
    quads: [[(u32, u32); 16]; 2],
}

/// The number of bits of a spectrum and how it is stored.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Division {
    pub(crate) bit_count: usize,
    pub(crate) paired_len: usize,
    pub(crate) tables: [u8; 3],
    /// The numbers of bands in the first two regions, if they can be chosen.
    pub(crate) region_bands: [usize; 2],
    pub(crate) region_ends: [usize; 2],
    pub(crate) has_second_quad_table: bool,
}

/// Returns the bits and the length of each code in a table.
fn codes<const LEN: usize>(codes: Codes) -> [(u32, u32); LEN] {
    let mut output = [(0, 0); LEN];
    let mut start = 0u32;
    for &(len, value) in codes {
        output[usize::from(value)] = (start >> (32 - len), len.into());
        start = start.wrapping_add(1 << (32 - len));
    }
    output
}

/// Returns the index of the code of a table, and its number of additional bits.
fn code_of(table: u8) -> (usize, u32) {
    match table {
        0..4 => (usize::from(table).saturating_sub(1), 0),
        4..14 => (usize::from(table) - 2, 0),
        14 | 15 => (12, 0),
        16..24 => (13, EXTRA_BITS[usize::from(table) - 16]),
        _ => (14, EXTRA_BITS[usize::from(table) - 16]),
    }
}

impl HuffmanEncoder {
    pub(crate) fn new() -> Self {
        let pairs = Box::new(PAIR_CODES.map(codes));
        let mut lens = Box::new([[NO_CODE; CODE_COUNT]; 256]);
        for (values, lens) in lens.iter_mut().enumerate() {
            let sign_count = u32::from(values >> 4 != 0) + u32::from(values & 15 != 0);
            for (code, output) in pairs.iter().zip(lens) {
                if code[values].1 > 0 {
                    *output = code[values].1 + sign_count;
                }
            }
        }
        Self {
            lens,
            pairs,
            quads: [QUADS_0, QUADS_1].map(codes),
        }
    }

    /// Finds the shortest way to store the absolute values of a spectrum.
    pub(crate) fn divide(
        &self,
        values: &[u16; GRANULE_LEN],
        header: &Header,
        block_type: BlockType,
    ) -> Division {
        let mut end = values
            .iter()
            .rposition(|&value| value != 0)
            .map_or(0, |index| (index + 2) & !1);
        // Small values at the end are stored in groups of four.
        let mut quad_lens = [0; 2];
        while end >= 4 {
            let quad = &values[end - 4..end];
            if quad.iter().any(|&value| value > 1) {
                break;
            }
            let index = quad
                .iter()
                .fold(0, |index, &value| index << 1 | usize::from(value));
            for (len, codes) in quad_lens.iter_mut().zip(&self.quads) {
                *len += codes[index].1 + index.count_ones();
            }
            end -= 4;
        }
        let has_second_quad_table = quad_lens[1] < quad_lens[0];
        let mut division = Division {
            bit_count: quad_lens[0].min(quad_lens[1]) as usize,
            paired_len: end,
            has_second_quad_table,
            ..Division::default()
        };

        // The sums up to the start of each long band. In other blocks, the first border is fixed.
        let mut starts = [0; 24];
        let count = if block_type == BlockType::Long {
            for (band, start) in starts.iter_mut().enumerate() {
                *start = long_band_start(header, band).min(end);
            }
            23
        } else {
            let first_end = Granule::first_region_end(header, block_type);
            starts[1] = first_end.min(end);
            starts[2] = end;
            3
        };
        let mut sums = [[0; CODE_COUNT]; 24];
        let mut maxima = [0; 24];
        let mut large_counts = [0; 24];
        for band in 1..count {
            let mut sum = sums[band - 1];
            let (mut max, mut large_count) = (0, 0);
            for &[first, second] in values[starts[band - 1]..starts[band]].as_chunks().0 {
                let codes = first.min(MAX_CODE_VALUE) << 4 | second.min(MAX_CODE_VALUE);
                for (sum, len) in sum.iter_mut().zip(&self.lens[usize::from(codes)]) {
                    *sum += len;
                }
                max = max.max(first).max(second);
                large_count += u32::from(first >= MAX_CODE_VALUE);
                large_count += u32::from(second >= MAX_CODE_VALUE);
            }
            sums[band] = sum;
            maxima[band] = max;
            large_counts[band] = large_counts[band - 1] + large_count;
        }
        // Returns the best table for the bands of a region, and its number of bits.
        let region = |start: usize, end: usize| {
            let max = maxima[start + 1..=end].iter().copied().max().unwrap_or(0);
            let len = |table: u8| {
                let (code, extra_bits) = code_of(table);
                let large_count = large_counts[end] - large_counts[start];
                (
                    sums[end][code] - sums[start][code] + large_count * extra_bits,
                    table,
                )
            };
            match TABLES.get(usize::from(max)) {
                Some([0]) => (0, 0),
                Some(tables) => tables
                    .iter()
                    .map(|&table| len(table))
                    .min()
                    .unwrap_or((0, 0)),
                None => {
                    let extra = max - MAX_CODE_VALUE;
                    let tables = [16..24, 24..32].map(|tables| {
                        let table = tables.clone().find(|&table| extra >> code_of(table).1 == 0);
                        len(table.unwrap_or(tables.end - 1))
                    });
                    tables[0].min(tables[1])
                }
            }
        };
        if block_type != BlockType::Long {
            let regions = [region(0, 1), region(1, 2)];
            division.tables = [regions[0].1, regions[1].1, 0];
            division.region_ends = [Granule::first_region_end(header, block_type), GRANULE_LEN];
            division.bit_count += (regions[0].0 + regions[1].0) as usize;
            return division;
        }
        let mut best = u32::MAX;
        // More bands than those with values make no difference.
        let used_count = starts.iter().take_while(|&&start| start < end).count();
        for first in 1..=16.min(used_count.max(1)) {
            let first_region = region(0, first);
            if first_region.0 >= best {
                break;
            }
            for second in first + 1..=(first + 8).min(22) {
                let second_region = region(first, second);
                let third_region = region(second, 22);
                let len = first_region.0 + second_region.0 + third_region.0;
                if len < best {
                    best = len;
                    division.tables = [first_region.1, second_region.1, third_region.1];
                    division.region_bands = [first, second - first];
                }
                if second >= used_count {
                    break;
                }
            }
        }
        let [first, second] = division.region_bands;
        division.region_ends = [first, first + second].map(|band| long_band_start(header, band));
        division.bit_count += best as usize;
        division
    }

    /// Writes a spectrum. `is_negative` returns the sign of the value at an index.
    pub(crate) fn write(
        &self,
        bits: &mut BitWriter,
        values: &[u16; GRANULE_LEN],
        granule: &Granule,
        is_negative: impl Fn(usize) -> bool,
    ) {
        let mut start = 0;
        for (region, &table) in granule.tables.iter().enumerate() {
            let end = granule
                .region_ends
                .get(region)
                .copied()
                .unwrap_or(GRANULE_LEN);
            let end = end.min(granule.paired_len);
            let (code, extra_bits) = code_of(table);
            for index in (start..end).step_by(2) {
                if table == 0 {
                    break;
                }
                let pair = [values[index], values[index + 1]];
                let codes = pair.map(|value| usize::from(value.min(MAX_CODE_VALUE)));
                let (code, len) = self.pairs[code][codes[0] << 4 | codes[1]];
                bits.write(code, len);
                for (index, value) in (index..).zip(pair) {
                    if extra_bits > 0 && value >= MAX_CODE_VALUE {
                        bits.write((value - MAX_CODE_VALUE).into(), extra_bits);
                    }
                    if value != 0 {
                        bits.write_flag(is_negative(index));
                    }
                }
            }
            start = end.max(start);
        }
        let end = values
            .iter()
            .rposition(|&value| value != 0)
            .map_or(0, |index| index + 1);
        let quads = &self.quads[usize::from(granule.has_second_quad_table)];
        for start in (granule.paired_len..end).step_by(4) {
            let quad = &values[start..start + 4];
            let index = quad
                .iter()
                .fold(0, |index, &value| index << 1 | usize::from(value));
            let (code, len) = quads[index];
            bits.write(code, len);
            for (index, &value) in (start..).zip(quad) {
                if value != 0 {
                    bits.write_flag(is_negative(index));
                }
            }
        }
    }
}

/// Returns the bands of a granule without mixed blocks.
pub(crate) fn bands(header: &Header, block_type: BlockType) -> Bands {
    Bands::new(header, block_type == BlockType::Short, false)
}
