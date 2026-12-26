//! Encoding of files.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use tutti_buffers::{AudioBuf, ChannelCount, ChannelMap, Interleaved, SignalSpec};
use tutti_units::{Frame, SampleRate};

use crate::BitRate;
use crate::analysis::{Analysis, Subbands};
use crate::bit_writer::BitWriter;
use crate::block_plan::BlockPlanner;
use crate::encoder_tag::{DECODER_DELAY, FileSummary, TAG_LEN, file_checksum};
use crate::frame_writer::{FrameWriter, encode_side_info};
use crate::header::{FrameFormat, GRANULE_LEN, Header};
use crate::masking::{LONG_LEN, MAX_SHORT_INCREASE, Masking, Noise, SHORT_LEN};
use crate::quantizer::Spectrum;
use crate::rate_control::{QuantizedFrame, Rate, RateControl};
use crate::side_info::BlockType;
use crate::transform::{SUBBAND_COUNT, SUBBAND_LEN};

/// The largest magnitude of a sample.
const MAX_SAMPLE: f32 = 1024.0;
/// The number of samples of silence before the audio. With it, the file starts with the number of
/// samples that decoders remove if they do not read it.
const SILENCE_LEN: usize = 48;
/// The number of samples that are added at the start, without the delay of the decoder.
const START_PADDING: u32 = 576;
/// The number of samples before the next granule that are kept.
const HISTORY_LEN: usize = 2 * GRANULE_LEN;
/// The delay of the filter that divides the signal into subbands.
const FILTER_DELAY: usize = 241;

/// An error returned when an MP3 file cannot represent a [`SignalSpec`], or have a [`BitRate`].
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecError {
    /// The sample rate is not 8, 11.025, 12, 16, 22.05, 24, 32, 44.1 or 48 kHz.
    #[error("an MP3 file cannot have a sample rate of {} Hz", .0.get())]
    UnsupportedSampleRate(SampleRate),
    /// The channel map is not [`ChannelMap::MONO`] or [`ChannelMap::STEREO`].
    #[error("an MP3 file cannot represent the channel map")]
    UnsupportedChannelMap,
    /// The format does not have the constant bit rate for this sample rate.
    #[error("an MP3 file cannot have {bit_rate} bits per second at {} Hz", .sample_rate.get())]
    UnsupportedBitRate {
        /// The number of bits per second.
        bit_rate: u32,
        /// The sample rate of the file.
        sample_rate: SampleRate,
    },
}

/// An error returned when samples cannot be encoded.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The channel map, the sample rate or the bit rate is not supported.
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
    /// The file would have more frames than it can state.
    #[error("the file has too many frames")]
    TooLong,
}

/// The start of an MP3 file: every byte before the first MP3 frame with audio.
///
/// It stores the length of the audio, which is not known until the end. Its size does not change,
/// so the final header can overwrite the initial one at the start of the file.
///
/// This struct is created by [`Encoder::header`] and [`Encoder::finish`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderBytes(Vec<u8>);

