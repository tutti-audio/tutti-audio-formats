//! Parsing of the header of an AIFF file.

use tutti_buffers::{ChannelCount, SampleFormat, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::chunk::ChunkRange;
use crate::compression::{FRAMES_PER_PACKET, PACKET_LEN};
use crate::{AiffSample, Compression, DecodeError, Decoder, channel_layout, extended};

/// The version of the AIFF-C specification (`AIFCVersion1`).
pub(crate) const AIFF_C_VERSION: u32 = 0xA280_5140;
/// The compression type of 32-bit floats.
pub(crate) const COMPRESSION_FLOAT_32: &[u8; 4] = b"fl32";
/// The compression type of 64-bit floats.
pub(crate) const COMPRESSION_FLOAT_64: &[u8; 4] = b"fl64";

/// An error returned when the header of an AIFF file cannot be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HeaderError {
    /// The data does not start with the `FORM` identifier and the type `AIFF` or `AIFC`.
    #[error("not an AIFF file")]
    NotAiff,
    /// The data ends too early.
    ///
    /// If the file has at least `needed` bytes, try again with more of it. Otherwise, the file is
    /// incomplete.
    #[error("at least {needed} bytes of the file are needed")]
    Truncated {
        /// The minimum number of bytes needed, counted from the start of the file.
        needed: u64,
    },
    /// There is no `COMM` chunk.
    #[error("there is no `COMM` chunk")]
    MissingCommonChunk,
    /// There is no `SSND` chunk, but the file is not empty.
    #[error("there is no `SSND` chunk")]
    MissingSoundDataChunk,
    /// The `COMM` chunk is too short.
    #[error("a `COMM` chunk of {0} bytes is too short")]
    CommonChunkTooShort(u32),
    /// The `SSND` chunk is too short for the number of frames in the file.
    #[error("the `SSND` chunk has {found} bytes, but needs {expected}")]
    SoundDataChunkTooShort {
        /// The size needed for the frames, in bytes.
        expected: u64,
        /// The size of the chunk, in bytes.
        found: u64,
    },
    /// The compression type is not supported.
    ///
    /// The supported types are `NONE`, `sowt`, `fl32`, `FL32`, `fl64`, `FL64` and those of
    /// [`Compression`].
    #[error("compression type `{}` is not supported", .0.escape_ascii())]
    UnsupportedCompression([u8; 4]),
    /// The number of bits per sample is not between 1 and 32.
    #[error("{0} bits per sample is not between 1 and 32")]
    InvalidBitsPerSample(u16),
    /// The number of channels is not between 1 and 32767.
    #[error("{0:?} is not between 1 and 32767 channels")]
    InvalidChannelCount(ChannelCount),
    /// The sample rate is not a positive number.
    #[error("the sample rate is not a positive number")]
    InvalidSampleRate,
    /// The `CHAN` chunk is too short, or has a different channel count than the file.
    #[error("the `CHAN` chunk does not match the file")]
    InvalidChannelLayout,
    /// The layout tag in the `CHAN` chunk is not supported.
    #[error("channel layout tag {0:#010x} is not supported")]
    UnsupportedChannelLayout(u32),
}

/// How the samples are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    BigEndian(SampleFormat),
    LittleEndian(SampleFormat),
    Compressed(Compression),
}

impl Encoding {
    /// Returns the number of frames that are stored together.
    const fn frames_per_packet(self) -> usize {
        match self {
            Self::Compressed(Compression::ImaAdpcm) => FRAMES_PER_PACKET,
            _ => 1,
        }
    }

    /// Returns the size of these frames in bytes, which is not zero.
    fn bytes_per_packet(self, channel_count: ChannelCount) -> u64 {
        let bytes_per_channel = match self {
            Self::BigEndian(sample_format) | Self::LittleEndian(sample_format) => {
                match sample_format {
                    SampleFormat::I8 => 1,
                    SampleFormat::I16 => 2,
                    SampleFormat::I24 => 3,
                    SampleFormat::F64 => 8,
                    _ => 4,
                }
            }
            Self::Compressed(Compression::ALaw | Compression::MuLaw) => 1,
            Self::Compressed(Compression::ImaAdpcm) => PACKET_LEN as u64,
        };
        channel_count.count() as u64 * bytes_per_channel
    }
}

