//! Encoding of samples as the bytes of a WAV file.

use alloc::vec::Vec;
use core::marker::PhantomData;

use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::channel_layout::ChannelLayout;
use crate::header::{
    AMBISONIC_GUID_SUFFIX, FORMAT_EXTENSIBLE, FORMAT_FLOAT, FORMAT_PCM, STANDARD_GUID_SUFFIX,
};
use crate::info::encode_info;
use crate::markers::encode_markers;
use crate::metadata::encode_chunk;
use crate::sample::{WavSample, bytes_per_sample};
use crate::{BroadcastExtension, InfoText, Instrument, Marker, MetadataError};

/// An error returned when a WAV file cannot represent a [`SignalSpec`].
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecError {
    /// The signal has no channels.
    #[error("the signal has no channels")]
    NoChannels,
    /// A frame is larger than the maximum of 65535 bytes.
    #[error("a frame of {0:?} is larger than 65535 bytes")]
    TooManyChannels(ChannelCount),
    /// The sample rate is not a whole number of hertz between 1 and 4294967295.
    #[error("sample rate {} is not a whole number of hertz from 1 to 4294967295", .0.get())]
    InvalidSampleRate(SampleRate),
    /// The signal has more than the maximum of 4294967295 bytes per second.
    #[error("the signal has more than 4294967295 bytes per second")]
    ByteRateTooHigh,
    /// A WAV file cannot represent the channel map.
    ///
    /// Speakers must be in the order of the WAV channel mask, and ambisonics must be Furse-Malham.
    /// Reorder the channels, or use [`ChannelMap::Discrete`] to store them
    /// without speakers.
    #[error("a WAV file cannot represent the channel map")]
    UnsupportedChannelMap,
}

/// An error returned when samples cannot be encoded.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// A WAV file cannot represent the signal.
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
    /// The file would be larger than its sizes can state.
    ///
    /// The maximum is 4 GiB, except for encoders from [`Encoder::new_rf64`] and
    /// [`Encoder::resume_rf64`].
    #[error("the file cannot hold more than {} frames", max_frames.get())]
    TooLong {
        /// The maximum number of frames in the file.
        max_frames: Frame,
    },
}

/// The size of the `RIFF` chunk header and the `WAVE` identifier.
const RIFF_HEADER_LEN: usize = 12;
/// The size of a `ds64` chunk without a table, and of the `JUNK` chunk that reserves its place.
const SIZE_CHUNK_LEN: usize = 36;
/// The size of a `fmt ` chunk for plain PCM.
const PLAIN_FORMAT_CHUNK_LEN: usize = 24;
/// The size of a `fmt ` chunk with the extensible fields.
const EXTENSIBLE_FORMAT_CHUNK_LEN: usize = 48;
/// The size of a `fact` chunk.
const FACT_CHUNK_LEN: usize = 12;
/// The size of a chunk's identifier and size fields.
const CHUNK_HEADER_LEN: usize = 8;
/// The size of the largest header.
const MAX_HEADER_LEN: usize = RIFF_HEADER_LEN
    + SIZE_CHUNK_LEN
    + EXTENSIBLE_FORMAT_CHUNK_LEN
    + FACT_CHUNK_LEN
    + CHUNK_HEADER_LEN;

/// The encoded header of a WAV file, which contains every byte before the first sample.
///
/// The header stores the size of the file, so its contents change as the file grows. Its length
/// does not change, so a newer header can overwrite an older one at the start of the file.
///
/// This struct is created by [`Encoder::header`] and [`Encoder::finish`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderBytes {
    bytes: [u8; MAX_HEADER_LEN],
    len: usize,
}

impl HeaderBytes {
    const fn new() -> Self {
        Self {
            bytes: [0; MAX_HEADER_LEN],
            len: 0,
        }
    }

    fn extend_from_slice(&mut self, bytes: &[u8]) {
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }

