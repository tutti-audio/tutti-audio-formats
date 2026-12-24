//! Decoding of compressed samples.

use tutti_buffers::Sample;

/// A compression format, whose samples are decoded as `i16`.
///
/// All of them are lossy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compression {
    /// The A-law of Recommendation ITU-T G.711, with 8 bits per sample.
    ALaw,
    /// The µ-law of Recommendation ITU-T G.711, with 8 bits per sample.
    MuLaw,
    /// Microsoft's adaptive differential PCM (ADPCM), with 4 bits per sample.
    MicrosoftAdpcm,
    /// The adaptive differential PCM (ADPCM) of the Interactive Multimedia Association, with 3 or 4
    /// bits per sample. It is also known as DVI ADPCM.
    ImaAdpcm,
}

/// The predictors of Microsoft ADPCM: the factors for the previous sample and the one before it, in
/// units of 1/256.
pub(crate) const PREDICTORS: [[i16; 2]; 7] = [
    [256, 0],
    [512, -256],
    [0, 0],
    [192, 64],
    [240, 0],
    [460, -208],
    [392, -232],
];

/// The change of the step size after each code of Microsoft ADPCM, in units of 1/256.
///
/// The document of the format refers to its sample code for this table. The code -8 is at index 8.
const STEP_FACTORS: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];
/// The smallest step size of Microsoft ADPCM.
const MIN_STEP: i32 = 16;

/// The step sizes of IMA ADPCM.
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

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

/// The two formats that store samples in blocks, each of which can be decoded on its own.
///
/// A block starts with the state of the decoder for each channel, which contains the first samples.
/// A code for each of the other samples follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Adpcm {
    Microsoft,
    Ima { bits_per_code: u8 },
}

impl Adpcm {
    /// Returns the number of frames in the first `len` bytes of a block.
    pub(crate) fn frames_in(self, len: u64, channel_count: usize) -> u64 {
        let channel_count = channel_count as u64;
        match self {
            Self::Microsoft => len
                .checked_sub(7 * channel_count)
                .map_or(0, |codes_len| 2 + codes_len * 2 / channel_count),
            Self::Ima { bits_per_code } => {
                // The smallest number of 32-bit words that contains only complete codes.
                let (words, codes) = if bits_per_code == 3 { (3, 32) } else { (1, 8) };
                len.checked_sub(4 * channel_count).map_or(0, |codes_len| {
                    1 + codes_len / (4 * words * channel_count) * codes
                })
            }
        }
    }

    /// Returns whether the state at the start of `block` is valid for every channel.
    pub(crate) fn is_valid(self, block: &[u8], channel_count: usize) -> bool {
        match self {
            Self::Microsoft => block
                .iter()
                .take(channel_count)
                .all(|&predictor| usize::from(predictor) < PREDICTORS.len()),
            Self::Ima { .. } => block
                .as_chunks::<4>()
                .0
                .iter()
                .take(channel_count)
                .all(|state| usize::from(state[2]) < STEPS.len()),
        }
    }

