//! Encoding of samples as the bytes of a FLAC file.

use alloc::vec::Vec;
use md5::{Digest, Md5};
use tutti_buffers::{ChannelCount, Interleaved, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::channel_layout::ChannelLayout;
use crate::encoder_options::EncodedMetadata;
use crate::frame_encoder::{BLOCK_SIZE, CompressionLevel, FrameEncoder};
use crate::header::{self, Format, HeaderBytes, Totals};
use crate::sample::FlacSample;

/// The maximum number of channels.
const MAX_CHANNELS: usize = 8;
/// The maximum sample rate in hertz, which is stored in 20 bits.
const MAX_SAMPLE_RATE: u32 = (1 << 20) - 1;
/// The maximum number of samples per channel, which is stored in 36 bits.
const MAX_FRAMES: u64 = (1 << 36) - 1;

/// An error returned when a FLAC file cannot represent a [`SignalSpec`].
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecError {
    /// The signal has no channels.
    #[error("the signal has no channels")]
    NoChannels,
    /// The signal has more than the maximum of 8 channels.
    #[error("{0:?} is more than the maximum of 8")]
    TooManyChannels(ChannelCount),
    /// The sample rate is not a whole number of hertz between 1 and 1048575.
    #[error("sample rate {} is not a whole number of hertz from 1 to 1048575", .0.get())]
    InvalidSampleRate(SampleRate),
    /// A FLAC file cannot represent the channel map.
    ///
    /// Speakers must be in the order of the WAV channel mask, and ambisonics are not supported.
    /// Reorder the channels, or use [`ChannelMap::Discrete`](tutti_buffers::ChannelMap::Discrete)
    /// to store them without speakers.
    #[error("a FLAC file cannot represent the channel map")]
    UnsupportedChannelMap,
}

/// An error returned when samples cannot be encoded.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// A FLAC file cannot represent the signal.
    #[error(transparent)]
    Spec(#[from] SpecError),
    /// The block and the file have different channel counts.
    #[error("the block has {found:?}, but the file has {expected:?}")]
    ChannelCountMismatch {
        /// The channel count of the file.
        expected: ChannelCount,
        /// The channel count of the block.
        found: ChannelCount,
    },
    /// The file would have more than 2^36 - 1 frames.
    #[error("the file cannot hold more than {} frames", max_frames.get())]
    TooLong {
        /// The maximum number of frames in the file.
        max_frames: Frame,
    },
}

/// Encodes a FLAC file block by block, as bytes that you write.
///
/// The encoder reads and writes nothing itself. With the feature `std`, `Writer` writes to a file
/// for you, which is simpler. A file consists of the [`header`](Self::header), followed by the
/// bytes from each call to [`encode`](Self::encode), followed by the bytes from
/// [`finish`](Self::finish). Splitting the samples into different blocks does not change the bytes
/// of the file.
///
/// The header stores the length and the checksum of the samples, which are not known until the
/// end. Write the initial header first, then overwrite it with the one that `finish` returns. A
/// file or stream that keeps the initial header can still be decoded, but its length is unknown.
///
/// [`EncoderOptions`](crate::EncoderOptions) creates an encoder that stores metadata.
///
/// # Examples
///
/// Writing the header, the blocks and then the final header:
///
/// ```
/// use std::io::{Cursor, Seek, Write};
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_flac::Encoder;
/// use tutti_units::SampleRate;
///
/// let mut file = Cursor::new(Vec::new()); // or a `std::fs::File`
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut encoder = Encoder::<i16>::new(spec)?;
/// file.write_all(encoder.header().as_bytes())?;
///
/// let mut bytes = Vec::new();
/// for block in [[1i16, -1, 2, -2], [3, -3, 4, -4]] {
///     bytes.clear();
///     encoder.encode(Interleaved::new(&block, ChannelCount::STEREO)?, &mut bytes)?;
///     file.write_all(&bytes)?;
/// }
///
/// bytes.clear();
/// let header = encoder.finish(&mut bytes);
/// file.write_all(&bytes)?;
/// file.rewind()?;
/// file.write_all(header.as_bytes())?;
/// assert_eq!(tutti_flac::decode(file.get_ref())?.frames().get(), 4);
/// assert!(file.get_ref().starts_with(b"fLaC"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct Encoder<S: FlacSample> {
    channel_count: ChannelCount,
    format: Format,
    metadata: EncodedMetadata,
    frame_encoder: FrameEncoder,
    /// The interleaved samples that are not yet encoded, which are less than a full block.
    pending: Vec<S>,
    /// A block of samples as integers. This is a field to reuse the allocation.
    integers: Vec<i32>,
    totals: Totals,
    checksum: Md5,
}

