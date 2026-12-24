//! Reading of numbers with any number of bits.

/// The minimum number of valid bits that [`BitReader::peek_word`] returns.
pub(crate) const WORD_BITS: u32 = 57;

/// Reads bits, starting at the most significant bit of each byte.
///
/// Bits after the end are zero.
#[derive(Clone, Debug)]
pub(crate) struct BitReader<'a> {
    bytes: &'a [u8],
    /// The number of bits that were read.
    position: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// Returns the number of bits that were read.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    /// Reads a number of up to 32 bits.
    pub(crate) fn read(&mut self, bits: u32) -> u32 {
        let value = u64::from(self.peek()) >> (32 - bits);
        self.skip(bits);
        value as u32
    }

    /// Reads one bit.
    pub(crate) fn read_flag(&mut self) -> bool {
        self.read(1) != 0
    }

    /// Returns the next 32 bits.
    pub(crate) fn peek(&self) -> u32 {
        (self.peek_word() >> 32) as u32
    }

    /// Returns at least the next [`WORD_BITS`] bits, starting at the most significant bit.
    #[inline]
    pub(crate) fn peek_word(&self) -> u64 {
        let rest = self.bytes.get(self.position / 8..).unwrap_or_default();
        let word = match rest.first_chunk() {
            Some(bytes) => u64::from_be_bytes(*bytes),
            None => {
                let mut bytes = [0; 8];
                bytes[..rest.len()].copy_from_slice(rest);
                u64::from_be_bytes(bytes)
            }
        };
        word << (self.position % 8)
    }

    /// Moves past the next `bits` bits.
    pub(crate) fn skip(&mut self, bits: u32) {
        self.position += bits as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let mut bits = BitReader::new(&[0b1010_0011, 0x12, 0x34, 0x56, 0x78, 0x9A]);
        assert_eq!(bits.read(3), 0b101);
        assert_eq!(bits.read(0), 0);
        assert_eq!(bits.read(5), 0b0_0011);
        assert_eq!(bits.read(32), 0x1234_5678);
        // The bits after the end are zero.
        assert_eq!(bits.read(12), 0x9A0);
        assert_eq!(bits.position(), 52);
        assert_eq!(bits.read(1), 0);
    }
}
