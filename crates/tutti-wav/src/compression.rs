//! Decoding of compressed samples.

use tutti_audio_file::ima_adpcm::ImaAdpcm;
use tutti_buffers::Sample;

/// A compression format, whose samples are decoded as `i16`.
///
/// All of them are *lossy*: the decoded samples are only close to the ones that were recorded.
/// A-law and µ-law keep more detail for quiet samples. The two ADPCM formats store the
/// differences between samples.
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
            Self::Ima { bits_per_code } => block
                .as_chunks::<4>()
                .0
                .iter()
                .take(channel_count)
                .all(|state| ima_state(state, bits_per_code).is_some()),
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
                    let states = block.as_chunks::<4>().0;
                    let first = &states[channel];
                    let Some(mut state) = ima_state(first, bits_per_code) else {
                        continue;
                    };
                    let bits_per_code = u32::from(bits_per_code);
                    write(read_i16(first, 0));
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
                        write(state.decode(bits as u32));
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

/// Returns the decoder with the state at the start of a block, or `None` if it is not valid.
fn ima_state(state: &[u8; 4], bits_per_code: u8) -> Option<ImaAdpcm> {
    ImaAdpcm::new(read_i16(state, 0), state[2], bits_per_code.into())
}

fn read_i16(bytes: &[u8], offset: usize) -> i16 {
    i16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}
