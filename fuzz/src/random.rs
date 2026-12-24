//! Choices that depend only on the input, so that every file is a complete test case.

/// A generator of numbers (xorshift64).
#[derive(Debug)]
pub(crate) struct Random(u64);

impl Random {
    /// Creates a generator whose numbers depend on all of `bytes` (FNV-1a).
    pub(crate) fn new(bytes: &[u8]) -> Self {
        let hash = bytes
            .iter()
            .fold(0xCBF2_9CE4_8422_2325, |hash: u64, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
            });
        Self(hash | 1)
    }

    /// Returns a number less than `end`, which must not be zero.
    pub(crate) fn below(&mut self, end: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % end
    }
}
