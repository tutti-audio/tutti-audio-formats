//! Encoding of samples as the bytes of an AIFF file.

use alloc::vec::Vec;
use core::marker::PhantomData;

use tutti_buffers::{ChannelCount, Interleaved, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::header::{AIFF_C_VERSION, COMPRESSION_FLOAT_32, COMPRESSION_FLOAT_64};
use crate::metadata::{self, MetadataError};
use crate::sample::{AiffSample, bytes_per_sample};
use crate::{Instrument, Marker, TextChunks};
use crate::{channel_layout, extended};

/// An error returned when an AIFF file cannot represent a [`SignalSpec`].
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecError {
    /// The signal has no channels.
    #[error("the signal has no channels")]
    NoChannels,
    /// The signal has more than the maximum of 32767 channels.
    #[error("{0:?} is more than 32767 channels")]
    TooManyChannels(ChannelCount),
    /// The sample rate is too small to be represented.
    #[error("sample rate {} cannot be represented", .0.get())]
    InvalidSampleRate(SampleRate),
    /// An AIFF file cannot represent the channel map.
    ///
    /// Ambisonics other than first-order Furse-Malham B-format, and some speakers, have no channel
    /// label. Use
    /// [`ChannelMap::Discrete`](tutti_buffers::ChannelMap::Discrete) to store the channels without
    /// speakers.
    #[error("an AIFF file cannot represent the channel map")]
    UnsupportedChannelMap,
}

/// An error returned when samples cannot be encoded.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// An AIFF file cannot represent the signal.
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
    /// The file would be larger than 2 GiB.
    #[error("the file cannot hold more than {} frames", max_frames.get())]
    TooLong {
        /// The maximum number of frames in the file.
        max_frames: Frame,
    },
}

/// The encoded header of an AIFF file, which contains every byte before the first sample.
///
/// The header stores the size of the file, so its contents change as the file grows. Its length
/// does not change, so a newer header can overwrite an older one at the start of the file.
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

impl From<HeaderBytes> for Vec<u8> {
    fn from(header: HeaderBytes) -> Self {
        header.0
    }
}

/// Encodes blocks of samples as the bytes of an AIFF file.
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
/// Integer samples are stored in an AIFF file, and floats in an AIFF-C file. The channel map is
/// stored in a `CHAN` chunk unless it is the default for the channel count. The maximum file size
/// is 2 GiB, because AIFF stores sizes as signed 32-bit integers.
///
/// # Examples
///
/// ```
/// use std::io::{Cursor, Seek, Write};
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_aiff::Encoder;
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
/// assert_eq!(file.get_ref().len(), 54 + 4 * 2 * 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct Encoder<S: AiffSample> {
    channel_count: ChannelCount,
    /// The sample rate as an extended float.
    sample_rate: [u8; 10],
    /// The contents of the `CHAN` chunk, or `None` if the channel map is the default.
    channel_layout: Option<Vec<u8>>,
    frames: u64,
    /// The maximum number of frames in the file.
    max_frames: u64,
    instrument: Option<Instrument>,
    markers: Vec<Marker>,
    /// The chunks of the instrument and markers, which are written after the samples.
    metadata: Vec<u8>,
    /// The text chunks, which are written after the others.
    texts: Vec<u8>,
    sample: PhantomData<fn(S)>,
}

impl<S: AiffSample> Encoder<S> {
    /// Creates an encoder for a new file.
    ///
    /// # Errors
    ///
    /// Returns an error if an AIFF file cannot represent `spec` exactly.
    ///
    /// # Examples
    ///
    /// See [`Encoder`](Self#examples) for an example. A signal needs at least one channel:
    ///
    /// ```
    /// use tutti_aiff::{Encoder, SpecError};
    /// use tutti_buffers::{ChannelCount, ChannelMap, SignalSpec};
    /// use tutti_units::SampleRate;
    ///
    /// let channels = ChannelMap::Discrete(ChannelCount::EMPTY);
    /// let result = Encoder::<i16>::new(SignalSpec::new(channels, SampleRate::HZ_48000));
    /// assert_eq!(result.err(), Some(SpecError::NoChannels));
    /// ```
    pub fn new(spec: SignalSpec) -> Result<Self, SpecError> {
        let channel_count = spec.channels.channels();
        match channel_count.count() {
            0 => return Err(SpecError::NoChannels),
            1..=0x7FFF => {}
            _ => return Err(SpecError::TooManyChannels(channel_count)),
        }
        let sample_rate = extended::encode(spec.sample_rate.get())
            .ok_or(SpecError::InvalidSampleRate(spec.sample_rate))?;
        let channel_layout = if spec.channels == channel_layout::default_channel_map(channel_count)
        {
            None
        } else {
            Some(channel_layout::encode(&spec.channels).ok_or(SpecError::UnsupportedChannelMap)?)
        };
        let mut encoder = Self {
            channel_count,
            sample_rate,
            channel_layout,
            frames: 0,
            max_frames: 0,
            instrument: None,
            markers: Vec::new(),
            metadata: Vec::new(),
            texts: Vec::new(),
            sample: PhantomData,
        };
        encoder.max_frames = encoder.max_frames_with(0).unwrap_or(0);
        Ok(encoder)
    }

