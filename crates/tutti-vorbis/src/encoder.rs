//! Encoding of files.

use alloc::vec;
use alloc::vec::Vec;

use tutti_buffers::{AudioBuf, ChannelCount, Interleaved, SignalSpec};
use tutti_units::{Frame, SampleRate};

use crate::block_plan::{Block, BlockPlanner, Next, block_lens};
use crate::channel_layout::channel_map;
use crate::encoder_options::EncodedFields;
use crate::floor_builder::FloorBuilder;
use crate::masking::Masking;
use crate::packet_decoder::window;
use crate::residue_builder::MAX_MAGNITUDE;
use crate::sample_history::SampleHistory;
use crate::stream_builder::{PARTITION_LEN, QuantizedBlock, Stream, StreamBuilder};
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

/// How close to the original an encoded file should sound, from 0 to 1.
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
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vorbis::Quality;
    ///
    /// assert_eq!(Quality::new(1.0), Some(Quality::MAX));
    /// assert_eq!(Quality::new(f32::NAN), None);
    /// ```
    pub fn new(value: f32) -> Option<Self> {
        (0.0..=1.0).contains(&value).then_some(Self(value))
    }

    /// Returns the value from 0 to 1.
    ///
    /// # Examples
    ///
    /// ```
    /// assert_eq!(tutti_vorbis::Quality::default().get(), 0.5);
    /// ```
    pub fn get(self) -> f32 {
        self.0
    }
}

impl Default for Quality {
    fn default() -> Self {
        Self(0.5)
    }
}

#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
impl serde::Serialize for Quality {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f32(self.0)
    }
}

#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
impl<'de> serde::Deserialize<'de> for Quality {
    /// Reads the value through [`Quality::new`].
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <f32 as serde::Deserialize>::deserialize(deserializer)?;
        Self::new(value).ok_or_else(|| {
            serde::de::Error::custom(format_args!("a quality of {value} is not from 0 to 1"))
        })
    }
}

/// An error returned when a Vorbis file cannot represent a [`SignalSpec`].
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecError {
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
}

/// An error returned when samples cannot be encoded.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The channel map or sample rate cannot be represented.
    #[error(transparent)]
    Spec(#[from] SpecError),
    /// The block has a different number of channels than the file.
    #[error("the block has {found:?} instead of {expected:?}")]
    ChannelCountMismatch {
        /// The number of channels of the file.
        expected: ChannelCount,
        /// The number of channels of the block.
        found: ChannelCount,
    },
    /// A sample is not a number, or its magnitude is more than 1024.
    #[error("a sample is not a number from -1024 to 1024")]
    InvalidSample,
}

/// Encodes a buffer as an Ogg Vorbis file.
///
/// `quality` chooses between a small file and one that sounds closer to the original.
///
/// Decoding the file returns the same number of frames. The samples are similar but not the same.
///
/// The file is the same as that of an [`Encoder`], which encodes audio in blocks.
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
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &samples); // a tone near 382 Hz
/// let file = tutti_vorbis::encode(&audio, Quality::default())?;
/// assert_eq!(tutti_vorbis::decode(&file)?.frames(), audio.frames());
/// // A lower quality gives a smaller file.
/// assert!(tutti_vorbis::encode(&audio, Quality::MIN)?.len() < file.len());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn encode(audio: &AudioBuf<f32>, quality: Quality) -> Result<Vec<u8>, EncodeError> {
    encode_with(audio, quality, EncodedFields::default())
}

/// Encodes a buffer as a file with comment fields.
pub(crate) fn encode_with(
    audio: &AudioBuf<f32>,
    quality: Quality,
    fields: EncodedFields,
) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = Encoder::with_fields(audio.spec(), quality, fields)?;
    let planes = audio.as_planes();
    if !(0..audio.channels().count()).all(|channel| are_valid(planes.plane(channel))) {
        return Err(EncodeError::InvalidSample);
    }
    let mut file = Vec::new();
    let frames = audio.frames().get();
    for start in (0..frames).step_by(FRAMES_PER_STEP) {
        let end = frames.min(start + FRAMES_PER_STEP);
        encoder.samples.push_planes(&planes.slice(start..end));
        encoder.encode_blocks(&mut file);
    }
    encoder.finish(&mut file);
    Ok(file)
}

