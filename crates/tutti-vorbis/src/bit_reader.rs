//! Reading of numbers with any number of bits (Vorbis I specification, section 2).

/// An error returned when a packet ends before the requested bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EndOfPacket;

/// The minimum number of valid bits that [`BitReader::peek_word`] returns.
pub(crate) const WORD_BITS: u32 = 57;

/// Reads bits from a packet, starting at the least significant bit of each byte.
#[derive(Debug)]
pub(crate) struct BitReader<'a> {
    bytes: &'a [u8],
    /// The number of bits that were read.
    position: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// Reads a number of up to 32 bits.
    pub(crate) fn read(&mut self, bits: u32) -> Result<u32, EndOfPacket> {
        debug_assert!(bits <= 32);
        let value = u64::from(self.peek()) & ((1 << bits) - 1);
        self.skip(bits)?;
        Ok(value as u32)
    }

    /// Reads one bit.
    pub(crate) fn read_flag(&mut self) -> Result<bool, EndOfPacket> {
        Ok(self.read(1)? != 0)
    }

    /// Reads a number of up to 32 bits as an index.
    pub(crate) fn read_index(&mut self, bits: u32) -> Result<usize, EndOfPacket> {
        Ok(self.read(bits)? as usize)
    }

    /// Returns the next 32 bits. Bits after the end are zero.
    pub(crate) fn peek(&self) -> u32 {
        self.peek_word() as u32
    }

    /// Returns at least the next [`WORD_BITS`] bits. Bits after the end are zero.
    #[inline]
    pub(crate) fn peek_word(&self) -> u64 {
        let rest = self.bytes.get(self.position / 8..).unwrap_or_default();
        let word = match rest.first_chunk() {
            Some(bytes) => u64::from_le_bytes(*bytes),
            None => {
                let mut bytes = [0; 8];
                bytes[..rest.len()].copy_from_slice(rest);
                u64::from_le_bytes(bytes)
            }
        };
        word >> (self.position % 8)
    }

    /// Moves past the next `bits` bits. If there are fewer, the reader moves to the end.
    #[inline]
    pub(crate) fn skip(&mut self, bits: u32) -> Result<(), EndOfPacket> {
        self.position += bits as usize;
        let len = self.bytes.len() * 8;
        if self.position > len {
            self.position = len;
            return Err(EndOfPacket);
        }
        Ok(())
    }
}

/// Returns the number of bits that are necessary to store `value` (section 9.2.1).
pub(crate) fn bit_width(value: usize) -> u32 {
    usize::BITS - value.leading_zeros()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in section 2.1.6 of the specification.
    #[test]
    fn numbers() {
        let mut bits = BitReader::new(&[0b1111_1100, 0b0100_1000, 0b1100_1110, 0b0000_0110]);
        assert_eq!(bits.read(4), Ok(12));
        assert_eq!(bits.read(3), Ok(7));
        assert_eq!(bits.read(7), Ok(17));
        assert_eq!(bits.read(13), Ok(6969));
        assert_eq!(bits.read(0), Ok(0));
        assert_eq!(bits.read(6), Err(EndOfPacket));
        assert_eq!(bits.read(1), Err(EndOfPacket), "the rest cannot be read");
    }

    /// The examples in section 9.2.1 of the specification.
    #[test]
    fn bit_widths() {
        assert_eq!([0, 1, 2, 3, 4, 7].map(bit_width), [0, 1, 2, 2, 3, 3]);
    }
}
