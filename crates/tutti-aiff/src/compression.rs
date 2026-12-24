//! Decoding of compressed samples.

use tutti_buffers::Sample;

/// A compression format, whose samples are decoded as `i16`.
///
/// All of them are lossy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compression {
    /// The A-law of Recommendation ITU-T G.711, with 8 bits per sample. The compression type is
    /// `alaw` or `ALAW`.
    ALaw,
    /// The µ-law of Recommendation ITU-T G.711, with 8 bits per sample. The compression type is
    /// `ulaw` or `ULAW`.
    MuLaw,
    /// The adaptive differential PCM (ADPCM) of the Interactive Multimedia Association, with 4 bits
    /// per sample. The compression type is `ima4`.
    ImaAdpcm,
}

/// The number of frames in a packet of IMA ADPCM.
pub(crate) const FRAMES_PER_PACKET: usize = 64;
/// The size of a packet of IMA ADPCM for each channel, in bytes.
pub(crate) const PACKET_LEN: usize = 34;

/// The step sizes of IMA ADPCM.
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// The change of the index of the step size after each code, without the sign of the code.
const INDEX_CHANGES: [i8; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// Returns the sample of an A-law code (G.711, table 1).
const fn from_a_law(code: u8) -> i16 {
    // The even bits are inverted.
    let code = code ^ 0x55;
    let segment = code >> 4 & 7;
    let interval = 2 * (code & 0xF) as i16 + 1;
    let magnitude = match segment {
        0 => interval,
        _ => (interval + 32) << (segment - 1),
    };
    // The table has 13 bits.
    let magnitude = magnitude << 3;
    if code & 0x80 != 0 {
        magnitude
    } else {
        -magnitude
    }
}

/// Returns the sample of a µ-law code (G.711, table 2).
const fn from_mu_law(code: u8) -> i16 {
    let code = !code;
    let segment = code >> 4 & 7;
    let interval = 2 * (code & 0xF) as i16 + 33;
    // The table has 14 bits.
    let magnitude = ((interval << segment) - 33) << 2;
    if code & 0x80 == 0 {
        magnitude
    } else {
        -magnitude
    }
}

/// The samples of all A-law codes.
pub(crate) const A_LAW: [i16; 256] = {
    let mut samples = [0; 256];
    let mut code = 0;
    while code < 256 {
        samples[code] = from_a_law(code as u8);
        code += 1;
    }
    samples
};

/// The samples of all µ-law codes.
pub(crate) const MU_LAW: [i16; 256] = {
    let mut samples = [0; 256];
    let mut code = 0;
    while code < 256 {
        samples[code] = from_mu_law(code as u8);
        code += 1;
    }
    samples
};

/// Returns the sample before the first one of a packet, and the index of its step size.
///
/// The first 9 bits are the most significant ones of the sample.
fn packet_state(packet: &[u8; PACKET_LEN]) -> (i32, usize) {
    let state = u16::from_be_bytes([packet[0], packet[1]]);
    let sample = (state & 0xFF80).cast_signed();
    (sample.into(), usize::from(state & 0x7F))
}

/// Returns whether the state at the start of a packet of IMA ADPCM is valid.
pub(crate) fn is_valid_packet(packet: &[u8; PACKET_LEN]) -> bool {
    packet_state(packet).1 < STEPS.len()
}

/// Decodes a valid packet of IMA ADPCM, which has the samples of one channel.
pub(crate) fn decode_packet(packet: &[u8; PACKET_LEN]) -> [i16; FRAMES_PER_PACKET] {
    let (mut previous, mut step_index) = packet_state(packet);
    core::array::from_fn(|index| {
        // The low half of each byte is first.
        let code = packet[2 + index / 2] >> (index % 2 * 4) & 0xF;
        let step = STEPS[step_index];
        let mut difference = step >> 3;
        for bit in 0..3 {
            if code & (4 >> bit) != 0 {
                difference += step >> bit;
            }
        }
        if code & 8 != 0 {
            difference = -difference;
        }
        previous = (previous + difference).clamp(i16::MIN.into(), i16::MAX.into());
        step_index = step_index
            .saturating_add_signed(INDEX_CHANGES[usize::from(code & 7)].into())
            .min(STEPS.len() - 1);
        previous as i16
    })
}

/// Decodes each of `codes` with a table.
pub(crate) fn decode_codes<S: Sample>(codes: &[u8], table: &[i16; 256], samples: &mut [S]) {
    for (sample, code) in samples.iter_mut().zip(codes) {
        *sample = table[usize::from(*code)].convert_to();
    }
}