/// Encodes an Ogg Vorbis file block by block, as bytes that you write.
///
/// The encoder reads and writes nothing itself. With the feature `std`, `Writer` writes to a file
/// for you, which is simpler. The file consists of the bytes from each call to
/// [`encode`](Self::encode) and those from [`finish`](Self::finish). The size of the blocks does
/// not change the file.
///
/// # Memory
///
/// The headers of the file contain codebooks (the tables that the compressed audio refers to),
/// which are made for its audio. So the encoder keeps the audio until it has 10 to 40 seconds of
/// common stereo music at 44.1 kHz, and returns no bytes before that. The time is shorter for
/// higher sample rates and more channels, and longer for lower ones and mono. The encoder then
/// writes the headers, and needs less than a second of audio for the rest of the file.
///
/// Silence does not count, and a quiet hum counts little, because the codebooks would not fit the
/// audio after it. So the first bytes of quiet or tonal audio can take several minutes, and those
/// of silence take until the audio starts. The memory for this is small, about 40 MB for an hour of
/// silence at the start of a file.
///
/// Shorter files have the best codebooks for all of their audio, and headers of about two kilobytes
/// or less. This makes the encoder suitable for the notes of an instrument.
///
/// # Examples
///
/// Encoding two blocks of stereo:
///
/// ```
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_vorbis::{Encoder, Quality};
///
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut encoder = Encoder::new(spec, Quality::default())?;
/// let mut file = Vec::new();
/// for block in [[0.1, -0.1, 0.2, -0.2], [0.3, -0.3, 0.4, -0.4]] {
///     encoder.encode(Interleaved::new(&block, ChannelCount::STEREO)?, &mut file)?;
/// }
/// encoder.finish(&mut file);
/// assert_eq!(tutti_vorbis::decode(&file)?.frames().get(), 4);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Encoder {
    channel_count: ChannelCount,
    samples: SampleHistory,
    planner: BlockPlanner,
    /// The size of the block before `block`.
    previous_size: usize,
    /// The next block to quantize, or `None` if it is not known.
    block: Option<Block>,
    quantizer: Quantizer,
    builder: StreamBuilder,
    output: Output,
}

/// Where the quantized blocks go.
#[derive(Debug)]
enum Output {
    /// The blocks are kept until there are enough for the codebooks.
    Pending {
        blocks: Vec<QuantizedBlock>,
        /// The number of elements in all residues, and of heights in all floors.
        element_count: usize,
        /// The sum of the number of bits of each element.
        bit_count: u64,
    },
    Started(Stream),
}

/// The minimum number of elements for the codebooks.
///
/// This is 12 seconds of stereo at 44.1 kHz if all frequencies are audible. High frequencies that
/// are zero do not count, so a hum before the music is not enough. The inputs of a fuzzer are
/// shorter.
const MIN_ELEMENTS: usize = if cfg!(fuzzing) { 1 << 10 } else { 1 << 20 };
/// The number of elements that is enough for the codebooks, also if most of them are 0. It limits
/// the memory.
const MAX_ELEMENTS: usize = 3 * MIN_ELEMENTS;
/// The minimum number of bits in the elements for the codebooks.
const MIN_BITS: u64 = 400_000;
/// The number of frames to encode at a time.
const FRAMES_PER_STEP: usize = 1 << 14;

impl Encoder {
    /// Creates an encoder for a file without comments.
    ///
    /// [`EncoderOptions::encoder`](crate::EncoderOptions::encoder) creates one with comments.
    ///
    /// # Errors
    ///
    /// Returns an error if a Vorbis file cannot represent `spec`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_units::SampleRate;
    /// use tutti_vorbis::{Encoder, Quality, SpecError};
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// assert!(Encoder::new(spec, Quality::default()).is_ok());
    ///
    /// // The rate must be a whole number of hertz.
    /// let rate = SampleRate::new(44_100.5).unwrap();
    /// let spec = SignalSpec::new(ChannelMap::STEREO, rate);
    /// let error = Encoder::new(spec, Quality::default()).unwrap_err();
    /// assert_eq!(error, SpecError::InvalidSampleRate(rate));
    /// ```
    pub fn new(spec: SignalSpec, quality: Quality) -> Result<Self, SpecError> {
        Self::with_fields(spec, quality, EncodedFields::default())
    }