impl<S: FlacSample> Encoder<S> {
    /// Creates an encoder with the default compression level.
    ///
    /// The type `S` is the sample type of the file, as in `Encoder::<i16>`.
    ///
    /// # Errors
    ///
    /// Returns an error if a FLAC file cannot represent `spec` exactly.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelCount, ChannelMap, SignalSpec};
    /// use tutti_flac::{Encoder, SpecError};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// assert!(Encoder::<i16>::new(spec).is_ok());
    ///
    /// // FLAC has at most 8 channels.
    /// let nine = ChannelCount::from(9u16);
    /// let spec = SignalSpec::new(ChannelMap::Discrete(nine), SampleRate::HZ_48000);
    /// assert_eq!(Encoder::<i16>::new(spec).unwrap_err(), SpecError::TooManyChannels(nine));
    /// ```
    pub fn new(spec: SignalSpec) -> Result<Self, SpecError> {
        Self::with_compression_level(spec, CompressionLevel::default())
    }

    /// Creates an encoder with the given compression level.
    ///
    /// # Errors
    ///
    /// Returns an error if a FLAC file cannot represent `spec` exactly.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_flac::{CompressionLevel, Encoder};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let encoder = Encoder::<i16>::with_compression_level(spec, CompressionLevel::Best)?;
    /// # Ok::<(), tutti_flac::SpecError>(())
    /// ```
    pub fn with_compression_level(
        spec: SignalSpec,
        level: CompressionLevel,
    ) -> Result<Self, SpecError> {
        Self::with_metadata(spec, level, EncodedMetadata::default())
    }

    pub(crate) fn with_metadata(
        spec: SignalSpec,
        level: CompressionLevel,
        metadata: EncodedMetadata,
    ) -> Result<Self, SpecError> {
        let channel_count = spec.channels.channels();
        match channel_count.count() {
            0 => return Err(SpecError::NoChannels),
            1..=MAX_CHANNELS => {}
            _ => return Err(SpecError::TooManyChannels(channel_count)),
        }
        let sample_rate = spec.sample_rate.get() as u32;
        if !(1..=MAX_SAMPLE_RATE).contains(&sample_rate)
            || f64::from(sample_rate) != spec.sample_rate.get()
        {
            return Err(SpecError::InvalidSampleRate(spec.sample_rate));
        }
        let format = Format {
            sample_rate,
            channel_count: channel_count.count() as u8,
            bits_per_sample: S::BITS as u8,
            channel_layout: ChannelLayout::from_channel_map(&spec.channels)
                .ok_or(SpecError::UnsupportedChannelMap)?,
        };
        Ok(Self {
            channel_count,
            format,
            metadata,
            frame_encoder: FrameEncoder::new(format, level),
            pending: Vec::new(),
            integers: Vec::new(),
            totals: Totals::default(),
            checksum: Md5::new(),
        })
    }

