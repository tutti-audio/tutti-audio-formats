//! Reading of numbers with any number of bits from bytes.

/// An error returned when the bytes end too early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EndOfBytes;

/// The minimum number of valid bits that [`BitReader::peek`] returns.
const PEEK_BITS: u32 = 57;

/// Reads bits from a byte slice, starting with the most significant bit of each byte.
#[derive(Clone, Debug)]
pub(crate) struct BitReader<'a> {
    bytes: &'a [u8],
    /// The position of the next bit.
    position: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// Returns the number of bytes that have been read, including the current one.
    pub(crate) fn byte_position(&self) -> usize {
        self.position.div_ceil(8)
    }

    /// Reads an unsigned number of up to 32 bits.
    pub(crate) fn read(&mut self, bits: u32) -> Result<u32, EndOfBytes> {
        debug_assert!(bits <= 32);
        // Shifting twice avoids a shift by 64.
        let value = self.peek() >> 1 >> (63 - bits);
        self.skip(bits)?;
        Ok(value as u32)
    }

    /// Reads a two's complement number of 1 to 33 bits.
    pub(crate) fn read_signed(&mut self, bits: u32) -> Result<i64, EndOfBytes> {
        debug_assert!((1..=33).contains(&bits));
        let value = self.peek().cast_signed() >> (64 - bits);
        self.skip(bits)?;
        Ok(value)
    }

    /// Reads a bit.
    pub(crate) fn read_bit(&mut self) -> Result<bool, EndOfBytes> {
        Ok(self.read(1)? != 0)
    }

    /// Reads a unary number: the number of zeros before the next one.
    pub(crate) fn read_unary(&mut self) -> Result<u64, EndOfBytes> {
        let mut zeros = 0;
        loop {
            let count = self.peek().leading_zeros();
            if count < PEEK_BITS {
                self.skip(count + 1)?;
                return Ok(zeros + u64::from(count));
            }
            self.skip(PEEK_BITS)?;
            zeros += u64::from(PEEK_BITS);
        }
    }

    /// Reads one Rice code for each element of `codes`.
    ///
    /// A Rice code is a unary number followed by its `parameter` low bits.
    pub(crate) fn read_rice(
        &mut self,
        parameter: u32,
        codes: &mut [i64],
    ) -> Result<(), EndOfBytes> {
        debug_assert!(parameter <= 30);
        let mut index = 0;
        while index < codes.len() {
            // Read as many codes as possible from one word.
            let word = self.peek();
            let mut used = 0;
            while let Some(code) = codes.get_mut(index) {
                let rest = word << used;
                let zeros = rest.leading_zeros();
                let len = zeros + 1 + parameter;
                if used + len > PEEK_BITS {
                    break;
                }
                let low = rest << zeros << 1 >> 1 >> (63 - parameter);
                *code = (u64::from(zeros) << parameter | low).cast_signed();
                used += len;
                index += 1;
            }
            self.skip(used)?;
            if used == 0 {
                let high = self.read_unary()?;
                let low = self.read(parameter)?;
                codes[index] = (high << parameter | u64::from(low)).cast_signed();
                index += 1;
            }
        }
        Ok(())
    }

    /// Returns the next bits, starting at the most significant bit. At least [`PEEK_BITS`] are
    /// valid. Bits after the end are zero.
    fn peek(&self) -> u64 {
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

    fn skip(&mut self, bits: u32) -> Result<(), EndOfBytes> {
        let position = self.position + bits as usize;
        if position > self.bytes.len() * 8 {
            return Err(EndOfBytes);
        }
        self.position = position;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let mut bits = BitReader::new(&[0b1010_0000, 0xFF, 0x00, 0x00, 0x00, 0x7F]);
        assert_eq!(bits.read(0), Ok(0));
        assert_eq!(bits.read(3), Ok(0b101));
        assert_eq!(bits.read_signed(5), Ok(0));
        assert_eq!(bits.read_signed(4), Ok(-1));
        assert_eq!(bits.byte_position(), 2);
        assert_eq!(bits.read(32), Ok(0xF000_0007));
        assert_eq!(bits.read(5), Err(EndOfBytes));
        assert_eq!(bits.read(4), Ok(0xF));
        assert_eq!(bits.read(1), Err(EndOfBytes));
    }

    fn read_rice<const N: usize>(bytes: &[u8], parameter: u32) -> Result<[i64; N], EndOfBytes> {
        let mut codes = [0; N];
        BitReader::new(bytes).read_rice(parameter, &mut codes)?;
        Ok(codes)
    }

    #[test]
    fn unary_and_rice() {
        // 38 is 0b100110: 4 in unary, then 0b110 (RFC 9639, section 9.2.7.2).
        assert_eq!(read_rice(&[0b0000_1110], 3), Ok([38]));
        assert_eq!(read_rice(&[0b0001_1000], 0), Ok([3, 0]));
        // The second code only starts in the first word.
        assert_eq!(
            read_rice(&[1, 0, 0, 0, 0, 0, 0, 1, 0], 8),
            Ok([7 << 8, 47 << 8])
        );
        assert_eq!(read_rice::<2>(&[0b0001_0000], 0), Err(EndOfBytes));
        let mut bytes = [0; 40];
        bytes[31] = 0b11;
        assert_eq!(BitReader::new(&bytes).read_unary(), Ok(254));
        assert_eq!(read_rice(&bytes, 4), Ok([254 << 4 | 0b1000]));
        assert_eq!(BitReader::new(&bytes[..31]).read_unary(), Err(EndOfBytes));
    }
}