    /// Decodes the frames of `block` after the first `skipped_frames` into `samples`.
    ///
    /// The block must be valid and contain these frames.
    pub(crate) fn decode<S: Sample>(
        self,
        block: &[u8],
        channel_count: usize,
        skipped_frames: usize,
        samples: &mut [S],
    ) {
        let end = skipped_frames + samples.len() / channel_count;
        for channel in 0..channel_count {
            let mut output = samples.iter_mut().skip(channel).step_by(channel_count);
            let mut frame = 0;
            let mut write = |sample: i16| {
                if frame >= skipped_frames
                    && let Some(output) = output.next()
                {
                    *output = sample.convert_to();
                }
                frame += 1;
            };
            match self {
                Self::Microsoft => {
                    let mut state = MicrosoftState::new(block, channel, channel_count);
                    write(state.before_previous as i16);
                    write(state.previous as i16);
                    let codes = &block[7 * channel_count..];
                    for index in 0..end.saturating_sub(2) {
                        let position = index * channel_count + channel;
                        let shift = if position.is_multiple_of(2) { 4 } else { 0 };
                        write(state.next(codes[position / 2] >> shift & 0xF));
                    }
                }
                Self::Ima { bits_per_code } => {
                    let bits_per_code = u32::from(bits_per_code);
                    let state = &block[4 * channel..];
                    let mut state = ImaState {
                        previous: read_i16(state, 0).into(),
                        step_index: state[2],
                        bits_per_code,
                    };
                    write(state.previous as i16);
                    // The words of the channels alternate.
                    let mut words = block
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .skip(channel_count + channel)
                        .step_by(channel_count);
                    let mut bits = 0u64;
                    let mut bit_count = 0;
                    for _ in 1..end {
                        if bit_count < bits_per_code
                            && let Some(&[a, b, c, d]) = words.next()
                        {
                            bits |= u64::from(u32::from_le_bytes([a, b, c, d])) << bit_count;
                            bit_count += 32;
                        }
                        write(state.next(bits as u32 & ((1 << bits_per_code) - 1)));
                        bits >>= bits_per_code;
                        bit_count -= bits_per_code;
                    }
                }
            }
        }
    }
}

/// The state of a Microsoft ADPCM decoder for one channel.
struct MicrosoftState {
    predictor: [i32; 2],
    step: i32,
    previous: i32,
    before_previous: i32,
}

impl MicrosoftState {
    /// Reads the state at the start of `block`, where each field has the values of all channels.
    fn new(block: &[u8], channel: usize, channel_count: usize) -> Self {
        let field =
            |index: usize| read_i16(block, channel_count * (1 + 2 * index) + 2 * channel).into();
        Self {
            predictor: PREDICTORS[usize::from(block[channel])].map(i32::from),
            step: field(0),
            previous: field(1),
            before_previous: field(2),
        }
    }

    fn next(&mut self, code: u8) -> i16 {
        let [first, second] = self.predictor;
        let prediction = (self.previous * first + self.before_previous * second) / 256;
        // The code has 4 bits with a sign.
        let error = i32::from((code << 4).cast_signed() >> 4);
        let sample = self
            .step
            .saturating_mul(error)
            .saturating_add(prediction)
            .clamp(i16::MIN.into(), i16::MAX.into());
        let step = self.step.saturating_mul(STEP_FACTORS[usize::from(code)]) / 256;
        self.step = step.max(MIN_STEP);
        self.before_previous = self.previous;
        self.previous = sample;
        sample as i16
    }
}

/// The state of an IMA ADPCM decoder for one channel.
struct ImaState {
    previous: i32,
    step_index: u8,
    bits_per_code: u32,
}

impl ImaState {
    fn next(&mut self, code: u32) -> i16 {
        let step = STEPS[usize::from(self.step_index)];
        let sign_bit = 1 << (self.bits_per_code - 1);
        // Each bit after the sign adds half as much as the one before it.
        let mut difference = step >> (self.bits_per_code - 1);
        for index in 0..self.bits_per_code - 1 {
            if code & (sign_bit >> (index + 1)) != 0 {
                difference += step >> index;
            }
        }
        if code & sign_bit != 0 {
            difference = -difference;
        }
        self.previous = (self.previous + difference).clamp(i16::MIN.into(), i16::MAX.into());
        let magnitude = (code & (sign_bit - 1)) as usize;
        let change = if self.bits_per_code == 3 {
            [-1, -1, 1, 2][magnitude]
        } else {
            [-1, -1, -1, -1, 2, 4, 6, 8][magnitude]
        };
        self.step_index = self
            .step_index
            .saturating_add_signed(change)
            .min(STEPS.len() as u8 - 1);
        self.previous as i16
    }
}

fn read_i16(bytes: &[u8], offset: usize) -> i16 {
    i16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}