    pub(crate) fn with_fields(
        spec: SignalSpec,
        quality: Quality,
        fields: EncodedFields,
    ) -> Result<Self, SpecError> {
        let sample_rate = spec.sample_rate.get() as u32;
        if f64::from(sample_rate) != spec.sample_rate.get() || sample_rate == 0 {
            return Err(SpecError::InvalidSampleRate(spec.sample_rate));
        }
        let channel_count = spec.channels.channels();
        let channel_number = u8::try_from(channel_count.count())
            .ok()
            .filter(|&count| count > 0 && channel_map(count) == spec.channels)
            .ok_or(SpecError::UnsupportedChannelMap)?;
        let block_lens = block_lens(sample_rate);
        let distance = (quality.0 - 0.5) * DISTANCE_RANGE;
        let maskings = block_lens.map(|len| Masking::new(len / 2, sample_rate, distance));
        let floors =
            [0, 1].map(|size| FloorBuilder::new(block_lens[size] / 2, &maskings[size].centers()));
        Ok(Self {
            channel_count,
            samples: SampleHistory::new(channel_count.count()),
            planner: BlockPlanner::new(channel_count.count(), block_lens),
            previous_size: 1,
            block: None,
            quantizer: Quantizer::new(channel_count.count(), block_lens, maskings),
            builder: StreamBuilder {
                channel_count: channel_number,
                sample_rate,
                block_lens,
                floors,
                fields,
            },
            output: Output::Pending {
                blocks: Vec::new(),
                element_count: 0,
                bit_count: 0,
            },
        })
    }