/// The parsed header of an AIFF file.
///
/// The header describes the samples and where they are in the file. Once it is parsed, frames can
/// be read in any order with a [`Decoder`].
///
/// # Examples
///
/// ```
/// use tutti_buffers::{AudioBuf, SampleFormat};
/// use tutti_units::{Frame, SampleRate};
/// use tutti_aiff::Header;
///
/// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]))?;
/// let header = Header::parse(&file)?;
/// assert_eq!(header.sample_format(), SampleFormat::I16);
/// assert_eq!(header.frames(), Frame::new(3));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    spec: SignalSpec,
    encoding: Encoding,
    frames: u64,
    data_start: u64,
    stated_file_len: u64,
}

impl Header {
    /// Parses the header at the start of `bytes`.
    ///
    /// `bytes` can be the whole file or only the start of it. In most files, the header ends where
    /// the samples begin. AIFF also allows the `COMM` chunk to follow the samples, and parsing such
    /// a file needs all of the bytes up to the end of that chunk. A `CHAN` chunk that follows both
    /// the samples and the `COMM` chunk is ignored.
    ///
    /// The size of the file that the header states only matters if a chunk is missing: it shows
    /// whether `bytes` should continue. If the size is too small, `bytes` should therefore be the
    /// whole file. [`stated_file_len`](Self::stated_file_len) returns the size.
    ///
    /// # Errors
    ///
    /// Returns [`HeaderError::Truncated`] if `bytes` ends before the header does. Returns another
    /// error if the header is invalid or not supported.
    ///
    /// # Examples
    ///
    /// A file that is cut off inside its header, and data of another format:
    ///
    /// ```
    /// use tutti_aiff::{Header, HeaderError};
    /// use tutti_buffers::AudioBuf;
    /// use tutti_units::SampleRate;
    ///
    /// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]))?;
    /// assert!(matches!(Header::parse(&file[..20]), Err(HeaderError::Truncated { .. })));
    /// assert_eq!(Header::parse(b"RIFF"), Err(HeaderError::NotAiff));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<Self, HeaderError> {
        // Compare the bytes that are present, so that other files are rejected early.
        let form_id = &bytes[..bytes.len().min(4)];
        let form_type = bytes.get(8..bytes.len().min(12)).unwrap_or_default();
        let is_aiff_c = b"AIFC".starts_with(form_type);
        if !b"FORM".starts_with(form_id) || !(is_aiff_c || b"AIFF".starts_with(form_type)) {
            return Err(HeaderError::NotAiff);
        }
        let _: [u8; 12] = read_array(bytes, 0)?;
        let stated_file_len = stated_file_len(bytes);

        let mut common: Option<CommonChunk> = None;
        let mut channel_layout = None;
        let mut sound_data = None;
        let mut offset = ChunkRange::FIRST;
        while common.is_none() || sound_data.is_none() {
            // An empty file needs no `SSND` chunk, so nothing is missing at the stated end.
            if offset >= stated_file_len && common.as_ref().is_some_and(|common| common.frames == 0)
            {
                break;
            }
            let Some(chunk) = ChunkRange::parse(bytes, offset) else {
                if offset >= stated_file_len {
                    break;
                }
                return Err(HeaderError::Truncated { needed: offset + 8 });
            };
            match &chunk.id {
                b"COMM" if common.is_none() => {
                    common = Some(CommonChunk::parse(
                        bytes,
                        chunk.start,
                        chunk.len,
                        is_aiff_c,
                    )?);
                }
                b"CHAN" if channel_layout.is_none() => {
                    channel_layout = Some(read_slice(bytes, chunk.start, u64::from(chunk.len))?);
                }
                b"SSND" if sound_data.is_none() => {
                    let sound_offset: [u8; 4] = read_array(bytes, chunk.start)?;
                    sound_data = Some(SoundDataChunk {
                        data_start: chunk.start + 8 + u64::from(read_u32(&sound_offset, 0)),
                        end: chunk.end(),
                    });
                }
                _ => {}
            }
            offset = chunk.next();
        }

