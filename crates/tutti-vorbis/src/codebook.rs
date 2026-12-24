//! Codebooks, which store the codes of numbers and vectors (Vorbis I specification, section 3).

use crate::bit_reader::{BitReader, EndOfPacket, WORD_BITS, bit_width};
#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;
use crate::setup::SetupError;
use alloc::vec;
use alloc::vec::Vec;

/// The bytes at the start of every codebook.
pub(crate) const SYNC_PATTERN: u32 = 0x56_4342;
/// The maximum number of codes and of vector elements in all codebooks of a file.
///
/// A codebook of a few bytes can state any size, so this limits the memory. The codebooks of
/// `libvorbis` have fewer than 200 000.
pub(crate) const MAX_TOTAL_LEN: usize = 1 << 22;
/// The maximum length of the codes that are found with one table lookup.
const MAX_TABLE_BITS: u32 = 10;

/// A set of codes for the numbers from 0, each of which can also stand for a vector.
#[derive(Debug)]
pub(crate) struct Codebook {
    dimensions: usize,
    entry_count: usize,
    /// The code at the start of each sequence of bits, or 0 length if it is longer than the index.
    table: Vec<TableEntry>,
    /// The used codes in ascending order, starting at the most significant bit.
    codes: Vec<u32>,
    /// The number and the length of each element of `codes`.
    entries: Vec<TableEntry>,
    /// The vectors of all numbers, or empty if the codebook has none.
    vectors: Vec<f32>,
    has_vectors: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TableEntry {
    pub(crate) number: u32,
    /// The number of bits in the code.
    len: u32,
}

impl Codebook {
    /// Reads a codebook from the setup header (section 3.2.1).
    ///
    /// Its size is subtracted from `remaining_len`.
    pub(crate) fn read(
        bits: &mut BitReader<'_>,
        remaining_len: &mut usize,
    ) -> Result<Self, SetupError> {
        if bits.read(24)? != SYNC_PATTERN {
            return Err(SetupError::Invalid("a codebook is missing"));
        }
        let dimensions = bits.read_index(16)?;
        let entry_count = bits.read_index(24)?;
        if dimensions == 0 {
            return Err(SetupError::Invalid("a codebook has no dimensions"));
        }
        reduce(remaining_len, entry_count)?;
        let lens = read_code_lens(bits, entry_count)?;
        let entries = assign_codes(&lens)?;

        let vectors = match bits.read(4)? {
            0 => None,
            lookup_type @ (1 | 2) => {
                let len = entry_count.saturating_mul(dimensions);
                reduce(remaining_len, len)?;
                Some(read_vectors(bits, lookup_type, entry_count, dimensions)?)
            }
            _ => return Err(SetupError::Invalid("a codebook has an unknown type")),
        };
        Ok(Self {
            dimensions,
            entry_count,
            table: build_table(&entries),
            codes: entries.iter().map(|&(code, _)| code).collect(),
            entries: entries.into_iter().map(|(_, entry)| entry).collect(),
            has_vectors: vectors.is_some(),
            vectors: vectors.unwrap_or_default(),
        })
    }

    /// Returns the number of elements in each vector.
    pub(crate) fn dimensions(&self) -> usize {
        self.dimensions
    }

    /// Returns the number of codes, including unused ones.
    pub(crate) fn entry_count(&self) -> usize {
        self.entry_count
    }

    /// Returns whether the numbers stand for vectors.
    pub(crate) fn has_vectors(&self) -> bool {
        self.has_vectors
    }

    /// Reads one code, and returns its number.
    #[inline]
    pub(crate) fn read_number(&self, bits: &mut BitReader<'_>) -> Result<usize, EndOfPacket> {
        let next = bits.peek();
        let mut entry = self.table[next as usize & (self.table.len() - 1)];
        if entry.len == 0 {
            entry = self.find_long_code(next)?;
        }
        bits.skip(entry.len)?;
        Ok(entry.number as usize)
    }

    /// Returns the code at the start of `next`, if it is not in the table.
    #[cold]
    fn find_long_code(&self, next: u32) -> Result<TableEntry, EndOfPacket> {
        // Every sequence of bits starts with a code, which is the last one that is not larger.
        let index = self
            .codes
            .partition_point(|&code| code <= next.reverse_bits());
        index
            .checked_sub(1)
            .and_then(|index| self.entries.get(index))
            .copied()
            .ok_or(EndOfPacket)
    }

