//! Encoding of whole files.

use alloc::vec::Vec;
use tutti_buffers::AudioBuf;
use tutti_units::SampleRate;

use crate::block_plan::{Block, block_lens, plan_blocks};
use crate::channel_layout::channel_map;
use crate::encoder_options::EncodedFields;
use crate::floor_builder::FloorBuilder;
use crate::masking::Masking;
use crate::packet_decoder::window;
use crate::residue_builder::MAX_MAGNITUDE;
use crate::stream_builder::{QuantizedBlock, StreamBuilder};
use crate::transform::Transform;

/// The largest magnitude of a sample.
///
/// A residue can store the spectrum of louder samples only with errors.
const MAX_SAMPLE: f32 = 1024.0;
/// The largest magnitude of an element of a residue.
///
/// The angle of two channels is the difference of their elements, which can be twice as large.
const MAX_ELEMENT: f32 = (MAX_MAGNITUDE / 2) as f32;
/// The difference of the accuracy between the lowest and the highest quality, in decibels.
const DISTANCE_RANGE: f32 = 32.0;
/// The number that is added to the magnitude of an element before removing its fractional digits.
///
/// With less than a half, more elements are zero. This makes the file smaller, and increases the
/// noise less than a lower accuracy would.
const ROUNDING: f32 = 0.4;

/// How similar an encoded file is to the original, from 0 to 1.
///
/// A higher quality makes the file larger. The [default](Self::default) is 0.5.
///
/// # Examples
///
/// ```
/// use tutti_vorbis::Quality;
///
/// let quality = Quality::new(0.8).unwrap();
/// assert!(quality > Quality::default());
/// assert_eq!(Quality::new(1.1), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Quality(f32);

impl Quality {
    /// The quality of the smallest files, 0.
    pub const MIN: Self = Self(0.0);
    /// The highest quality, 1.
    pub const MAX: Self = Self(1.0);

    /// Creates a quality, or returns `None` if `value` is not from 0 to 1.
    pub fn new(value: f32) -> Option<Self> {
        (0.0..=1.0).contains(&value).then_some(Self(value))
    }

    /// Returns the value from 0 to 1.
    pub fn get(self) -> f32 {
        self.0
    }
}

impl Default for Quality {
    fn default() -> Self {
        Self(0.5)
    }
}

/// An error returned when samples cannot be encoded.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The sample rate is not a whole number of hertz between 1 and 4294967295.
    #[error("sample rate {} is not a whole number of hertz from 1 to 4294967295", .0.get())]
    InvalidSampleRate(SampleRate),
    /// A Vorbis file cannot represent the channel map.
    ///
    /// Files with 1 to 8 channels have the speakers that the specification defines, in its order.
    /// Files with 9 to 255 channels have a map that is
    /// [`ChannelMap::Discrete`](tutti_buffers::ChannelMap::Discrete).
    #[error("a Vorbis file cannot represent the channel map")]
    UnsupportedChannelMap,
    /// A sample is not a number, or its magnitude is more than 1024.
    #[error("a sample is not a number from -1024 to 1024")]
    InvalidSample,
}

/// Encodes a buffer as an Ogg Vorbis file.
///
/// Decoding the file returns the same number of frames. The samples are similar but not the same,
/// and `quality` determines how similar they are.
///
/// The codebooks, which every file contains, are made for these samples. This is why the function
/// needs all of them, and why it is suitable for short recordings, such as the notes of an
/// instrument: the headers have a size of about one kilobyte or less.
///
/// [`EncoderOptions`](crate::EncoderOptions) also stores comments, such as a title.
///
/// # Errors
///
/// Returns an error if a Vorbis file cannot represent the channel map or sample rate of `audio`, or
/// if a sample is not a number from -1024 to 1024.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::SampleRate;
/// use tutti_vorbis::Quality;
///
/// let samples: Vec<f32> = (0..4800).map(|index| (index as f32 * 0.05).sin()).collect();
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &samples);
/// let file = tutti_vorbis::encode(&audio, Quality::default())?;
/// assert_eq!(tutti_vorbis::decode(&file)?.frames(), audio.frames());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn encode(audio: &AudioBuf<f32>, quality: Quality) -> Result<Vec<u8>, EncodeError> {
    encode_with(audio, quality, &EncodedFields::default())
}

