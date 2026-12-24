//! The checksum of a frame.

/// Returns the checksum of the header, except for its first two bytes, and of the first `bit_count`
/// bits of `data`, or of all if there are fewer.
pub(crate) fn checksum(header: &[u8], data: &[u8], bit_count: usize) -> u16 {
    let add = |checksum: u16, byte: u8, bits: usize| {
        // The other bits of the byte are not a part of the checksum.
        let byte = byte & !(0xFF_u32 >> bits) as u8;
        (0..bits).fold(checksum ^ u16::from(byte) << 8, |checksum, _| {
            let carry = if checksum >> 15 == 1 { 0x8005 } else { 0 };
            checksum << 1 ^ carry
        })
    };
    let header = header[2..]
        .iter()
        .fold(0xFFFF, |checksum, &byte| add(checksum, byte, 8));
    let starts = (0..bit_count).step_by(8);
    starts.zip(data).fold(header, |checksum, (start, &byte)| {
        add(checksum, byte, (bit_count - start).min(8))
    })
}
