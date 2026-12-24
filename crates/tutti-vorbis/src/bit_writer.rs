//! Writing of the bits of a packet (Vorbis I specification, section 2).

use alloc::vec::Vec;

/// Writes numbers with the least significant bit first.
#[derive(Debug, Default)]
pub(crate) struct BitWriter {
    bytes: Vec<u8>,
    /// The bits that do not fill a byte yet, starting with the least significant.
    pending: u64,
    pending_len: u32,
}

impl BitWriter {
    /// Writes the lowest `bits` bits of `value`, at most 32. The others must be zero.
    pub(crate) fn write(&mut self, value: u32, bits: u32) {
        debug_assert!(u64::from(value) >> bits == 0);
        self.pending |= u64::from(value) << self.pending_len;
        self.pending_len += bits;
        while self.pending_len >= 8 {
            self.bytes.push(self.pending as u8);
            self.pending >>= 8;
            self.pending_len -= 8;
        }
    }

    pub(crate) fn write_flag(&mut self, flag: bool) {
        self.write(flag.into(), 1);
    }

    pub(crate) fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write(byte.into(), 8);
        }
    }

    /// Returns the packet. The unused bits of the last byte are zero.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        if self.pending_len > 0 {
            self.bytes.push(self.pending as u8);
        }
        self.bytes
    }
}