    /// Reads one code, and returns its vector. The codebook must have vectors.
    #[inline]
    pub(crate) fn read_vector(&self, bits: &mut BitReader<'_>) -> Result<&[f32], EndOfPacket> {
        let start = self.read_number(bits)? * self.dimensions;
        Ok(&self.vectors[start..start + self.dimensions])
    }

    /// Reads a vector for each element of `sums`, and adds it. The codebook must have vectors with
    /// `N` elements.
    #[inline]
    pub(crate) fn add_vectors<const N: usize>(
        &self,
        bits: &mut BitReader<'_>,
        sums: &mut [[f32; N]],
    ) -> Result<(), EndOfPacket> {
        debug_assert_eq!(self.dimensions, N);
        let vectors = self.vectors.as_chunks::<N>().0;
        // Reading several codes from one word is faster than reading the bytes for each.
        let mut word = bits.peek_word();
        let mut valid_bits = WORD_BITS;
        for sum in sums {
            if valid_bits < u32::BITS {
                word = bits.peek_word();
                valid_bits = WORD_BITS;
            }
            let mut entry = self.table[word as usize & (self.table.len() - 1)];
            if entry.len == 0 {
                entry = self.find_long_code(word as u32)?;
            }
            bits.skip(entry.len)?;
            word >>= entry.len;
            valid_bits -= entry.len;
            for (sum, element) in sum.iter_mut().zip(&vectors[entry.number as usize]) {
                *sum += element;
            }
        }
        Ok(())
    }
}

fn reduce(remaining_len: &mut usize, len: usize) -> Result<(), SetupError> {
    *remaining_len = remaining_len
        .checked_sub(len)
        .ok_or(SetupError::Unsupported("the codebooks are too large"))?;
    Ok(())
}

/// Reads the length of the code of each number. Unused numbers have the length 0.
fn read_code_lens(bits: &mut BitReader<'_>, entry_count: usize) -> Result<Vec<u8>, SetupError> {
    let mut lens = Vec::new();
    let is_ordered = bits.read_flag()?;
    if is_ordered {
        let mut len = bits.read(5)? as u8 + 1;
        while lens.len() < entry_count {
            let count = bits.read_index(bit_width(entry_count - lens.len()))?;
            if len > 32 || count > entry_count - lens.len() {
                return Err(SetupError::Invalid("a codebook has invalid code lengths"));
            }
            lens.resize(lens.len() + count, len);
            len += 1;
        }
    } else {
        let has_unused = bits.read_flag()?;
        for _ in 0..entry_count {
            let is_used = !has_unused || bits.read_flag()?;
            lens.push(if is_used { bits.read(5)? as u8 + 1 } else { 0 });
        }
    }
    Ok(lens)
}

/// Returns the code of each used number, in ascending order.
///
/// Each number has the lowest code that is available, in the order of the numbers. The first bit of
/// a code is its most significant bit.
pub(crate) fn assign_codes(lens: &[u8]) -> Result<Vec<(u32, TableEntry)>, SetupError> {
    let mut entries = Vec::with_capacity(lens.len());
    // The available codes, of which there is at most one of each length. All others start with one
    // of them.
    let mut available = [None; 33];
    available[0] = Some(0u32);
    for (number, &len) in lens.iter().enumerate() {
        if len == 0 {
            continue;
        }
        let len = usize::from(len);
        let prefix_len = (0..=len)
            .rev()
            .find(|&prefix_len| available[prefix_len].is_some())
            .ok_or(SetupError::Invalid("a codebook has too many codes"))?;
        let code = available[prefix_len].take().unwrap_or_default();
        let longer_lens = prefix_len + 1..=len;
        for (available, longer) in available[longer_lens.clone()].iter_mut().zip(longer_lens) {
            *available = Some(code | 1 << (32 - longer));
        }
        let entry = TableEntry {
            number: number as u32,
            len: len as u32,
        };
        entries.push((code, entry));
    }
    match entries[..] {
        // A codebook with one code is valid, although a second code is available.
        [] | [(_, TableEntry { len: 1, .. })] => {}
        _ if available.iter().any(Option::is_some) => {
            return Err(SetupError::Invalid("a codebook has too few codes"));
        }
        _ => {}
    }
    entries.sort_unstable_by_key(|&(code, _)| code);
    Ok(entries)
}

/// Returns the entry for each value of the next bits, up to the length of the longest code.
fn build_table(entries: &[(u32, TableEntry)]) -> Vec<TableEntry> {
    if let [(_, entry)] = entries {
        // The bit can have any value.
        return vec![*entry];
    }
    let bits = entries.iter().map(|(_, entry)| entry.len).max();
    let bits = bits.unwrap_or(0).min(MAX_TABLE_BITS);
    let mut table = vec![TableEntry::default(); 1 << bits];
    for (code, entry) in entries.iter().filter(|(_, entry)| entry.len <= bits) {
        // The table is indexed with the first bit as the least significant.
        for slot in table
            .iter_mut()
            .skip(code.reverse_bits() as usize)
            .step_by(1 << entry.len)
        {
            *slot = *entry;
        }
    }
    table
}

/// Reads the vectors of all numbers.
fn read_vectors(
    bits: &mut BitReader<'_>,
    lookup_type: u32,
    entry_count: usize,
    dimensions: usize,
) -> Result<Vec<f32>, SetupError> {
    let minimum = unpack_float(bits.read(32)?);
    let step = unpack_float(bits.read(32)?);
    let value_bits = bits.read(4)? + 1;
    let is_cumulative = bits.read_flag()?;
    let value_count = if lookup_type == 1 {
        lattice_value_count(entry_count, dimensions)
    } else {
        entry_count * dimensions
    };
    let mut values = Vec::new();
    for _ in 0..value_count {
        values.push(bits.read(value_bits)? as f32 * step + minimum);
    }

    let mut vectors = Vec::with_capacity(entry_count * dimensions);
    for number in 0..entry_count {
        let mut previous = 0.0;
        let mut lattice_index = number;
        for dimension in 0..dimensions {
            let index = if lookup_type == 1 {
                let index = lattice_index % value_count;
                lattice_index /= value_count;
                index
            } else {
                number * dimensions + dimension
            };
            let element = values[index] + previous;
            if is_cumulative {
                previous = element;
            }
            vectors.push(element);
        }
    }
    Ok(vectors)
}

/// Returns the largest number whose power of `dimensions` is at most `entry_count` (section
/// 9.2.3).
fn lattice_value_count(entry_count: usize, dimensions: usize) -> usize {
    if dimensions == 1 {
        return entry_count;
    }
    let is_in_range = |count: usize| {
        u32::try_from(dimensions)
            .ok()
            .and_then(|dimensions| count.checked_pow(dimensions))
            .is_some_and(|power| power <= entry_count)
    };
    (1..).take_while(|&count| is_in_range(count)).count()
}

/// Converts a number in the floating-point format of the setup header (section 9.2.2).
fn unpack_float(value: u32) -> f32 {
    let mantissa = f64::from(value & 0x1F_FFFF);
    let exponent = (value >> 21 & 0x3FF) as i32 - 788;
    let magnitude = mantissa * f64::from(exponent).exp2();
    (if value >> 31 != 0 {
        -magnitude
    } else {
        magnitude
    }) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in section 3.2.1 of the specification.
    #[test]
    fn codes() {
        let entries = assign_codes(&[2, 4, 4, 4, 4, 2, 3, 3]).unwrap();
        let codes: Vec<_> = entries
            .iter()
            .map(|(code, entry)| (entry.number, code >> (32 - entry.len), entry.len))
            .collect();
        let expected = [
            (0, 0b00, 2),
            (1, 0b0100, 4),
            (2, 0b0101, 4),
            (3, 0b0110, 4),
            (4, 0b0111, 4),
            (5, 0b10, 2),
            (6, 0b110, 3),
            (7, 0b111, 3),
        ];
        assert_eq!(codes, expected);
    }

    fn codebook(lens: &[u8]) -> Codebook {
        let entries = assign_codes(lens).unwrap();
        Codebook {
            dimensions: 1,
            entry_count: lens.len(),
            table: build_table(&entries),
            codes: entries.iter().map(|&(code, _)| code).collect(),
            entries: entries.into_iter().map(|(_, entry)| entry).collect(),
            vectors: Vec::new(),
            has_vectors: false,
        }
    }

    /// The only code of a codebook is one bit with any value (erratum in section 3.2.1).
    #[test]
    fn single_code() {
        let codebook = codebook(&[0, 0, 1]);
        let mut bits = BitReader::new(&[0b1010_0110]);
        for _ in 0..8 {
            assert_eq!(codebook.read_number(&mut bits), Ok(2));
        }
        assert_eq!(codebook.read_number(&mut bits), Err(EndOfPacket));
    }

    #[test]
    fn long_codes() {
        // The codes are 0, 10, 110 and so on, and the last one has 32 bits.
        let mut lens: Vec<u8> = (1..=32).collect();
        lens.push(32);
        let codebook = codebook(&lens);
        let mut bits = BitReader::new(&[0xFF, 0xFF, 0xFF, 0x7F, 0xFF, 0xFB, 0xFF]);
        assert_eq!(codebook.read_number(&mut bits), Ok(31));
        assert_eq!(codebook.read_number(&mut bits), Ok(10));
        assert_eq!(codebook.read_number(&mut bits), Err(EndOfPacket));
    }

    #[test]
    fn no_codes() {
        let mut bits = BitReader::new(&[0xFF]);
        assert_eq!(codebook(&[0, 0]).read_number(&mut bits), Err(EndOfPacket));
    }

    #[test]
    fn invalid_code_lens() {
        assert!(assign_codes(&[2, 4, 4, 4, 4, 2, 3]).is_err(), "too few");
        assert!(
            assign_codes(&[2, 4, 4, 4, 4, 2, 3, 3, 5]).is_err(),
            "too many"
        );
        assert!(assign_codes(&[0, 1, 0]).is_ok(), "one code of one bit");
        assert!(assign_codes(&[0, 2, 0]).is_err(), "one code of two bits");
        assert!(assign_codes(&[0, 0]).is_ok(), "no codes");
        assert!(assign_codes(&[32; 2]).is_err());
    }

    #[test]
    fn lattice_value_counts() {
        assert_eq!(lattice_value_count(0, 2), 0);
        assert_eq!(lattice_value_count(81, 4), 3);
        assert_eq!(lattice_value_count(80, 4), 2);
        assert_eq!(lattice_value_count(625, 4), 5);
        assert_eq!(lattice_value_count(1, 65535), 1);
        assert_eq!(lattice_value_count(7, 1), 7);
    }

    #[test]
    fn floats() {
        // 1 * 2^(788 - 788), and -3 * 2^(787 - 788).
        assert_eq!(unpack_float(788 << 21 | 1), 1.0);
        assert_eq!(unpack_float(1 << 31 | 787 << 21 | 3), -1.5);
        assert_eq!(unpack_float(0), 0.0);
    }

    /// Codes of up to 32 bits, several of which do not fit in one word.
    #[test]
    fn added_vectors() {
        let lens: Vec<u8> = (1..=32).chain([32]).collect();
        let entries = assign_codes(&lens).unwrap();
        let codebook = Codebook {
            dimensions: 2,
            entry_count: lens.len(),
            table: build_table(&entries),
            codes: entries.iter().map(|&(code, _)| code).collect(),
            entries: entries.into_iter().map(|(_, entry)| entry).collect(),
            vectors: (0..lens.len() * 2).map(|element| element as f32).collect(),
            has_vectors: true,
        };
        // Many zeros or ones in a row, so that all lengths occur.
        let bytes: Vec<u8> = (0..400u32)
            .map(|index| match index * index % 7 {
                0 | 1 => 0xFF,
                2 => 0,
                _ => (index * 151 % 256) as u8,
            })
            .collect();
        for len in [0, 1, 3, 4, 7, 8, 9, 50, 399, 400] {
            for start in 0..8 {
                let reader = || {
                    let mut bits = BitReader::new(&bytes[..len]);
                    let _ = bits.skip(start);
                    bits
                };
                let (mut bits, mut expected_bits) = (reader(), reader());
                let mut sums = vec![[1.0; 2]; 1000];
                let mut expected = sums.clone();
                let result = codebook.add_vectors(&mut bits, &mut sums);
                let expected_result = expected.iter_mut().try_for_each(|sum| {
                    let vector = codebook.read_vector(&mut expected_bits)?;
                    *sum = [sum[0] + vector[0], sum[1] + vector[1]];
                    Ok(())
                });
                assert_eq!(result, expected_result);
                assert_eq!(sums, expected, "{len} bytes from bit {start}");
                assert_eq!(bits.peek_word(), expected_bits.peek_word());
            }
        }
    }
}
