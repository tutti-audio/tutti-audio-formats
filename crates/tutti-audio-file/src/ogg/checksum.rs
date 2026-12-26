//! The checksum of an Ogg page (RFC 3533, section 6).

const POLYNOMIAL: u32 = 0x04C1_1DB7;
/// The number of bytes that are read at a time.
const CHUNK_LEN: usize = 16;

/// The checksum of each byte value followed by 0 to 15 zero bytes.
static TABLES: [[u32; 256]; CHUNK_LEN] = {
    let mut tables = [[0; 256]; CHUNK_LEN];
    let mut byte = 0;
    while byte < 256 {
        let mut crc = (byte as u32) << 24;
        let mut zeros = 0;
        while zeros < CHUNK_LEN {
            let mut bit = 0;
            while bit < 8 {
                crc = crc << 1 ^ if crc >> 31 != 0 { POLYNOMIAL } else { 0 };
                bit += 1;
            }
            tables[zeros][byte] = crc;
            zeros += 1;
        }
        byte += 1;
    }
    tables
};

/// Returns the checksum of `bytes`, continuing from the checksum of the previous bytes.
///
/// Start with 0. See [`Page::parse`](super::Page::parse) for an example with a page.
///
/// # Examples
///
/// ```
/// use tutti_audio_file::ogg::crc32;
///
/// let parts = crc32(crc32(0, b"Ogg "), b"page");
/// assert_eq!(parts, crc32(0, b"Ogg page"));
/// ```
#[must_use]
pub fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    let (chunks, rest) = bytes.as_chunks::<CHUNK_LEN>();
    let crc = chunks.iter().fold(crc, |crc, chunk| {
        let mut chunk = *chunk;
        for (byte, crc) in chunk.iter_mut().zip(crc.to_be_bytes()) {
            *byte ^= crc;
        }
        // Each byte is followed by the ones after it in the chunk.
        chunk
            .iter()
            .zip(TABLES.iter().rev())
            .fold(0, |crc, (&byte, table)| crc ^ table[usize::from(byte)])
    });
    rest.iter().fold(crc, |crc, byte| {
        crc << 8 ^ TABLES[0][usize::from((crc >> 24) as u8 ^ byte)]
    })
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    /// The checksum of "123456789" is the standard check value of CRC-32/CKSUM, which inverts it.
    #[test]
    fn check_value() {
        assert_eq!(!crc32(0, b"123456789"), 0x765E_7680);
    }

    /// Compares the checksum with the division of the bytes, one bit at a time.
    #[test]
    fn definition() {
        let bytes: Vec<u8> = (0..100u32).map(|index| (index * 97 % 251) as u8).collect();
        for len in [0, 1, 15, 16, 17, 40, 100] {
            for start in [0, 0x1234_5678] {
                let expected = bytes[..len].iter().fold(start, |crc, &byte| {
                    (0..8).fold(crc ^ u32::from(byte) << 24, |crc, _| {
                        crc << 1 ^ if crc >> 31 != 0 { POLYNOMIAL } else { 0 }
                    })
                });
                assert_eq!(crc32(start, &bytes[..len]), expected, "{len} bytes");
            }
        }
    }
}
