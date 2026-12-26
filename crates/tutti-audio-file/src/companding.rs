//! Decoding of A-law and µ-law, which store a sample in 8 bits.
//!
//! Both keep more detail for quiet samples than for loud ones. WAV and AIFF files use them, as
//! telephones do (Recommendation ITU-T G.711).

use tutti_buffers::Sample;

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

/// The 16-bit sample of each A-law code.
pub static A_LAW: [i16; 256] = {
    let mut samples = [0; 256];
    let mut code = 0;
    while code < 256 {
        samples[code] = from_a_law(code as u8);
        code += 1;
    }
    samples
};

/// The 16-bit sample of each µ-law code.
pub static MU_LAW: [i16; 256] = {
    let mut samples = [0; 256];
    let mut code = 0;
    while code < 256 {
        samples[code] = from_mu_law(code as u8);
        code += 1;
    }
    samples
};

/// Decodes each of `codes` with a table, which is [`A_LAW`] or [`MU_LAW`].
///
/// # Examples
///
/// ```
/// use tutti_audio_file::companding::{MU_LAW, decode_codes};
///
/// let mut samples = [0i16; 2];
/// decode_codes(&[0xFF, 0x80], &MU_LAW, &mut samples);
/// assert_eq!(samples, [0, 32124]);
/// ```
pub fn decode_codes<S: Sample>(codes: &[u8], table: &[i16; 256], samples: &mut [S]) {
    for (sample, code) in samples.iter_mut().zip(codes) {
        *sample = table[usize::from(*code)].convert_to();
    }
}