/// Encodes a buffer as a file with comment fields.
pub(crate) fn encode_with(
    audio: &AudioBuf<f32>,
    quality: Quality,
    fields: &EncodedFields,
) -> Result<Vec<u8>, EncodeError> {
    let spec = audio.spec();
    let sample_rate = spec.rate.get() as u32;
    if f64::from(sample_rate) != spec.rate.get() || sample_rate == 0 {
        return Err(EncodeError::InvalidSampleRate(spec.rate));
    }
    let channel_count = u8::try_from(spec.channels.channels().count())
        .ok()
        .filter(|&count| count > 0 && channel_map(count) == spec.channels)
        .ok_or(EncodeError::UnsupportedChannelMap)?;
    let planes = audio.as_planes();
    let channels: Vec<&[f32]> = (0..usize::from(channel_count))
        .map(|channel| planes.plane(channel))
        .collect();
    // This is also false for a sample that is not a number.
    let is_valid = |sample: &f32| sample.abs() <= MAX_SAMPLE;
    if !channels.iter().copied().flatten().all(is_valid) {
        return Err(EncodeError::InvalidSample);
    }

    let frames = audio.frames().get();
    let block_lens = block_lens(sample_rate);
    let distance = (quality.0 - 0.5) * DISTANCE_RANGE;
    let maskings = block_lens.map(|len| Masking::new(len / 2, sample_rate, distance));
    let floors =
        [0, 1].map(|size| FloorBuilder::new(block_lens[size] / 2, &maskings[size].centers()));
    let blocks = plan_blocks(&channels, frames, block_lens);
    let mut blocks = quantize(&channels, &blocks, block_lens, &maskings, &floors);
    let stream = StreamBuilder {
        channel_count,
        sample_rate,
        frames: frames as u64,
        block_lens,
        floors: &floors,
        fields,
    };
    let file = stream.encode(&blocks, None);
    if channel_count != 2 {
        return Ok(file);
    }
    // Magnitudes and angles are smaller if the channels are similar.
    for block in &mut blocks {
        if let [first, second] = &mut block.residues[..] {
            couple(first, second);
        }
    }
    let coupled_file = stream.encode(&blocks, Some((0, 1)));
    Ok(if coupled_file.len() < file.len() {
        coupled_file
    } else {
        file
    })
}

/// Transforms and quantizes all blocks.
fn quantize(
    channels: &[&[f32]],
    blocks: &[Block],
    block_lens: [usize; 2],
    maskings: &[Masking; 2],
    floors: &[FloorBuilder; 2],
) -> Vec<QuantizedBlock> {
    let mut transforms = block_lens.map(|len| Transform::new(len / 2));
    let windows = block_lens.map(|len| window(len / 2));
    let mut samples = Vec::new();
    let mut spectrum = Vec::new();
    let mut curve = Vec::new();
    let mut quantized = Vec::with_capacity(blocks.len());
    for (index, &Block { size, center }) in blocks.iter().enumerate() {
        let half = block_lens[size] / 2;
        let window_with = |neighbor: Option<&Block>| {
            &windows[neighbor.map_or(size, |neighbor| neighbor.size.min(size))]
        };
        let rising = window_with(index.checked_sub(1).map(|index| &blocks[index]));
        let falling = window_with(blocks.get(index + 1));
        let mut block = QuantizedBlock {
            size,
            end: center.min(channels[0].len()) as u64,
            heights: Vec::with_capacity(channels.len()),
            residues: Vec::with_capacity(channels.len()),
        };
        for channel in channels {
            samples.clear();
            samples.extend((0..2 * half).map(|index| mirrored(channel, center + index, half)));
            let (first, second) = samples.split_at_mut(half);
            apply_window(first.iter_mut(), rising);
            apply_window(second.iter_mut().rev(), falling);
            spectrum.resize(half, 0.0);
            transforms[size].forward(first, second, &mut spectrum);

            let mut levels = maskings[size].step_levels(&spectrum);
            let heights = loop {
                curve.clear();
                curve.resize(half, 1.0);
                let heights = floors[size].encode(&levels, &mut curve);
                let mut steps = spectrum.iter().zip(&curve);
                if steps.all(|(element, step)| element.abs() / step + ROUNDING <= MAX_ELEMENT) {
                    break heights;
                }
                // A tone much louder than the noise next to it. The highest level can store all
                // valid samples.
                for level in &mut levels {
                    *level += 6.0;
                }
            };
            let residue: Vec<i32> = spectrum
                .iter()
                .zip(&curve)
                .map(|(element, step)| {
                    let magnitude = (element.abs() / step + ROUNDING) as i32;
                    if *element < 0.0 {
                        -magnitude
                    } else {
                        magnitude
                    }
                })
                .collect();
            let is_silent = residue.iter().all(|&element| element == 0);
            block.heights.push((!is_silent).then_some(heights));
            block.residues.push(residue);
        }
        quantized.push(block);
    }
    quantized
}

/// Returns the sample at `position - offset`.
///
/// The samples before the start and after the end are a mirror image of the others. They are not
/// decoded, and this adds fewer frequencies than silence would.
fn mirrored(channel: &[f32], position: usize, offset: usize) -> f32 {
    if channel.is_empty() {
        return 0.0;
    }
    let period = 2 * channel.len();
    let position = (position + period - offset % period) % period;
    channel[position.min(period - 1 - position)]
}

/// Multiplies half of a block by a window that can be shorter, starting at the edge of the block.
fn apply_window<'a>(samples: impl ExactSizeIterator<Item = &'a mut f32>, window: &[f32]) {
    let start = (samples.len() - window.len()) / 2;
    for (index, sample) in samples.enumerate() {
        *sample *= match index.checked_sub(start) {
            None => 0.0,
            Some(index) => window.get(index).copied().unwrap_or(1.0),
        };
    }
}

/// Converts two channels to magnitudes and angles, the inverse of section 4.3.5 of the Vorbis I
/// specification.
fn couple(first: &mut [i32], second: &mut [i32]) {
    for (first, second) in first.iter_mut().zip(second) {
        let (left, right) = (*first, *second);
        let magnitude = if left.abs() > right.abs() {
            left
        } else {
            right
        };
        let angle = if magnitude > 0 {
            left - right
        } else {
            right - left
        };
        (*first, *second) = (magnitude, angle);
    }
}