impl HeaderBytes {
    /// Returns the header as a byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for HeaderBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

/// Encodes an MP3 file block by block, as bytes that you write.
///
/// The encoder reads and writes nothing itself. With the feature `std`, `Writer` writes to a file
/// for you, which is simpler.
///
/// The file starts with the bytes of [`header`](Self::header). The ones that
/// [`encode`](Self::encode) and [`finish`](Self::finish) append follow. At the end, overwrite the
/// initial header with the one that `finish` returns, which has the same size. Without it, the file
/// does not state its length, and keeps the encoder's silence at the start.
///
/// # Examples
///
/// Encoding two blocks of stereo, then writing the final header:
///
/// ```
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_mp3::Encoder;
/// use tutti_units::SampleRate;
///
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut encoder = Encoder::new(spec)?;
/// let mut file = encoder.header().as_bytes().to_vec();
/// for block in [[0.1, -0.1, 0.2, -0.2], [0.3, -0.3, 0.4, -0.4]] {
///     encoder.encode(Interleaved::new(&block, ChannelCount::STEREO)?, &mut file)?;
/// }
/// let header = encoder.finish(&mut file);
/// file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
/// assert_eq!(tutti_mp3::decode(&file)?.frames().get(), 4);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Encoder {
    channel_count: ChannelCount,
    format: FrameFormat,
    /// The header of a frame without padding.
    first_header: Header,
    rate: Rate,
    /// The ID3 tag.
    tag: Vec<u8>,
    /// The number of frequencies of a granule that are stored.
    bandwidth: usize,
    analysis: Analysis,
    masking: Masking,
    planner: BlockPlanner,
    rate_control: Box<RateControl>,
    /// The samples of each channel from [`HISTORY_LEN`] before the next granule.
    samples: Vec<Vec<f32>>,
    /// The subbands of the previous granule, the next one and the one after it, for each channel.
    subbands: [Vec<Subbands>; 3],
    /// Whether the subbands of the first granule were calculated.
    has_subbands: bool,
    writer: FrameWriter,
    /// The number of frames passed to [`encode`](Self::encode).
    position: u64,
    frame_count: u32,
    /// The number of bytes that were appended.
    data_len: u64,
    /// The size of all frames, including those that are not complete.
    frames_end: u64,
    checksum: u16,
    offsets: FrameOffsets,
}

/// The positions of some frames, at equal distances.
#[derive(Debug)]
struct FrameOffsets {
    values: Vec<u64>,
    /// The number of frames between two values.
    distance: u32,
}

impl FrameOffsets {
    const MAX_COUNT: usize = 1024;

    fn push(&mut self, index: u32, offset: u64) {
        if !index.is_multiple_of(self.distance) {
            return;
        }
        self.values.push(offset);
        if self.values.len() == Self::MAX_COUNT {
            let mut is_even = false;
            self.values.retain(|_| {
                is_even = !is_even;
                is_even
            });
            self.distance *= 2;
        }
    }

    /// Returns the position of each percent of the duration, in 256ths of the file.
    ///
    /// `first_len` is the size of the first frame, and `len` of the ones after it.
    fn percents(&self, frame_count: u32, first_len: u64, len: u64) -> [u8; 100] {
        core::array::from_fn(|percent| {
            let frame = u64::from(frame_count) * percent as u64 / 100;
            let index = (frame / u64::from(self.distance)) as usize;
            let offset = self.values.get(index).or(self.values.last());
            let offset = first_len + offset.copied().unwrap_or(0);
            (offset * 256 / (first_len + len)).min(255) as u8
        })
    }
}