        let common = common.ok_or(HeaderError::MissingCommonChunk)?;
        let frames_per_packet = common.encoding.frames_per_packet() as u64;
        let bytes_per_packet = common.encoding.bytes_per_packet(common.channel_count);
        let mut frames = u64::from(common.frames);
        let data_start = match sound_data {
            Some(sound_data) => {
                let found = sound_data.end.saturating_sub(sound_data.data_start);
                // Many programs store the number of packets instead of the number of frames, and
                // libsndfile half of it for stereo.
                let packets = found / bytes_per_packet;
                let is_in_last_packet = frames.div_ceil(frames_per_packet) >= packets;
                if frames_per_packet > 1 && (frames == packets || !is_in_last_packet) {
                    frames = packets * frames_per_packet;
                }
                let expected = frames.div_ceil(frames_per_packet) * bytes_per_packet;
                if found < expected {
                    return Err(HeaderError::SoundDataChunkTooShort { expected, found });
                }
                sound_data.data_start
            }
            None if common.frames == 0 => stated_file_len,
            None => return Err(HeaderError::MissingSoundDataChunk),
        };
        let channel_map = match channel_layout {
            Some(layout) => channel_layout::decode(layout, common.channel_count)?,
            None => channel_layout::default_channel_map(common.channel_count),
        };
        Ok(Self {
            spec: SignalSpec::new(channel_map, common.sample_rate),
            encoding: common.encoding,
            frames,
            data_start,
            stated_file_len,
        })
    }

    /// Returns this header with its samples limited to those in a file of `file_len` bytes.
    ///
    /// Use this method to read an incomplete file, whose header describes more samples than the
    /// file contains.
    ///
    /// # Examples
    ///
    /// Reading a file that lost its last frame:
    ///
    /// ```
    /// use tutti_aiff::Header;
    /// use tutti_buffers::AudioBuf;
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]))?;
    /// let cut = &file[..file.len() - 2];
    /// let header = Header::parse(cut)?;
    /// assert_eq!(header.frames(), Frame::new(3)); // what the header says
    /// assert!(tutti_aiff::decode(cut).is_err());
    ///
    /// assert_eq!(header.with_file_len(cut.len() as u64).frames(), Frame::new(2));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn with_file_len(mut self, file_len: u64) -> Self {
        let data_len = file_len.saturating_sub(self.data_start);
        let frames = data_len / self.bytes_per_packet() * self.frames_per_packet().get() as u64;
        self.frames = self.frames.min(frames);
        self
    }

    /// Returns the size of the file that the header states, in bytes.
    ///
    /// This is the size of the `FORM` chunk with its header. It differs from the size of the actual
    /// file if the file is incomplete, if a program appended data without updating the header, or
    /// if the size was not known when the header was written.
    #[must_use]
    pub const fn stated_file_len(&self) -> u64 {
        self.stated_file_len
    }

    /// Returns the channel map and sample rate.
    ///
    /// The channel map is [`Discrete`] if the file does not specify the speakers. Without a `CHAN`
    /// chunk, AIFF defines the speakers of files with one, two, three and six channels. A sample
    /// rate with more precision than an `f64` is rounded.
    ///
    /// [`Discrete`]: tutti_buffers::ChannelMap::Discrete
    #[must_use]
    pub const fn spec(&self) -> SignalSpec {
        self.spec
    }

    /// Returns the format of the samples. This is `i16` for a compressed file.
    #[must_use]
    pub const fn sample_format(&self) -> SampleFormat {
        match self.encoding {
            Encoding::BigEndian(sample_format) | Encoding::LittleEndian(sample_format) => {
                sample_format
            }
            Encoding::Compressed(_) => SampleFormat::I16,
        }
    }

    /// Returns the compression format, or `None` if the samples are not compressed.
    #[must_use]
    pub const fn compression(&self) -> Option<Compression> {
        match self.encoding {
            Encoding::Compressed(compression) => Some(compression),
            Encoding::BigEndian(_) | Encoding::LittleEndian(_) => None,
        }
    }

    /// Returns the number of frames, which is also the position of the end of the file.
    ///
    /// The header of an ADPCM file states this number according to the specification, but many
    /// programs store the number of packets instead. If the stated number is not that of a frame in
    /// the last packet, or is the number of packets, this method returns the number of frames in
    /// all packets.
    #[must_use]
    pub const fn frames(&self) -> Frame {
        Frame::new(self.frames)
    }

    /// Returns the number of frames that can only be decoded together.
    ///
    /// This is 1, except for ADPCM. Each packet of ADPCM needs to be decoded from its start, so it
    /// is faster to decode a multiple of this number of frames, starting at a multiple of it.
    #[must_use]
    pub const fn frames_per_packet(&self) -> Samples {
        Samples::new(self.encoding.frames_per_packet())
    }

    /// Returns a decoder for the samples.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::SampleFormatMismatch`] if `S` is not the
    /// [`sample_format`](Self::sample_format) of the file.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_aiff::Header;
    /// use tutti_buffers::AudioBuf;
    /// use tutti_units::SampleRate;
    ///
    /// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16]))?;
    /// let header = Header::parse(&file)?;
    /// assert!(header.decoder::<i16>().is_ok());
    /// assert!(header.decoder::<f32>().is_err()); // nothing converts the samples
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn decoder<S: AiffSample>(&self) -> Result<Decoder<S>, DecodeError> {
        Decoder::new(*self)
    }

    pub(crate) const fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Returns the position of the first sample in the file, in bytes.
    pub(crate) const fn data_start(&self) -> u64 {
        self.data_start
    }

    /// Returns the size in bytes of the [`frames_per_packet`](Self::frames_per_packet), which is
    /// never zero.
    pub(crate) fn bytes_per_packet(&self) -> u64 {
        self.encoding
            .bytes_per_packet(self.spec.channels.channels())
    }
}