    /// Returns the maximum number of frames in a file with `metadata_len` bytes after the samples,
    /// or `None` if there is no space for them.
    fn max_frames_with(&self, metadata_len: usize) -> Option<u64> {
        // Reserve space for a padding byte.
        let max_form_len = i32::MAX as u64 - 1;
        let header_len = self.header().as_bytes().len() as u64 - 8;
        let max_data_len = max_form_len.checked_sub(header_len + metadata_len as u64)?;
        Some(max_data_len / self.bytes_per_frame())
    }

    /// Creates an encoder that continues an existing file at `position`.
    ///
    /// `position` is the number of frames already in the file. The [`header`](Self::header) of the
    /// returned encoder describes those frames, so this method can also repair a file whose header
    /// was never updated.
    ///
    /// The file must have been written by an encoder with the same `spec` and sample format. Write
    /// the next block directly after the existing frames, at `position * bytes_per_frame` bytes
    /// after the header, not at the end of the file: a finished file can end with a padding byte,
    /// and with chunks such as markers. The encoder does not keep those, so set them again.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::Spec`] if an AIFF file cannot represent `spec` exactly, or
    /// [`EncodeError::TooLong`] if the file cannot hold `position` frames.
    ///
    /// # Examples
    ///
    /// A program stopped before it finished its file. The header still says there are no frames:
    ///
    /// ```
    /// use tutti_aiff::{Encoder, Header};
    /// use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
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
    /// assert_eq!(tutti_aiff::decode(&file)?, AnyAudioBuf::from(expected));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn resume(spec: SignalSpec, position: Frame) -> Result<Self, EncodeError> {
        let mut encoder = Self::new(spec)?;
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
    /// See [`Encoder`](Self#examples) for an example. A block with the wrong number of channels is
    /// refused, and nothing is written:
    ///
    /// ```
    /// use tutti_aiff::{EncodeError, Encoder};
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// let mut encoder = Encoder::<i16>::new(spec)?;
    /// let mut bytes = Vec::new();
    /// let result = encoder.encode(Interleaved::mono(&[1, 2]), &mut bytes);
    /// assert!(matches!(result, Err(EncodeError::ChannelCountMismatch { .. })));
    /// assert_eq!((bytes.len(), encoder.position()), (0, Frame::ZERO));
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
            buf.extend_from_slice(sample.to_be_bytes().as_ref());
        }
        Ok(())
    }

    /// Sets the instrument to store in the file, instead of any previous one.
    ///
    /// Its [`faults`](Instrument::faults) are not stored. AIFF stores the start and end of a loop
    /// as markers. If there is no [marker](Self::set_markers) at one of these positions, the file
    /// has an additional one without a name after the others.
    ///
    /// # Errors
    ///
    /// Returns an error if an AIFF file cannot represent `instrument`, or if the file has not
    /// enough space for it. The encoder is then unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_aiff::{Encoder, Instrument, Loop, Marker, Markers};
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let mut encoder = Encoder::new(SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000))?;
    /// let mut instrument = Instrument::new(69);
    /// instrument.sustain_loop = Some(Loop::new(Frame::new(20)..Frame::new(80)));
    /// encoder.set_instrument(&instrument)?;
    /// encoder.set_markers(&[Marker::new(Frame::new(20), "Sustain")])?;
    ///
    /// let mut file = encoder.header().as_bytes().to_vec();
    /// encoder.encode(Interleaved::mono(&[0i16; 100]), &mut file)?;
    /// let header = encoder.finish(&mut file);
    /// file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    /// assert_eq!(Instrument::parse(&file)?, Some(instrument));
    /// // The end of the loop is also a marker.
    /// assert_eq!(Markers::parse(&file)?.map(|markers| markers.markers.len()), Some(2));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_instrument(&mut self, instrument: &Instrument) -> Result<(), MetadataError> {
        let chunks = metadata::encode(Some(instrument), &self.markers)?;
        self.set_metadata(chunks, self.texts.clone())?;
        self.instrument = Some(instrument.clone());
        Ok(())
    }

    /// Sets the markers to store in the file, instead of any previous ones.
    ///
    /// They keep their order. The file has no times for their comments, which are not known.
    ///
    /// # Errors
    ///
    /// Returns an error if an AIFF file cannot represent `markers`, or if the file has not enough
    /// space for them. The encoder is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`set_instrument`](Self::set_instrument) for an example, which also sets a marker.
    pub fn set_markers(&mut self, markers: &[Marker]) -> Result<(), MetadataError> {
        let chunks = metadata::encode(self.instrument.as_ref(), markers)?;
        self.set_metadata(chunks, self.texts.clone())?;
        self.markers = markers.to_vec();
        Ok(())
    }

    /// Sets the texts to store in the file, such as its name, instead of any previous ones.
    ///
    /// Their [`faults`](TextChunks::faults) are not stored. Texts should be ASCII, but this is not
    /// checked: the bytes are stored as they are.
    ///
    /// # Errors
    ///
    /// Returns an error if a text ends with a null character, or if the file has not enough space
    /// for `texts`. The encoder is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`TextChunks`](crate::TextChunks#examples) for an example.
    pub fn set_text_chunks(&mut self, texts: &TextChunks) -> Result<(), MetadataError> {
        self.set_metadata(self.metadata.clone(), texts.encode()?)
    }

    fn set_metadata(&mut self, metadata: Vec<u8>, texts: Vec<u8>) -> Result<(), MetadataError> {
        self.max_frames = self
            .max_frames_with(metadata.len() + texts.len())
            .filter(|max_frames| self.frames <= *max_frames)
            .ok_or(MetadataError::TooLong)?;
        self.metadata = metadata;
        self.texts = texts;
        Ok(())
    }

    /// Finishes the file, appending any final bytes to `buf` and returning the final header.
    ///
    /// The final bytes are a padding byte if the samples occupy an odd number of bytes, followed by
    /// the markers, instrument and texts. Without any of them, there are none.
    ///
    /// See [`Encoder`](Self#examples) for an example.
    pub fn finish(self, buf: &mut Vec<u8>) -> HeaderBytes {
        let padding_len = self.data_len() % 2;
        if padding_len == 1 {
            buf.push(0);
        }
        buf.extend_from_slice(&self.metadata);
        buf.extend_from_slice(&self.texts);
        self.header_with_end(padding_len + (self.metadata.len() + self.texts.len()) as u64)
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
    /// The instrument, markers and texts reduce it.
    #[must_use]
    pub fn remaining_frames(&self) -> Samples {
        Samples::saturating_from(self.max_frames - self.frames)
    }

    fn add_frames(&mut self, additional: u64) -> Result<(), EncodeError> {
        let max_frames = self.max_frames;
        self.frames = self
            .frames
            .checked_add(additional)
            .filter(|&frames| frames <= max_frames)
            .ok_or(EncodeError::TooLong {
                max_frames: Frame::new(max_frames),
            })?;
        Ok(())
    }

    fn bytes_per_frame(&self) -> u64 {
        (self.channel_count.count() * bytes_per_sample::<S>()) as u64
    }

    /// Returns the size of the encoded samples in bytes, without padding.
    pub(crate) fn data_len(&self) -> u64 {
        self.frames * self.bytes_per_frame()
    }

    /// Returns the header of a file with `end_len` bytes after the samples.
    fn header_with_end(&self, end_len: u64) -> HeaderBytes {
        let mut header = Vec::new();
        header.extend_from_slice(b"FORM");
        header.extend_from_slice(&[0; 4]); // The size, which is set below.
        if S::IS_FLOAT {
            header.extend_from_slice(b"AIFC");
            push_chunk(&mut header, b"FVER", &AIFF_C_VERSION.to_be_bytes());
        } else {
            header.extend_from_slice(b"AIFF");
        }

        // `max_frames` guarantees that every size fits in an `i32`.
        let mut common = Vec::new();
        common.extend_from_slice(&(self.channel_count.count() as u16).to_be_bytes());
        common.extend_from_slice(&(self.frames as u32).to_be_bytes());
        common.extend_from_slice(&(S::BITS as u16).to_be_bytes());
        common.extend_from_slice(&self.sample_rate);
        if S::IS_FLOAT {
            let (compression_type, compression_name) = if S::BITS == 32 {
                (COMPRESSION_FLOAT_32, b"32-bit floating point")
            } else {
                (COMPRESSION_FLOAT_64, b"64-bit floating point")
            };
            common.extend_from_slice(compression_type);
            // The name is preceded by its length. Together they have an even size, as required.
            common.push(compression_name.len() as u8);
            common.extend_from_slice(compression_name);
        }
        push_chunk(&mut header, b"COMM", &common);
        if let Some(channel_layout) = &self.channel_layout {
            push_chunk(&mut header, b"CHAN", channel_layout);
        }

        header.extend_from_slice(b"SSND");
        header.extend_from_slice(&(self.data_len() as u32 + 8).to_be_bytes());
        header.extend_from_slice(&[0; 8]); // The offset and block size, which are not used.

        let form_len = header.len() as u64 - 8 + self.data_len() + end_len;
        header[4..8].copy_from_slice(&(form_len as u32).to_be_bytes());
        HeaderBytes(header)
    }
}

/// Appends a chunk whose contents have an even size.
fn push_chunk(header: &mut Vec<u8>, id: &[u8; 4], contents: &[u8]) {
    header.extend_from_slice(id);
    header.extend_from_slice(&(contents.len() as u32).to_be_bytes());
    header.extend_from_slice(contents);
}