    fn push_u16(&mut self, value: u16) {
        self.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(&mut self, value: u32) {
        self.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u64(&mut self, value: u64) {
        self.extend_from_slice(&value.to_le_bytes());
    }

    /// Returns the header as a byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl AsRef<[u8]> for HeaderBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

/// Encodes blocks of samples as the bytes of a WAV file.
///
/// The encoder performs no I/O, and `Writer` writes to a file directly. A file consists of the
/// [`header`](Self::header), followed by the bytes from each call to [`encode`](Self::encode),
/// followed by the bytes from [`finish`](Self::finish). Splitting the samples into different blocks
/// does not change the bytes.
///
/// A block is *interleaved*: the samples of one frame follow each other, then those of the next.
///
/// The header stores the size of the file, which is not known until the end. Write the initial
/// header first, then overwrite it with the one that `finish` returns. To keep an unfinished
/// recording readable, overwrite the header periodically while encoding.
///
/// Mono and stereo files of up to 16 bits use the plain PCM format. All other files use
/// `WAVE_FORMAT_EXTENSIBLE`.
///
/// The maximum file size is 4 GiB. If a file can become larger, such as a long recording, create
/// the encoder with [`new_rf64`](Self::new_rf64).
///
/// # Examples
///
/// ```
/// use std::io::{Cursor, Seek, Write};
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_wav::Encoder;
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
/// assert_eq!(file.get_ref().len(), 44 + 4 * 2 * 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct Encoder<S: WavSample> {
    channel_count: ChannelCount,
    sample_rate: u32,
    bytes_per_second: u32,
    bytes_per_frame: u16,
    /// The layout to store in an extensible header, or `None` for a plain PCM header.
    channel_layout: Option<ChannelLayout>,
    /// Whether the header has space for 64-bit sizes.
    has_size_chunk: bool,
    frames: u64,
    /// The chunks to write after the samples.
    metadata: MetadataChunks,
    sample: PhantomData<fn(S)>,
}

/// The encoded chunks of each kind of metadata, which are empty if there is none.
#[derive(Clone, Debug, Default)]
struct MetadataChunks {
    extension: Vec<u8>,
    info: Vec<u8>,
    markers: Vec<u8>,
    instrument: Vec<u8>,
}

impl MetadataChunks {
    fn len(&self) -> u64 {
        (self.extension.len() + self.info.len() + self.markers.len() + self.instrument.len()) as u64
    }
}

impl<S: WavSample> Encoder<S> {
    /// Creates an encoder for a new file.
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `spec` exactly.
    ///
    /// # Examples
    ///
    /// See [`Encoder`](Self#examples) for an example.
    ///
    /// A sample rate with a fraction is one thing that a WAV file cannot state:
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_units::SampleRate;
    /// use tutti_wav::{Encoder, SpecError};
    ///
    /// let rate = SampleRate::new(44_100.5).unwrap();
    /// let result = Encoder::<i16>::new(SignalSpec::new(ChannelMap::MONO, rate));
    /// assert_eq!(result.err(), Some(SpecError::InvalidSampleRate(rate)));
    /// ```
    pub fn new(spec: SignalSpec) -> Result<Self, SpecError> {
        let channel_count = spec.channels.channels();
        if channel_count.count() == 0 {
            return Err(SpecError::NoChannels);
        }
        let bytes_per_frame = u16::try_from(channel_count.count() * bytes_per_sample::<S>())
            .map_err(|_| SpecError::TooManyChannels(channel_count))?;
        let sample_rate = spec.sample_rate.get() as u32;
        if sample_rate == 0 || f64::from(sample_rate) != spec.sample_rate.get() {
            return Err(SpecError::InvalidSampleRate(spec.sample_rate));
        }
        let bytes_per_second = sample_rate
            .checked_mul(u32::from(bytes_per_frame))
            .ok_or(SpecError::ByteRateTooHigh)?;
        let channel_layout = ChannelLayout::from_channel_map(&spec.channels)
            .ok_or(SpecError::UnsupportedChannelMap)?;
        let is_plain_pcm = !S::IS_FLOAT
            && S::BITS <= 16
            && (spec.channels == ChannelMap::MONO || spec.channels == ChannelMap::STEREO);
        Ok(Self {
            channel_count,
            sample_rate,
            bytes_per_second,
            bytes_per_frame,
            channel_layout: (!is_plain_pcm).then_some(channel_layout),
            has_size_chunk: false,
            frames: 0,
            metadata: MetadataChunks::default(),
            sample: PhantomData,
        })
    }

    /// Creates an encoder for a new file that can become larger than 4 GiB.
    ///
    /// The header reserves 36 bytes for 64-bit sizes. The file is a normal WAV file until it does
    /// not fit in 4 GiB. From then on, the header is the one of an RF64 file, which programs
    /// without support for RF64 cannot read. The length of the header stays the same.
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `spec` exactly.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::Encoder;
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// let encoder = Encoder::<f32>::new_rf64(spec)?;
    /// assert!(encoder.header().as_bytes().starts_with(b"RIFF"));
    ///
    /// let six_hours = Frame::new(6 * 60 * 60 * 48_000);
    /// let encoder = Encoder::<f32>::resume_rf64(spec, six_hours)?;
    /// assert!(encoder.header().as_bytes().starts_with(b"RF64"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new_rf64(spec: SignalSpec) -> Result<Self, SpecError> {
        Ok(Self {
            has_size_chunk: true,
            ..Self::new(spec)?
        })
    }

    /// Creates an encoder that continues an existing file at `position`.
    ///
    /// `position` is the number of frames already in the file. The [`header`](Self::header) of the
    /// returned encoder describes those frames, so this method can also repair a file whose header
    /// was never updated.
    ///
    /// The file must have been written by an encoder with the same `spec` and sample format. If
    /// [`new_rf64`](Self::new_rf64) created that encoder, use [`resume_rf64`](Self::resume_rf64)
    /// instead: its header is longer, and the file has `JUNK` or `ds64` at byte 12.
    ///
    /// Write the next block directly after the existing frames, at `position * bytes_per_frame`
    /// bytes after the header, not at the end of the file: a finished file can end with a padding
    /// byte, and with chunks such as markers. The encoder does not keep those chunks, so set them
    /// again.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::Spec`] if a WAV file cannot represent `spec` exactly, or
    /// [`EncodeError::TooLong`] if the file cannot hold `position` frames.
    ///
    /// # Examples
    ///
    /// A program stopped before it finished its file. The header still says there are no frames:
    ///
    /// ```
    /// use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::{Encoder, Header};
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut encoder = Encoder::<i16>::new(spec)?;
    /// let mut file = encoder.header().as_bytes().to_vec();
    /// encoder.encode(Interleaved::mono(&[1, 2]), &mut file)?;
    /// assert_eq!(Header::parse(&file)?.frames(), Frame::ZERO);
    ///
    /// // Continue after the 2 frames that are there.
    /// let mut encoder = Encoder::<i16>::resume(spec, Frame::new(2))?;
    /// encoder.encode(Interleaved::mono(&[3]), &mut file)?;
    /// let header = encoder.finish(&mut file);
    /// file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    ///
    /// let expected = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]);
    /// assert_eq!(tutti_wav::decode(&file)?, AnyAudioBuf::from(expected));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn resume(spec: SignalSpec, position: Frame) -> Result<Self, EncodeError> {
        let mut encoder = Self::new(spec)?;
        encoder.add_frames(position.get())?;
        Ok(encoder)
    }