impl Encoder {
    /// Creates an encoder with a bit rate of 256000, or of 160000 for sample rates below 32 kHz.
    ///
    /// [`EncoderOptions`](crate::EncoderOptions) creates one with another bit rate, or with a tag.
    ///
    /// # Errors
    ///
    /// Returns an error if an MP3 file cannot represent `spec`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_mp3::{Encoder, SpecError};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_44100);
    /// assert!(Encoder::new(spec).is_ok());
    ///
    /// // MP3 has no 96 kHz.
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_96000);
    /// let error = Encoder::new(spec).unwrap_err();
    /// assert_eq!(error, SpecError::UnsupportedSampleRate(SampleRate::HZ_96000));
    /// ```
    pub fn new(spec: SignalSpec) -> Result<Self, SpecError> {
        Self::with_options(spec, None, Vec::new())
    }

    pub(crate) fn with_options(
        spec: SignalSpec,
        bit_rate: Option<BitRate>,
        tag: Vec<u8>,
    ) -> Result<Self, SpecError> {
        let is_mono = spec.channels == ChannelMap::MONO;
        if !is_mono && spec.channels != ChannelMap::STEREO {
            return Err(SpecError::UnsupportedChannelMap);
        }
        let format = FrameFormat::new(spec.sample_rate.get(), is_mono)
            .ok_or(SpecError::UnsupportedSampleRate(spec.sample_rate))?;
        let rate =
            Rate::new(bit_rate, &format).map_err(|bit_rate| SpecError::UnsupportedBitRate {
                bit_rate,
                sample_rate: spec.sample_rate,
            })?;
        let first_header = format.header(0, false, false);
        let channel_count = spec.channels.channels();
        let count = channel_count.count();
        // The number of kilobits for each channel at 44.1 kHz with the same number of bits for each
        // sample.
        let kilobits = match rate {
            Rate::Constant(index) => {
                let bit_rate =
                    format.bit_rates()[index] as f32 * 44_100.0 / first_header.sample_rate as f32;
                bit_rate / if is_mono { 1.2 } else { 2.0 }
            }
            Rate::Variable(level) => 95.0 - level as f32 * 3.0,
        };
        let highest = bandwidth(kilobits) * first_header.sample_rate as f32 / 44_100.0;
        let bandwidth = highest / (first_header.sample_rate as f32 / 2.0) * GRANULE_LEN as f32;
        let silence = || vec![[[0.0; SUBBAND_LEN]; SUBBAND_COUNT]; count];
        Ok(Self {
            channel_count,
            format,
            first_header,
            rate,
            tag,
            bandwidth: (bandwidth as usize).min(GRANULE_LEN),
            analysis: Analysis::new(),
            masking: Masking::new(first_header.sample_rate),
            planner: BlockPlanner::default(),
            rate_control: Box::new(RateControl::new(rate, format)),
            samples: vec![vec![0.0; HISTORY_LEN + SILENCE_LEN]; count],
            subbands: [silence(), silence(), silence()],
            has_subbands: false,
            writer: FrameWriter::default(),
            position: 0,
            frame_count: 0,
            data_len: 0,
            frames_end: 0,
            checksum: 0,
            offsets: FrameOffsets {
                values: Vec::new(),
                distance: 1,
            },
        })
    }

    /// Encodes `block` and appends the bytes to `buf`.
    ///
    /// `block` holds the channels of each frame side by side (*interleaved*). The encoder needs the
    /// samples after a frame before it can encode it, so a call may not append any bytes.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::ChannelCountMismatch`] if `block` and the file have different channel
    /// counts, [`EncodeError::InvalidSample`] if a sample is not a number from -1024 to 1024, or
    /// [`EncodeError::TooLong`] if the file would have 2^32 frames of 576 or 1152 samples. If an
    /// error is returned, `buf` and the encoder are unchanged.
    ///
    /// # Examples
    ///
    /// A sample that is not a number is refused, and nothing changes:
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_mp3::{EncodeError, Encoder};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut encoder = Encoder::new(spec)?;
    /// let mut bytes = Vec::new();
    /// let error = encoder.encode(Interleaved::mono(&[0.0, f32::NAN]), &mut bytes);
    /// assert_eq!(error, Err(EncodeError::InvalidSample));
    /// assert_eq!(encoder.position(), Frame::new(0));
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
        let is_valid = |sample: &f32| sample.abs() <= MAX_SAMPLE;
        if !block.samples().iter().all(is_valid) {
            return Err(EncodeError::InvalidSample);
        }
        let position = self.position + block.frames().get() as u64;
        // The first frame and the paddings also need some.
        let max_position = (u64::from(u32::MAX) - 8) * self.frame_len() as u64;
        if position > max_position {
            return Err(EncodeError::TooLong);
        }
        self.position = position;
        // Few samples at once need less memory.
        let count = self.channel_count.count();
        for block in block.samples().chunks(count * HISTORY_LEN) {
            for (channel, samples) in self.samples.iter_mut().enumerate() {
                samples.extend(block.iter().skip(channel).step_by(count));
            }
            self.encode_frames(u32::MAX, buf);
        }
        Ok(())
    }

    /// Finishes the file, appending the remaining bytes to `buf` and returning the final header.
    ///
    /// Write the returned header over the initial one. See [`Encoder`](Self#examples) for an
    /// example.
    pub fn finish(mut self, buf: &mut Vec<u8>) -> HeaderBytes {
        let frame_len = self.frame_len() as u64;
        let start = u64::from(START_PADDING + DECODER_DELAY);
        // Some programs only recognize a file with two frames of audio.
        let frame_count = (start + self.position).div_ceil(frame_len).max(2) as u32;
        while self.frame_count < frame_count {
            for samples in &mut self.samples {
                samples.resize(samples.len() + self.first_header.sample_count(), 0.0);
            }
            self.encode_frames(frame_count, buf);
        }
        let start = buf.len();
        self.writer.finish(buf);
        self.count(&buf[start..]);
        self.encode_header()
    }

    /// Returns the initial header, which does not specify the length of the file.
    #[must_use]
    pub fn header(&self) -> HeaderBytes {
        let mut bytes = self.encode_header().0;
        // A number of frames of zero means that it is not known.
        let start = self.tag.len();
        let end = start + self.first_header.data_start();
        bytes[end..].fill(0);
        bytes[end..end + 4].copy_from_slice(self.tag_name());
        HeaderBytes(bytes)
    }

    fn tag_name(&self) -> &'static [u8; 4] {
        match self.rate {
            Rate::Constant(_) => b"Info",
            Rate::Variable(_) => b"Xing",
        }
    }

    /// Returns the position of the next frame, which is the number of frames passed to
    /// [`encode`](Self::encode) so far.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Returns the number of samples of an MP3 frame for each channel.
    fn frame_len(&self) -> usize {
        self.first_header.sample_count()
    }

    fn encode_header(&self) -> HeaderBytes {
        let bit_rates = self.format.bit_rates();
        let min_index = match self.rate {
            Rate::Constant(index) => index,
            Rate::Variable(_) => 0,
        };
        // The frame must be large enough for its contents.
        let (index, header) = (min_index..bit_rates.len())
            .map(|index| (index, self.format.header(index, false, false)))
            .find(|(_, header)| {
                header.frame_len().unwrap_or_default() >= header.data_start() + TAG_LEN
            })
            .expect("the largest frame is large enough");
        let len = self.frame_len() as u64;
        let added = u64::from(self.frame_count) * len;
        let end_padding = added.saturating_sub(u64::from(START_PADDING) + self.position);
        let summary = FileSummary {
            has_constant_bit_rate: matches!(self.rate, Rate::Constant(_)),
            bit_rate: bit_rates[min_index],
            frame_count: self.frame_count,
            data_len: self.data_len,
            checksum: self.checksum,
            positions: self.offsets.percents(
                self.frame_count,
                header.frame_len().unwrap_or_default() as u64,
                self.data_len,
            ),
            quality_percent: self.rate.quality_percent(),
            bandwidth: (self.bandwidth as u64 * u64::from(header.sample_rate)
                / 2
                / GRANULE_LEN as u64) as u32,
            start_padding: START_PADDING,
            end_padding: end_padding as u32,
        };
        let frame = summary.encode(self.format.encode(index, false, false), &header);
        HeaderBytes([&self.tag[..], &frame].concat())
    }

    /// Encodes the frames for which there are enough samples, until the file has `frame_count`.
    fn encode_frames(&mut self, frame_count: u32, buf: &mut Vec<u8>) {
        // The subbands of the granule after the frame are also necessary.
        let len = HISTORY_LEN + self.frame_len() + GRANULE_LEN;
        while self.frame_count < frame_count && self.samples[0].len() >= len {
            let start = buf.len();
            self.encode_frame(buf);
            self.count(&buf[start..]);
        }
    }

    /// Adds bytes to the size and the checksum of the file.
    fn count(&mut self, bytes: &[u8]) {
        self.data_len += bytes.len() as u64;
        self.checksum = file_checksum(self.checksum, bytes);
    }

    fn encode_frame(&mut self, buf: &mut Vec<u8>) {
        let granule_count = self.first_header.granule_count();
        let mut spectra = Vec::new();
        for _ in 0..granule_count {
            spectra.push(self.analyze_granule());
        }
        let (has_mid_side, mut spectra) = self.choose_stereo(&spectra);
        let QuantizedFrame {
            header_bytes,
            header,
            reservoir_len,
            granules,
        } = self
            .rate_control
            .quantize(has_mid_side, &mut spectra, self.writer.free_len());

        let mut data = BitWriter::default();
        let mut granule_infos = Vec::new();
        for (spectra, granules) in spectra.iter().zip(&granules) {
            let channels = spectra.iter().zip(granules);
            let infos = channels.map(|(spectrum, granule)| {
                self.rate_control
                    .quantizer()
                    .write(&mut data, spectrum, granule)
            });
            granule_infos.push(infos.collect());
        }
        let mut configuration = header_bytes.to_vec();
        configuration.extend(encode_side_info(&header, reservoir_len, &granule_infos));
        self.offsets.push(self.frame_count, self.frames_end);
        self.frames_end += header.frame_len().unwrap_or_default() as u64;
        self.writer
            .add(&header, reservoir_len, configuration, &data.finish(), buf);
        self.frame_count += 1;
    }

    /// Calculates the spectrum and the noise limit of the next granule for each channel.
    fn analyze_granule(&mut self) -> AnalyzedGranule {
        let first_end = HISTORY_LEN + GRANULE_LEN;
        if !self.has_subbands {
            self.has_subbands = true;
            self.split_granule(first_end);
        }
        self.split_granule(first_end + GRANULE_LEN);
        let block_type = self.planner.next();

        let window = |samples: &[Vec<f32>], center: usize, len: usize| {
            let range = center - len / 2..center + len / 2;
            let first = samples[0][range.clone()].to_vec();
            let second = samples
                .last()
                .map_or(first.clone(), |samples| samples[range].to_vec());
            [first, second]
        };
        let center = HISTORY_LEN - FILTER_DELAY;
        let samples = window(&self.samples, center, LONG_LEN);
        let mut noise = self.masking.long_noise([&samples[0], &samples[1]]);
        if block_type == BlockType::Short {
            let mut previous = [[f32::INFINITY; GRANULE_LEN / 3]; 2];
            for index in 0..4 {
                // The window before the block limits the noise of the first one.
                let samples = window(&self.samples, center + 192 * index - 384, SHORT_LEN);
                let short_noise = self.masking.short_noise([&samples[0], &samples[1]]);
                if index > 0 {
                    for channel in 0..2 {
                        for frequency in 0..GRANULE_LEN / 3 {
                            noise[channel][3 * frequency + index - 1] = short_noise[channel]
                                [frequency]
                                .min(previous[channel][frequency] * MAX_SHORT_INCREASE);
                        }
                    }
                }
                previous = short_noise;
            }
        }
        let spectra = (0..self.channel_count.count())
            .map(|channel| {
                let mut spectrum = self.analysis.transform(
                    &self.subbands[0][channel],
                    &self.subbands[1][channel],
                    block_type,
                );
                spectrum[self.bandwidth..].fill(0.0);
                spectrum
            })
            .collect();
        for samples in &mut self.samples {
            samples.drain(..GRANULE_LEN);
        }
        AnalyzedGranule {
            block_type,
            spectra,
            noise,
        }
    }

    /// Calculates the subbands of the granule that ends at the index `end` in the samples.
    fn split_granule(&mut self, end: usize) {
        self.subbands.rotate_left(1);
        for (subbands, samples) in self.subbands[2].iter_mut().zip(&self.samples) {
            *subbands = self.analysis.split(&samples[end - GRANULE_LEN - 480..end]);
        }
        self.planner.examine(&self.subbands[2]);
    }

    /// Chooses whether the frame stores the sum and the difference of the channels.
    fn choose_stereo(&self, granules: &[AnalyzedGranule]) -> (bool, Vec<Vec<Spectrum>>) {
        let header = &self.first_header;
        let separate: Vec<Vec<Spectrum>> = granules
            .iter()
            .map(|granule| {
                let channels = granule.spectra.iter().zip(&granule.noise);
                channels
                    .map(|(spectrum, noise)| {
                        Spectrum::new(header, granule.block_type, spectrum, noise)
                    })
                    .collect()
            })
            .collect();
        if self.channel_count == ChannelCount::MONO {
            return (false, separate);
        }
        let joint: Vec<Vec<Spectrum>> = granules
            .iter()
            .map(|granule| {
                // The noise of both is divided equally between the channels.
                let [first, second] = &granule.noise;
                let noise: Noise = core::array::from_fn(|index| first[index].min(second[index]));
                let [left, right] = &granule.spectra[..] else {
                    unreachable!("the file has two channels");
                };
                let mix = |sign: f32| -> [f32; GRANULE_LEN] {
                    core::array::from_fn(|index| {
                        (left[index] + sign * right[index]) * core::f32::consts::FRAC_1_SQRT_2
                    })
                };
                [mix(1.0), mix(-1.0)]
                    .iter()
                    .map(|spectrum| Spectrum::new(header, granule.block_type, spectrum, &noise))
                    .collect()
            })
            .collect();
        let information = |spectra: &[Vec<Spectrum>]| -> f32 {
            spectra.iter().flatten().map(Spectrum::information).sum()
        };
        if information(&joint) < information(&separate) {
            (true, joint)
        } else {
            (false, separate)
        }
    }
}

