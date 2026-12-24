//! The checksums of a frame (RFC 9639, sections 9.1.8 and 9.3) and of an Ogg page.

/// The CRC-8 of each byte, for the polynomial x^8 + x^2 + x + 1.
const CRC8: [u8; 256] = {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut crc = byte as u8;
        let mut bit = 0;
        while bit < 8 {
            crc = crc << 1 ^ if crc & 0x80 != 0 { 0x07 } else { 0 };
            bit += 1;
        }
        table[byte] = crc;
        byte += 1;
    }
    table
};

/// The CRC-16 of each byte followed by 0 to 7 zero bytes, for the polynomial x^16 + x^15 + x^2 + 1.
const CRC16: [[u16; 256]; 8] = {
    let mut tables = [[0; 256]; 8];
    let mut byte = 0;
    while byte < 256 {
        let mut crc = (byte as u16) << 8;
        let mut zeros = 0;
        while zeros < 8 {
            let mut bit = 0;
            while bit < 8 {
                crc = crc << 1 ^ if crc & 0x8000 != 0 { 0x8005 } else { 0 };
                bit += 1;
            }
            tables[zeros][byte] = crc;
            zeros += 1;
        }
        byte += 1;
    }
    tables
};

/// Returns the CRC-8 of `bytes`.
pub(crate) fn crc8(bytes: &[u8]) -> u8 {
    bytes
        .iter()
        .fold(0, |crc, byte| CRC8[usize::from(crc ^ byte)])
}

/// Returns the CRC-16 of `bytes`.
pub(crate) fn crc16(bytes: &[u8]) -> u16 {
    let (chunks, rest) = bytes.as_chunks::<8>();
    let crc = chunks.iter().fold(0u16, |crc, chunk| {
        let mut chunk = *chunk;
        let [high, low] = crc.to_be_bytes();
        chunk[0] ^= high;
        chunk[1] ^= low;
        chunk
            .iter()
            .zip(CRC16.iter().rev())
            .fold(0, |crc, (byte, table)| crc ^ table[usize::from(*byte)])
    });
    rest.iter().fold(crc, |crc, byte| {
        crc << 8 ^ CRC16[0][usize::from((crc >> 8) as u8 ^ byte)]
    })
}

/// The polynomial of the checksum of an Ogg page (RFC 3533, section 6).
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
pub(crate) fn crc32(crc: u32, bytes: &[u8]) -> u32 {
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

    /// The checksums of "123456789" are the standard check values of these algorithms, which are
    /// known as CRC-8/SMBUS, CRC-16/UMTS and CRC-32/CKSUM. The last one inverts the checksum.
    #[test]
    fn check_values() {
        assert_eq!(crc8(b"123456789"), 0xF4);
        assert_eq!(crc16(b"123456789"), 0xFEE8);
        assert_eq!(!crc32(0, b"123456789"), 0x765E_7680);
        // Longer data is not read one byte at a time.
        let bytes: Vec<u8> = (0..100).map(|index| (index * 2) ^ 0x5A).collect();
        let expected = bytes.iter().fold(0, |crc, &byte| crc32(crc, &[byte]));
        assert_eq!(crc32(0, &bytes), expected);
    }
}