/// The location of the samples in the file, in bytes.
struct SoundDataChunk {
    data_start: u64,
    end: u64,
}

/// The contents of a `COMM` chunk.
struct CommonChunk {
    channel_count: ChannelCount,
    /// The number of frames, or of packets of ADPCM.
    frames: u32,
    encoding: Encoding,
    sample_rate: SampleRate,
}

impl CommonChunk {
    /// Parses the chunk whose body is `len` bytes long and starts at `start`.
    fn parse(bytes: &[u8], start: u64, len: u32, is_aiff_c: bool) -> Result<Self, HeaderError> {
        if len < if is_aiff_c { 22 } else { 18 } {
            return Err(HeaderError::CommonChunkTooShort(len));
        }
        let fields: [u8; 18] = read_array(bytes, start)?;
        let compression_type = if is_aiff_c {
            read_array(bytes, start + 18)?
        } else {
            *b"NONE"
        };
        let [_, _, _, _, _, _, _, _, sample_rate @ ..] = fields;

        let channel_count = ChannelCount::from(read_u16(&fields, 0));
        if !(1..=0x7FFF).contains(&channel_count.count()) {
            return Err(HeaderError::InvalidChannelCount(channel_count));
        }
        let bits_per_sample = read_u16(&fields, 6);
        // Samples are stored in whole bytes. A narrower sample occupies the most significant bits, so
        // reading the whole bytes gives the correct value.
        let integer_format = match bits_per_sample {
            1..=8 => Ok(SampleFormat::I8),
            9..=16 => Ok(SampleFormat::I16),
            17..=24 => Ok(SampleFormat::I24),
            25..=32 => Ok(SampleFormat::I32),
            _ => Err(HeaderError::InvalidBitsPerSample(bits_per_sample)),
        };
        let encoding = match &compression_type {
            b"NONE" => Encoding::BigEndian(integer_format?),
            b"sowt" => Encoding::LittleEndian(integer_format?),
            COMPRESSION_FLOAT_32 | b"FL32" => Encoding::BigEndian(SampleFormat::F32),
            COMPRESSION_FLOAT_64 | b"FL64" => Encoding::BigEndian(SampleFormat::F64),
            b"alaw" | b"ALAW" => Encoding::Compressed(Compression::ALaw),
            b"ulaw" | b"ULAW" => Encoding::Compressed(Compression::MuLaw),
            b"ima4" => Encoding::Compressed(Compression::ImaAdpcm),
            _ => return Err(HeaderError::UnsupportedCompression(compression_type)),
        };
        let sample_rate = extended::decode(sample_rate)
            .and_then(SampleRate::new)
            .ok_or(HeaderError::InvalidSampleRate)?;
        Ok(Self {
            channel_count,
            frames: read_u32(&fields, 2),
            encoding,
            sample_rate,
        })
    }
}

/// Returns `len` bytes of the file, starting at `offset`.
fn read_slice(bytes: &[u8], offset: u64, len: u64) -> Result<&[u8], HeaderError> {
    let end = offset + len;
    usize::try_from(offset)
        .ok()
        .zip(usize::try_from(end).ok())
        .and_then(|(start, end)| bytes.get(start..end))
        .ok_or(HeaderError::Truncated { needed: end })
}

/// Reads `N` bytes of the file, starting at `offset`.
fn read_array<const N: usize>(bytes: &[u8], offset: u64) -> Result<[u8; N], HeaderError> {
    let slice = read_slice(bytes, offset, N as u64)?;
    Ok(core::array::from_fn(|index| slice[index]))
}

/// Returns the size of the file that its first 8 bytes state, in bytes.
pub(crate) fn stated_file_len(bytes: &[u8]) -> u64 {
    8 + u64::from(read_u32(bytes, 4))
}

pub(crate) fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

pub(crate) fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}