/// The spectrum and the noise limit of each channel.
struct AnalyzedGranule {
    block_type: BlockType,
    spectra: Vec<[f32; GRANULE_LEN]>,
    noise: [Noise; 2],
}

/// Returns the highest frequency that is stored in hertz, for a number of kilobits per second in
/// each channel at 44.1 kHz.
fn bandwidth(kilobits: f32) -> f32 {
    const POINTS: [(f32, f32); 9] = [
        (8.0, 3500.0),
        (16.0, 6000.0),
        (24.0, 9000.0),
        (32.0, 11_500.0),
        (48.0, 15_000.0),
        (64.0, 16_800.0),
        (80.0, 18_000.0),
        (96.0, 19_300.0),
        (128.0, 20_500.0),
    ];
    let index = POINTS.partition_point(|&(point, _)| point <= kilobits);
    match (
        index.checked_sub(1).map(|index| POINTS[index]),
        POINTS.get(index),
    ) {
        (None, _) => POINTS[0].1,
        (Some((_, frequency)), None) => frequency,
        (Some((low, first)), Some((high, second))) => {
            first + (second - first) * (kilobits - low) / (high - low)
        }
    }
}

/// Encodes a buffer as an MP3 file.
///
/// The file has a constant bit rate of 256000 bits per second, or of 160000 for sample rates below
/// 32 kHz.
///
/// Decoding the file returns the same number of frames. The samples are similar but not the same.
///
/// [`EncoderOptions`](crate::EncoderOptions) encodes with another bit rate, or with a tag.
///
/// # Errors
///
/// Returns an error if an MP3 file cannot represent the channel map or sample rate of `audio`, or
/// if a sample is not a number from -1024 to 1024.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::SampleRate;
///
/// let samples: Vec<f32> = (0..4800).map(|index| (index as f32 * 0.05).sin()).collect();
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &samples); // a tone near 382 Hz
/// let file = tutti_mp3::encode(&audio)?;
/// assert_eq!(tutti_mp3::decode(&file)?.frames(), audio.frames());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn encode(audio: &AudioBuf<f32>) -> Result<Vec<u8>, EncodeError> {
    encode_with(Encoder::new(audio.spec())?, audio)
}

/// Encodes a buffer with an encoder that has no samples yet.
pub(crate) fn encode_with(
    mut encoder: Encoder,
    audio: &AudioBuf<f32>,
) -> Result<Vec<u8>, EncodeError> {
    let mut file = encoder.header().0;
    let channels = audio.channels();
    let planes = audio.as_planes();
    let mut samples = Vec::new();
    let len = audio.frames().get();
    for start in (0..len).step_by(HISTORY_LEN) {
        let end = len.min(start + HISTORY_LEN);
        samples.clear();
        for frame in start..end {
            samples.extend((0..channels.count()).map(|channel| planes.plane(channel)[frame]));
        }
        let block = Interleaved::new(&samples, channels).expect("the frames are whole");
        encoder.encode(block, &mut file)?;
    }
    let header = encoder.finish(&mut file);
    file[..header.0.len()].copy_from_slice(&header.0);
    Ok(file)
}