    /// Creates an encoder that continues an existing file, which can become larger than 4 GiB, at
    /// `position`.
    ///
    /// This is [`resume`](Self::resume) for a file written by an encoder that
    /// [`new_rf64`](Self::new_rf64) or this method created. The header of other files has no space
    /// for 64-bit sizes, so it would overwrite their first samples.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::Spec`] if a WAV file cannot represent `spec` exactly, or
    /// [`EncodeError::TooLong`] if the file cannot hold `position` frames.
    ///
    /// # Examples
    ///
    /// See [`new_rf64`](Self::new_rf64) for an example.
    pub fn resume_rf64(spec: SignalSpec, position: Frame) -> Result<Self, EncodeError> {
        let mut encoder = Self::new_rf64(spec)?;
        encoder.add_frames(position.get())?;
        Ok(encoder)
    }

    /// Encodes `block` and appends the bytes to `buf`.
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
    /// See [`Encoder`](Self#examples) for an example.
    ///
    /// A block with the wrong number of channels is refused, and nothing is written:
    ///
    /// ```
    /// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::{EncodeError, Encoder};
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// let mut encoder = Encoder::<i16>::new(spec)?;
    /// let mut bytes = Vec::new();
    /// let result = encoder.encode(Interleaved::mono(&[1, 2]), &mut bytes);
    /// assert!(matches!(result, Err(EncodeError::ChannelCountMismatch { .. })));
    /// assert_eq!((bytes.len(), encoder.position()), (0, Frame::ZERO));
    ///
    /// encoder.encode(Interleaved::new(&[1, 2], ChannelCount::STEREO)?, &mut bytes)?;
    /// assert_eq!((bytes.len(), encoder.position()), (4, Frame::new(1)));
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
        self.add_frames(block.frames().get() as u64)?;
        buf.reserve(block.samples().len() * bytes_per_sample::<S>());
        for sample in block.samples() {
            buf.extend_from_slice(sample.to_le_bytes().as_ref());
        }
        Ok(())
    }

    /// Sets the instrument to store in the file, instead of any previous one.
    ///
    /// Its [`faults`](Instrument::faults) are not stored. The base note offset and the fractions of
    /// the loops are rounded to a multiple of 2^-32 semitones and frames.
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `instrument`, or if the file has not enough
    /// space for it. The encoder is then unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::{Encoder, Instrument, Loop, Marker, Markers};
    ///
    /// let mut encoder = Encoder::new(SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000))?;
    /// let mut instrument = Instrument::new(69);
    /// instrument.loops.push(Loop::new(Frame::new(20)..Frame::new(80)));
    /// encoder.set_instrument(&instrument)?;
    /// encoder.set_markers(&[Marker::new(Frame::new(20), "Sustain")])?;
    ///
    /// let mut file = encoder.header().as_bytes().to_vec();
    /// encoder.encode(Interleaved::mono(&[0i16; 100]), &mut file)?;
    /// let header = encoder.finish(&mut file);
    /// file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    /// assert_eq!(Instrument::parse(&file)?, Some(instrument));
    /// assert_eq!(Markers::parse(&file)?.map(|markers| markers.markers.len()), Some(1));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_instrument(&mut self, instrument: &Instrument) -> Result<(), MetadataError> {
        let sample_rate = SampleRate::from_hz(self.sample_rate).unwrap_or(SampleRate::HZ_48000);
        let chunk = encode_chunk(b"smpl", &instrument.encode(sample_rate)?)?;
        self.set_metadata(MetadataChunks {
            instrument: chunk,
            ..self.metadata.clone()
        })
    }

    /// Sets the markers to store in the file, instead of any previous ones.
    ///
    /// They keep their order. If there are none, the file has no chunk for them. Encoders from
    /// [`new_rf64`](Self::new_rf64) and [`resume_rf64`](Self::resume_rf64) can also store markers
    /// after the first 2^32 frames. All markers are then in an `r64m` chunk, which few programs can
    /// read.
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `markers`, or if the file has not enough
    /// space for them. The encoder is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`set_instrument`](Self::set_instrument) for an example, which also sets a marker.
    pub fn set_markers(&mut self, markers: &[Marker]) -> Result<(), MetadataError> {
        let chunks = encode_markers(markers, self.has_size_chunk)?;
        self.set_metadata(MetadataChunks {
            markers: chunks,
            ..self.metadata.clone()
        })
    }

    /// Sets the broadcast extension to store in the file, instead of any previous one.
    ///
    /// Its [`faults`](BroadcastExtension::faults) are not stored. The loudness is rounded to two
    /// decimal places, as the specification requires. Texts should be ASCII, but this is not
    /// checked.
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `extension`, or if the file has not enough
    /// space for it. The encoder is then unchanged.
    ///
    /// # Examples
    ///
    /// Saying that a recording starts one second after midnight:
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::{BroadcastExtension, Encoder};
    ///
    /// let mut encoder = Encoder::new(SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000))?;
    /// let mut extension = BroadcastExtension::new();
    /// extension.description = b"Take 3".to_vec();
    /// extension.time_reference = Frame::new(48_000);
    /// encoder.set_broadcast_extension(&extension)?;
    ///
    /// let mut file = encoder.header().as_bytes().to_vec();
    /// encoder.encode(Interleaved::mono(&[0i16; 100]), &mut file)?;
    /// let header = encoder.finish(&mut file);
    /// file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    /// assert_eq!(BroadcastExtension::parse(&file)?, Some(extension));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_broadcast_extension(
        &mut self,
        extension: &BroadcastExtension,
    ) -> Result<(), MetadataError> {
        let chunk = encode_chunk(b"bext", &extension.encode()?)?;
        self.set_metadata(MetadataChunks {
            extension: chunk,
            ..self.metadata.clone()
        })
    }

    /// Sets the texts that describe the file, such as its title, instead of any previous ones.
    ///
    /// They keep their order. If there are none, the file has no chunk for them.
    ///
    /// The specification says that texts are in ISO 8859-1. Other characters have no standard
    /// encoding, but many programs expect UTF-8. The bytes are stored as they are.
    ///
    /// # Errors
    ///
    /// Returns an error if a text contains a null character, if an identifier is not printable
    /// ASCII, or if the file has not enough space for the texts. The encoder is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`Info`](crate::Info#examples) for an example.
    pub fn set_info(&mut self, texts: &[InfoText]) -> Result<(), MetadataError> {
        let chunk = encode_info(texts)?;
        self.set_metadata(MetadataChunks {
            info: chunk,
            ..self.metadata.clone()
        })
    }

    fn set_metadata(&mut self, metadata: MetadataChunks) -> Result<(), MetadataError> {
        let previous = core::mem::replace(&mut self.metadata, metadata);
        if self.max_riff_len() < self.riff_len(0, 1) + self.metadata.len()
            || self.max_frames() < self.frames
        {
            self.metadata = previous;
            return Err(MetadataError::TooLong);
        }
        Ok(())
    }

    /// Finishes the file, appending any final bytes to `buf` and returning the final header.
    ///
    /// The final bytes are a padding byte if the samples occupy an odd number of bytes, followed by
    /// the broadcast extension, texts, markers and instrument. Without any of them, there are none.
    ///
    /// See [`Encoder`](Self#examples) for an example.
    pub fn finish(self, buf: &mut Vec<u8>) -> HeaderBytes {
        let padding_len = self.data_len() % 2;
        if padding_len == 1 {
            buf.push(0);
        }
        buf.extend_from_slice(&self.metadata.extension);
        buf.extend_from_slice(&self.metadata.info);
        buf.extend_from_slice(&self.metadata.markers);
        buf.extend_from_slice(&self.metadata.instrument);
        self.header_with_end(padding_len + self.metadata.len())
    }

    /// Returns the header for the frames encoded so far.
    #[must_use]
    pub fn header(&self) -> HeaderBytes {
        self.header_with_end(0)
    }

    /// Returns the position of the next frame, which is the number of frames in the file.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.frames)
    }

    /// Returns the number of frames that can still be added to the file.
    ///
    /// The instrument, markers, broadcast extension and texts reduce it.
    #[must_use]
    pub fn remaining_frames(&self) -> Samples {
        Samples::saturating_from(self.max_frames() - self.frames)
    }

    fn add_frames(&mut self, additional: u64) -> Result<(), EncodeError> {
        let max_frames = self.max_frames();
        self.frames = self
            .frames
            .checked_add(additional)
            .filter(|&frames| frames <= max_frames)
            .ok_or(EncodeError::TooLong {
                max_frames: Frame::new(max_frames),
            })?;
        Ok(())
    }

    /// Returns the size of the encoded samples in bytes, without padding.
    pub(crate) fn data_len(&self) -> u64 {
        self.frames * u64::from(self.bytes_per_frame)
    }

    /// Returns the maximum value of the RIFF size field.
    fn max_riff_len(&self) -> u64 {
        if self.has_size_chunk {
            // The size of the file is 8 bytes more than the RIFF size.
            u64::MAX - CHUNK_HEADER_LEN as u64
        } else {
            u64::from(u32::MAX)
        }
    }

    /// Returns the maximum number of frames in the file, with space for a padding byte.
    fn max_frames(&self) -> u64 {
        let other_len = self.riff_len(0, 1) + self.metadata.len();
        (self.max_riff_len() - other_len) / u64::from(self.bytes_per_frame)
    }

    /// Returns the value of the RIFF size field, which excludes the first chunk header.
    ///
    /// `end_len` is the size of what follows the samples.
    fn riff_len(&self, data_len: u64, end_len: u64) -> u64 {
        (self.header_len() - CHUNK_HEADER_LEN) as u64 + data_len + end_len
    }

    const fn header_len(&self) -> usize {
        let format_chunk_len = if self.channel_layout.is_some() {
            EXTENSIBLE_FORMAT_CHUNK_LEN
        } else {
            PLAIN_FORMAT_CHUNK_LEN
        };
        let fact_chunk_len = if S::IS_FLOAT { FACT_CHUNK_LEN } else { 0 };
        let size_chunk_len = if self.has_size_chunk {
            SIZE_CHUNK_LEN
        } else {
            0
        };
        RIFF_HEADER_LEN + size_chunk_len + format_chunk_len + fact_chunk_len + CHUNK_HEADER_LEN
    }

    /// Returns the header of a file with `end_len` bytes after the samples.
    fn header_with_end(&self, end_len: u64) -> HeaderBytes {
        // This does not depend on `end_len`, so `header` and `finish` choose the same format.
        let max_end_len = 1 + self.metadata.len();
        let is_rf64 = self.riff_len(self.data_len(), max_end_len) > u64::from(u32::MAX);
        // `max_frames` guarantees that every size fits in a `u32` if the file is not RF64. If it is,
        // `u32::MAX` means that the size is in the `ds64` chunk.
        let size = |size: u64| if is_rf64 { u32::MAX } else { size as u32 };
        let data_len = self.data_len();
        let riff_len = self.riff_len(data_len, end_len);
        let bits_per_sample = S::BITS as u16;
        let format_tag = if S::IS_FLOAT {
            FORMAT_FLOAT
        } else {
            FORMAT_PCM
        };

        let mut header = HeaderBytes::new();
        header.extend_from_slice(if is_rf64 { b"RF64" } else { b"RIFF" });
        header.push_u32(size(riff_len));
        header.extend_from_slice(b"WAVE");

        if self.has_size_chunk {
            header.extend_from_slice(if is_rf64 { b"ds64" } else { b"JUNK" });
            header.push_u32((SIZE_CHUNK_LEN - CHUNK_HEADER_LEN) as u32);
            for value in [riff_len, data_len, self.frames] {
                header.push_u64(if is_rf64 { value } else { 0 });
            }
            header.push_u32(0); // The number of sizes of other chunks.
        }

        header.extend_from_slice(b"fmt ");
        if self.channel_layout.is_some() {
            header.push_u32(40);
            header.push_u16(FORMAT_EXTENSIBLE);
        } else {
            header.push_u32(16);
            header.push_u16(format_tag);
        }
        header.push_u16(self.channel_count.count() as u16);
        header.push_u32(self.sample_rate);
        header.push_u32(self.bytes_per_second);
        header.push_u16(self.bytes_per_frame);
        header.push_u16(bits_per_sample);
        if let Some(channel_layout) = self.channel_layout {
            let (speaker_mask, guid_suffix) = match channel_layout {
                ChannelLayout::SpeakerMask(mask) => (mask, STANDARD_GUID_SUFFIX),
                ChannelLayout::Ambisonic => (0, AMBISONIC_GUID_SUFFIX),
            };
            header.push_u16(22); // The size of the remaining fields.
            header.push_u16(bits_per_sample); // The valid bits per sample.
            header.push_u32(speaker_mask);
            header.push_u16(format_tag);
            header.extend_from_slice(&guid_suffix);
        }

        // A `fact` chunk is required for formats other than PCM. Integer samples are PCM, also in an
        // extensible file.
        if S::IS_FLOAT {
            header.extend_from_slice(b"fact");
            header.push_u32(4);
            header.push_u32(size(self.frames));
        }

        header.extend_from_slice(b"data");
        header.push_u32(size(data_len));
        header
    }
}
