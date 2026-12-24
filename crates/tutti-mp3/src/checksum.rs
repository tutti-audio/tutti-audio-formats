//! The checksum of a frame.

/// Returns the checksum of the header, except for its first two bytes, and of the configuration.
pub(crate) fn checksum(header: &[u8], side_info: &[u8]) -> u16 {
    header[2..]
        .iter()
        .chain(side_info)
        .fold(0xFFFF, |checksum, &byte| {
            (0..8).fold(checksum ^ u16::from(byte) << 8, |checksum, _| {
                let carry = if checksum >> 15 == 1 { 0x8005 } else { 0 };
                checksum << 1 ^ carry
            })
        })
}
