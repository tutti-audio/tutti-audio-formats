//! Writing of numbers with any number of bits to bytes.

use alloc::vec::Vec;

/// Writes numbers with the most significant bit first.
#[derive(Debug, Default)]
pub(crate) struct BitWriter {
    bytes: Vec<u8>,
    /// The bits that do not fill a byte yet, at the end of the number.
    pending: u64,
    pending_len: u32,
}

impl BitWriter {
    /// Writes the lowest `bits` bits of `value`, at most 32. The others must be zero.
    pub(crate) fn write(&mut self, value: u32, bits: u32) {
        debug_assert!(u64::from(value) >> bits == 0);
        self.pending = self.pending << bits | u64::from(value);
        self.pending_len += bits;
        while self.pending_len >= 8 {
            self.pending_len -= 8;
            self.bytes.push((self.pending >> self.pending_len) as u8);
        }
    }

    pub(crate) fn write_flag(&mut self, flag: bool) {
        self.write(flag.into(), 1);
    }

    /// Returns the number of bits.
    pub(crate) fn len(&self) -> usize {
        self.bytes.len() * 8 + self.pending_len as usize
    }

    /// Returns the bytes. The unused bits of the last one are zero.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        if self.pending_len > 0 {
            self.bytes
                .push((self.pending << (8 - self.pending_len)) as u8);
        }
        self.bytes
    }
}
