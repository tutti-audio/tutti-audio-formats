//! Reading of the values in a spectrum.

use crate::bit_reader::{BitReader, WORD_BITS};
use crate::header::GRANULE_LEN;
use crate::huffman_codes::{
    CODES_1, CODES_2, CODES_3, CODES_5, CODES_6, CODES_7, CODES_8, CODES_9, CODES_10, CODES_11,
    CODES_12, CODES_13, CODES_15, CODES_16, CODES_24, Codes, QUADS_0, QUADS_1,
};
use crate::side_info::Granule;
use alloc::vec;
use alloc::vec::Vec;

/// The number of bits that are decoded with one table access.
const TABLE_BITS: u32 = 9;
/// The largest value that has a code. Larger ones are stored with additional bits.
const MAX_CODE_VALUE: u16 = 15;

/// The maximum number of bits in the code of a pair, including the signs.
const MAX_PAIR_BITS: u32 = 19 + 2;

/// The number of additional bits of the tables from 16, all of which use one of two codes.
pub(crate) const EXTRA_BITS: [u32; 16] = [1, 2, 3, 4, 6, 8, 10, 13, 4, 5, 6, 7, 8, 9, 11, 13];

/// The different codes of pairs.
pub(crate) const PAIR_CODES: [Codes; 15] = [
    CODES_1, CODES_2, CODES_3, CODES_5, CODES_6, CODES_7, CODES_8, CODES_9, CODES_10, CODES_11,
    CODES_12, CODES_13, CODES_15, CODES_16, CODES_24,
];

/// A Huffman code.
#[derive(Debug)]
struct CodeTable {
    /// The length and the value of the code at the start of each sequence of `TABLE_BITS` bits, or
    /// a length of 0 if it is longer.
    short_codes: Vec<(u8, u8)>,
    /// The first bits, the length and the value of each code in ascending order.
    codes: Vec<(u32, u8, u8)>,
}

impl CodeTable {
    fn new(lens: Codes) -> Self {
        let mut codes = Vec::with_capacity(lens.len());
        let mut short_codes = vec![(0, 0); 1 << TABLE_BITS];
        let mut start = 0u32;
        for &(len, value) in lens {
            codes.push((start, len, value));
            if u32::from(len) <= TABLE_BITS {
                let first = (start >> (32 - TABLE_BITS)) as usize;
                let count = 1 << (TABLE_BITS - u32::from(len));
                short_codes[first..first + count].fill((len, value));
            }
            start = start.wrapping_add(1 << (32 - len));
        }
        debug_assert_eq!(start, 0, "the codes are complete");
        Self { short_codes, codes }
    }

    /// Returns the length and the value of the code at the start of `bits`.
    fn search(&self, bits: u32) -> (u8, u8) {
        let index = self.codes.partition_point(|&(start, ..)| start <= bits);
        let (_, len, value) = self.codes[index - 1];
        (len, value)
    }

    /// Takes a code from the start of `next`, and returns its value and the number of used bits.
    #[inline(always)]
    fn take(&self, next: &mut u64) -> (u8, u32) {
        let (mut len, mut value) = self.short_codes[(*next >> (u64::BITS - TABLE_BITS)) as usize];
        if len == 0 {
            (len, value) = self.search((*next >> 32) as u32);
        }
        *next <<= len;
        (value, len.into())
    }
}

/// The Huffman codes of all tables.
#[derive(Debug)]
pub(crate) struct HuffmanDecoder {
    /// The codes of pairs of values.
    pair_tables: Vec<CodeTable>,
    /// The codes that state which of four values are not zero.
    quad_tables: [CodeTable; 2],
}

impl HuffmanDecoder {
    pub(crate) fn new() -> Self {
        Self {
            pair_tables: PAIR_CODES.into_iter().map(CodeTable::new).collect(),
            quad_tables: [QUADS_0, QUADS_1].map(CodeTable::new),
        }
    }

    /// Reads the spectrum of a granule, which ends at the bit position `end`, and returns the
    /// number of values. The rest of `values` is zero.
    pub(crate) fn read(
        &self,
        bits: &mut BitReader<'_>,
        end: usize,
        granule: &Granule,
        values: &mut [i16; GRANULE_LEN],
    ) -> Result<usize, &'static str> {
        let mut start = 0;
        for (region, &number) in granule.tables.iter().enumerate() {
            let region_end = granule.region_ends.get(region).copied();
            let region_end = region_end.unwrap_or(GRANULE_LEN).min(granule.paired_len);
            let region = &mut values[start.min(region_end)..region_end];
            start = region_end.max(start);
            let (table, extra_bits) = match number {
                _ if region.is_empty() => continue,
                0 => {
                    region.fill(0);
                    continue;
                }
                4 | 14 => return Err("a granule has an invalid Huffman table"),
                1..4 => (number - 1, 0),
                5..14 => (number - 2, 0),
                15 => (12, 0),
                16..24 => (13, EXTRA_BITS[usize::from(number) - 16]),
                _ => (14, EXTRA_BITS[usize::from(number) - 16]),
            };
            let table = &self.pair_tables[usize::from(table)];
            // Reading several codes from one word is faster than reading the bytes for each.
            let mut next = bits.peek_word();
            let mut valid_bits = WORD_BITS;
            for pair in region.as_chunks_mut::<2>().0 {
                if valid_bits < MAX_PAIR_BITS {
                    next = bits.peek_word();
                    valid_bits = WORD_BITS;
                }
                let (codes, code_len) = table.take(&mut next);
                let codes = [codes >> 4, codes & 15].map(u16::from);
                if extra_bits > 0 && codes.contains(&MAX_CODE_VALUE) {
                    bits.skip(code_len);
                    for (output, mut value) in pair.iter_mut().zip(codes) {
                        if value == MAX_CODE_VALUE {
                            value += bits.read(extra_bits) as u16;
                        }
                        let (value, sign_len) = take_sign(&mut bits.peek_word(), value);
                        *output = value;
                        bits.skip(sign_len);
                    }
                    valid_bits = 0;
                    continue;
                }
                let (first, first_len) = take_sign(&mut next, codes[0]);
                let (second, second_len) = take_sign(&mut next, codes[1]);
                *pair = [first, second];
                let len = code_len + first_len + second_len;
                bits.skip(len);
                valid_bits -= len;
            }
        }
        if bits.position() > end {
            return Err("a granule has too few bits");
        }

        let table = &self.quad_tables[usize::from(granule.has_second_quad_table)];
        while start + 4 <= GRANULE_LEN && bits.position() < end {
            let mut next = bits.peek_word();
            let (code, mut len) = table.take(&mut next);
            let mut quad = [0; 4];
            for (index, output) in quad.iter_mut().enumerate() {
                let (value, sign_len) = take_sign(&mut next, u16::from(code >> (3 - index) & 1));
                *output = value;
                len += sign_len;
            }
            bits.skip(len);
            // Some encoders store a part of a group, which is ignored.
            if bits.position() > end {
                break;
            }
            values[start..start + 4].copy_from_slice(&quad);
            start += 4;
        }
        values[start..].fill(0);
        Ok(start)
    }
}

/// Takes the sign of a value from the start of `next`, and returns the signed value and the number of
/// used bits. A value of zero has no sign.
///
/// This has no branches, because the processor cannot predict the signs.
#[inline(always)]
fn take_sign(next: &mut u64, value: u16) -> (i16, u32) {
    let len = u32::from(value != 0);
    let mask = -(((*next >> 63) as u32 & len) as i16);
    *next <<= len;
    ((value as i16 ^ mask) - mask, len)
}
