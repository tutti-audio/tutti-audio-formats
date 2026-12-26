//! Writing of numbers with any number of bits to bytes.

use alloc::vec::Vec;

/// Appends bits to a vector, starting with the most significant bit of each byte.
#[derive(Debug)]
pub(crate) struct BitWriter<'a> {
    buf: &'a mut Vec<u8>,
    /// The bits that are not in `buf` yet, at the end of the number.
    pending: u64,
    /// The number of pending bits, less than 64.
    pending_len: u32,
}

impl<'a> BitWriter<'a> {
    pub(crate) fn new(buf: &'a mut Vec<u8>) -> Self {
        Self {
            buf,
            pending: 0,
            pending_len: 0,
        }
    }

    /// Writes the lowest `bits` bits of `value`, at most 63. The others must be zero.
    pub(crate) fn write(&mut self, value: u64, bits: u32) {
        debug_assert!(bits < 64 && value >> bits == 0);
        let free = 64 - self.pending_len;
        if bits < free {
            self.pending = self.pending << bits | value;
            self.pending_len += bits;
        } else {
            let rest = bits - free;
            let word = self.pending << free | value >> rest;
            self.buf.extend_from_slice(&word.to_be_bytes());
            // The bits that are already written are shifted out before the next word.
            self.pending = value;
            self.pending_len = rest;
        }
    }

    /// Writes `value` as a two's complement number of 1 to 33 bits.
    pub(crate) fn write_signed(&mut self, value: i32, bits: u32) {
        debug_assert!((1..=33).contains(&bits));
        let value = i64::from(value).cast_unsigned();
        self.write(value & ((1 << bits) - 1), bits);
    }

    /// Writes `value` with the parameter `parameter`: the upper bits as a number of zeros and a
    /// one, followed by the lowest `parameter` bits.
    pub(crate) fn write_rice(&mut self, value: u32, parameter: u32) {
        let mut zeros = value >> parameter;
        while zeros > 31 {
            self.write(0, 32);
            zeros -= 32;
        }
        let end = 1 << parameter | u64::from(value) & ((1 << parameter) - 1);
        self.write(end, zeros + 1 + parameter);
    }

    /// Writes the pending bits, followed by zeros until the end of the byte.
    pub(crate) fn finish(self) {
        let bytes = (self.pending << 1 << (63 - self.pending_len)).to_be_bytes();
        let len = self.pending_len.div_ceil(8) as usize;
        self.buf.extend_from_slice(&bytes[..len]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bit_reader::BitReader;

    #[test]
    fn numbers_of_all_sizes() {
        let mut buf = Vec::new();
        let mut bits = BitWriter::new(&mut buf);
        for len in (0..33).chain((0..33).rev()) {
            bits.write((1 << len) / 3, len);
        }
        for len in 1..34 {
            bits.write_signed(-1, len);
            bits.write_signed(0, len);
        }
        for parameter in 0..31 {
            bits.write_rice(100 << parameter | parameter, parameter);
        }
        bits.write(1, 1);
        bits.finish();

        let mut bits = BitReader::new(&buf);
        for len in (0..33).chain((0..33).rev()) {
            assert_eq!(bits.read(len), Ok(((1u64 << len) / 3) as u32));
        }
        for len in 1..34 {
            assert_eq!(bits.read_signed(len), Ok(-1));
            assert_eq!(bits.read_signed(len), Ok(0));
        }
        for parameter in 0..31 {
            let upper = u64::from((100 << parameter | parameter) >> parameter);
            assert_eq!(bits.read_unary(), Ok(upper));
            assert_eq!(bits.read(parameter), Ok(parameter & ((1 << parameter) - 1)));
        }
        assert_eq!(bits.read_bit(), Ok(true));
        assert_eq!(bits.byte_position(), buf.len());
    }
}