    /// Encodes `block` and appends the bytes to `buf`.
    ///
    /// `block` holds the channels of each frame side by side (*interleaved*). FLAC compresses 4096
    /// frames at a time. The encoder keeps any remaining frames until the next call, so a call with
    /// a short block may not append any bytes.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::ChannelCountMismatch`] if `block` and the file have different channel
    /// counts, or [`EncodeError::TooLong`] if `block` has more than
    /// [`remaining_frames`](Self::remaining_frames) frames. If an error is returned, `buf` and the
    /// encoder are unchanged.
    ///
    /// # Examples
    ///
    /// Short blocks are kept until there are 4096 frames:
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_flac::Encoder;
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut encoder = Encoder::<i16>::new(spec)?;
    /// let mut bytes = Vec::new();
    ///
    /// encoder.encode(Interleaved::mono(&[0; 4000]), &mut bytes)?;
    /// assert!(bytes.is_empty()); // not a full FLAC frame yet
    ///
    /// encoder.encode(Interleaved::mono(&[0; 100]), &mut bytes)?;
    /// assert!(!bytes.is_empty()); // the first 4096 frames
    /// assert_eq!(encoder.position(), Frame::new(4100));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn encode(
        &mut self,
        block: Interleaved<'_, S>,
        buf: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        if block.channels() != self.channel_count {
            return Err(EncodeError::ChannelCountMismatch {
                expected: self.channel_count,
                found: block.channels(),
            });
        }
        self.totals.samples = self
            .totals
            .samples
            .checked_add(block.frames().get() as u64)
            .filter(|&frames| frames <= MAX_FRAMES)
            .ok_or(EncodeError::TooLong {
                max_frames: Frame::new(MAX_FRAMES),
            })?;

        let samples_per_block = BLOCK_SIZE * self.channel_count.count();
        let mut samples = block.samples();
        if !self.pending.is_empty() {
            let missing = (samples_per_block - self.pending.len()).min(samples.len());
            let (first, rest) = samples.split_at(missing);
            self.pending.extend_from_slice(first);
            samples = rest;
            if self.pending.len() == samples_per_block {
                self.encode_pending(buf);
            }
        }
        let mut blocks = samples.chunks_exact(samples_per_block);
        for block in &mut blocks {
            self.encode_block(block, buf);
        }
        self.pending.extend_from_slice(blocks.remainder());
        Ok(())
    }

    /// Finishes the file, appending any remaining frames to `buf` and returning the final header.
    ///
    /// Write the returned header over the initial one. See [`Encoder`](Self#examples) for an
    /// example.
    pub fn finish(mut self, buf: &mut Vec<u8>) -> HeaderBytes {
        if !self.pending.is_empty() {
            self.encode_pending(buf);
        }
        self.totals.checksum = self.checksum.finalize().into();
        header::encode(self.format, self.totals, &self.metadata)
    }

    /// Returns the initial header, which does not specify the length of the file.
    #[must_use]
    pub fn header(&self) -> HeaderBytes {
        header::encode(self.format, Totals::default(), &self.metadata)
    }

    /// Returns the position of the next frame, which is the number of frames passed to
    /// [`encode`](Self::encode) so far.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.totals.samples)
    }

    /// Returns the number of frames that can still be added to the file.
    #[must_use]
    pub fn remaining_frames(&self) -> Samples {
        Samples::saturating_from(MAX_FRAMES - self.totals.samples)
    }

    fn encode_pending(&mut self, buf: &mut Vec<u8>) {
        let mut pending = core::mem::take(&mut self.pending);
        self.encode_block(&pending, buf);
        pending.clear();
        self.pending = pending;
    }

    /// Encodes one block of interleaved samples.
    fn encode_block(&mut self, samples: &[S], buf: &mut Vec<u8>) {
        self.integers.clear();
        for sample in samples {
            self.integers.push(sample.to_integer());
            self.checksum.update(sample.to_le_bytes());
        }
        let len = self.frame_encoder.encode(&self.integers, buf);
        // A length of zero means that there is no frame yet.
        self.totals.min_frame_len = match self.totals.min_frame_len {
            0 => len,
            min => min.min(len),
        };
        self.totals.max_frame_len = self.totals.max_frame_len.max(len);
    }
}