    /// Encodes `block` and appends the bytes to `buf`.
    ///
    /// Most calls with a short block do not append any bytes, and the first ones never do. See
    /// [Memory](Self#memory).
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::ChannelCountMismatch`] if `block` and the file have different channel
    /// counts, or [`EncodeError::InvalidSample`] if a sample is not a number from -1024 to 1024. If
    /// an error is returned, `buf` and the encoder are unchanged.
    ///
    /// # Examples
    ///
    /// The bytes come later, at the latest from [`finish`](Self::finish):
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_vorbis::{Encoder, Quality};
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut encoder = Encoder::new(spec, Quality::default())?;
    /// let mut file = Vec::new();
    ///
    /// encoder.encode(Interleaved::mono(&[0.0; 4800]), &mut file)?;
    /// assert!(file.is_empty()); // the codebooks are not made yet
    /// assert_eq!(encoder.position(), Frame::new(4800));
    ///
    /// encoder.finish(&mut file);
    /// assert!(file.starts_with(b"OggS"));
    /// assert_eq!(tutti_vorbis::decode(&file)?.frames().get(), 4800);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn encode(
        &mut self,
        block: Interleaved<'_, f32>,
        buf: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        if block.channels() != self.channel_count {
            return Err(EncodeError::ChannelCountMismatch {
                expected: self.channel_count,
                found: block.channels(),
            });
        }
        if !are_valid(block.samples()) {
            return Err(EncodeError::InvalidSample);
        }
        let frames = block.frames().get();
        for start in (0..frames).step_by(FRAMES_PER_STEP) {
            let end = frames.min(start + FRAMES_PER_STEP);
            self.samples.push_interleaved(block.slice(start..end));
            self.encode_blocks(buf);
        }
        Ok(())
    }

    /// Finishes the file, and appends the remaining bytes to `buf`.
    ///
    /// See [`encode`](Self::encode) for an example.
    pub fn finish(mut self, buf: &mut Vec<u8>) {
        self.samples.complete();
        self.encode_blocks(buf);
        let mut stream = match self.output {
            Output::Pending { blocks, .. } => {
                // Without samples, there is a block for the codebooks, but it is not written.
                let has_audio = self.samples.end() > 0;
                self.builder.start_best(&blocks, false, has_audio)
            }
            Output::Started(stream) => stream,
        };
        stream.finish();
        stream.take_pages(buf);
    }

    /// Returns the position of the next frame, which is the number of frames passed to
    /// [`encode`](Self::encode) so far.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.samples.end())
    }

    /// Encodes the blocks that do not depend on missing samples.
    fn encode_blocks(&mut self, buf: &mut Vec<u8>) {
        self.planner.examine(&self.samples);
        while let Some(block) = self.block.or_else(|| self.planner.first(&self.samples)) {
            self.block = Some(block);
            // The next block is only known if the samples after the end of this one are.
            let next = match self.planner.next(block, &self.samples) {
                Next::Unknown => break,
                Next::Block(next) => Some(next),
                Next::End => None,
            };
            // The first and the last block have a window without a short edge.
            let neighbors = [self.previous_size, next.map_or(1, |next| next.size)];
            let floors = &self.builder.floors;
            let quantized = self
                .quantizer
                .quantize(&self.samples, floors, block, neighbors);
            self.output.write(&self.builder, quantized, next.is_none());
            self.previous_size = block.size;
            let Some(next) = next else { break };
            self.block = Some(next);
            self.planner.discard_before(next);
            // The end of the signal is a mirror image of up to a long block.
            let long = self.quantizer.block_lens[1] as u64;
            self.samples
                .discard_before(next.center.saturating_sub(2 * long));
        }
        if let Output::Started(stream) = &mut self.output {
            stream.take_pages(buf);
        }
    }
}

impl Output {
    fn write(&mut self, builder: &StreamBuilder, block: QuantizedBlock, is_last: bool) {
        match self {
            Self::Started(stream) => {
                builder.write_block(stream, &block, is_last);
            }
            Self::Pending {
                blocks,
                element_count,
                bit_count,
            } => {
                let elements = || block.residues.iter().flatten();
                let height_count = block.heights.iter().flatten().flatten().count();
                *element_count += elements().count() + height_count;
                *bit_count += elements()
                    .map(|element| u64::from(32 - element.unsigned_abs().leading_zeros()))
                    .sum::<u64>();
                blocks.push(block);
                let is_enough = *element_count >= MAX_ELEMENTS
                    || (*element_count >= MIN_ELEMENTS && *bit_count >= MIN_BITS);
                if is_enough && !is_last {
                    *self = Self::Started(builder.start_best(blocks, true, true));
                }
            }
        }
    }
}

impl StreamBuilder {
    /// Creates a stream with `blocks`, which are only used for the codebooks if `has_audio` is
    /// `false`.
    ///
    /// If `is_open` is `false`, the last block is that of the stream.
    fn start_best(&self, blocks: &[QuantizedBlock], is_open: bool, has_audio: bool) -> Stream {
        let start = |couplings: &[_]| {
            let mut stream = self.start(blocks, couplings, is_open);
            let blocks = if has_audio { blocks } else { &[] };
            for (index, block) in blocks.iter().enumerate() {
                let is_last = !is_open && index + 1 == blocks.len();
                self.write_block(&mut stream, block, is_last);
            }
            stream
        };
        // Magnitudes and angles are smaller if the channels are similar.
        let stereo = Some((0, 1));
        if self.channel_count != 2 {
            start(&[None])
        } else if is_open {
            // This can change later, so each block has the smaller one.
            start(&[None, stereo])
        } else {
            // In a short file, the codebooks for both would be larger than what they save.
            let [stream, coupled] = [None, stereo].map(|coupling| start(&[coupling]));
            if coupled.len() < stream.len() {
                coupled
            } else {
                stream
            }
        }
    }
}

/// Transforms and quantizes blocks.
#[derive(Debug)]
struct Quantizer {
    channel_count: usize,
    block_lens: [usize; 2],
    maskings: [Masking; 2],
    transforms: [Transform; 2],
    windows: [Vec<f32>; 2],
}

impl Quantizer {
    fn new(channel_count: usize, block_lens: [usize; 2], maskings: [Masking; 2]) -> Self {
        Self {
            channel_count,
            block_lens,
            maskings,
            transforms: block_lens.map(|len| Transform::new(len / 2)),
            windows: block_lens.map(|len| window(len / 2)),
        }
    }

    /// Quantizes a block, with the windows for blocks of the sizes `neighbors` around it.
    fn quantize(
        &mut self,
        signal: &SampleHistory,
        floors: &[FloorBuilder; 2],
        block: Block,
        neighbors: [usize; 2],
    ) -> QuantizedBlock {
        let Block { size, center } = block;
        let half = self.block_lens[size] / 2;
        let [rising, falling] = neighbors.map(|neighbor| &self.windows[neighbor.min(size)][..]);
        let mut samples = Vec::with_capacity(2 * half);
        let mut spectrum = vec![0.0; half];
        let mut curve = Vec::with_capacity(half);
        let mut quantized = QuantizedBlock {
            size,
            neighbors,
            end: center.min(signal.end()),
            heights: Vec::with_capacity(self.channel_count),
            residues: Vec::with_capacity(self.channel_count),
        };
        for channel in 0..self.channel_count {
            samples.clear();
            signal.read_block(channel, center, half, &mut samples);
            let (first, second) = samples.split_at_mut(half);
            apply_window(first.iter_mut(), rising);
            apply_window(second.iter_mut().rev(), falling);
            self.transforms[size].forward(first, second, &mut spectrum);

            let mut levels = self.maskings[size].step_levels(&spectrum);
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
            quantized.heights.push((!is_silent).then_some(heights));
            quantized.residues.push(residue);
        }
        if quantized.heights.iter().all(Option::is_none) {
            // Silence can be long, and needs no memory.
            quantized.heights = Vec::new();
            quantized.residues = Vec::new();
        }
        // High frequencies are often zero, and need no memory either.
        let last = |residue: &Vec<i32>| residue.iter().rposition(|&element| element != 0);
        let last = quantized.residues.iter().filter_map(last).max();
        let len = last.map_or(0, |last| (last + 1).next_multiple_of(PARTITION_LEN));
        for residue in &mut quantized.residues {
            residue.truncate(len);
            residue.shrink_to_fit();
        }
        quantized
    }
}

/// Returns whether all samples are numbers with a valid magnitude.
fn are_valid(samples: &[f32]) -> bool {
    // This is also false for a sample that is not a number.
    samples.iter().all(|sample| sample.abs() <= MAX_SAMPLE)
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

#[cfg(test)]
mod tests {
    use tutti_buffers::ChannelMap;

    use super::*;

    /// Returns the output after the first blocks that have `count` numbers together, and whether
    /// the last one ends the file.
    fn output(elements: [i32; 1024], count: usize, is_complete: bool) -> Output {
        let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_44100);
        let encoder = Encoder::new(spec, Quality::default()).unwrap();
        let mut output = encoder.output;
        let heights = encoder.builder.floors[1].encode(&[0.0; 256], &mut [1.0; 1024]);
        let block_count = count.div_ceil(elements.len() + heights.len());
        for index in 1..=block_count {
            let block = QuantizedBlock {
                size: 1,
                neighbors: [1, 1],
                end: 0,
                heights: vec![Some(heights.clone())],
                residues: vec![elements.to_vec()],
            };
            let is_last = is_complete && index == block_count;
            output.write(&encoder.builder, block, is_last);
        }
        output
    }

    /// If the file ends with the block that is enough for open codebooks, it does not need them.
    #[test]
    fn last_block_does_not_start_the_stream() {
        let started = output([1; 1024], MIN_ELEMENTS, false);
        assert!(matches!(started, Output::Started(_)));
        let pending = output([1; 1024], MIN_ELEMENTS, true);
        assert!(matches!(pending, Output::Pending { .. }));
    }

    /// Blocks with few numbers other than 0 are only enough because of the memory.
    #[test]
    fn sparse_blocks() {
        let mut elements = [0; 1024];
        elements[1023] = 1;
        let pending = output(elements, 2 * MIN_ELEMENTS, false);
        assert!(matches!(pending, Output::Pending { .. }));
        let started = output(elements, MAX_ELEMENTS, false);
        assert!(matches!(started, Output::Started(_)));
    }
}
