//! Parsing of the header of a WAV file.

use tutti_buffers::{ChannelCount, SampleFormat, SignalSpec};
use tutti_units::{Frame, SampleRate};

use crate::channel_layout::{ChannelLayout, default_channel_map};
use crate::chunk::{ChunkError, ChunkReader, FILE_IDS, read_u32};
use crate::{DecodeError, Decoder, WavSample};

/// The format tag of integer PCM (`WAVE_FORMAT_PCM`).
pub(crate) const FORMAT_PCM: u16 = 0x0001;
/// The format tag of floating-point PCM (`WAVE_FORMAT_IEEE_FLOAT`).
pub(crate) const FORMAT_FLOAT: u16 = 0x0003;
/// The format tag of an extensible header (`WAVE_FORMAT_EXTENSIBLE`).
///
/// The actual format is a GUID, whose first two bytes are a format tag.
pub(crate) const FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// The bytes after the format tag in a standard GUID (`KSDATAFORMAT_SUBTYPE_*`).
pub(crate) const STANDARD_GUID_SUFFIX: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
/// The bytes after the format tag in an ambisonic GUID (`SUBTYPE_AMBISONIC_B_FORMAT_*`).
pub(crate) const AMBISONIC_GUID_SUFFIX: [u8; 14] = [
    0x00, 0x00, 0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0x00, 0x00, 0x00,
];

/// An error returned when the header of a WAV file cannot be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HeaderError {
    /// The data does not start with `RIFF`, `RF64` or `BW64`, followed by `WAVE`.
    #[error("not a WAV file")]
    NotWav,
    /// The data ends too early.
    ///
    /// If the file has at least `needed` bytes, try again with more of it. Otherwise, the file is
    /// incomplete.
    #[error("at least {needed} bytes of the file are needed")]
    Truncated {
        /// The minimum number of bytes needed, counted from the start of the file.
        needed: u64,
    },
    /// The file has 64-bit sizes, but does not start with the `ds64` chunk that contains them.
    #[error("there is no `ds64` chunk at the start of the file")]
    MissingSizeChunk,
    /// The `ds64` chunk is too short for its fields and table.
    #[error("the `ds64` chunk has {found} bytes, but needs {expected}")]
    SizeChunkTooShort {
        /// The size needed, in bytes.
        expected: u64,
        /// The size of the chunk, in bytes.
        found: u32,
    },
    /// There is no `fmt ` chunk before the `data` chunk.
    #[error("there is no `fmt ` chunk before the `data` chunk")]
    MissingFormatChunk,
    /// The `fmt ` chunk is too short for its format.
    #[error("a `fmt ` chunk of {0} bytes is too short")]
    FormatChunkTooShort(u32),
    /// The extension of the `fmt ` chunk is shorter than 22 bytes.
    #[error("a `fmt ` extension of {0} bytes is too short")]
    ExtensionTooShort(u16),
    /// The sample format is not supported.
    ///
    /// The supported formats are integers of up to 32 bits, and floats of 32 or 64 bits.
    #[error("format {format_tag:#06x} with {bits_per_sample} bits per sample is not supported")]
    UnsupportedFormat {
        /// The format tag.
        format_tag: u16,
        /// The number of bits per sample.
        bits_per_sample: u16,
    },
    /// The number of valid bits is greater than the number of bits per sample.
    #[error("{valid_bits} valid bits do not fit in {bits_per_sample} bits per sample")]
    TooManyValidBits {
        /// The number of valid bits.
        valid_bits: u16,
        /// The number of bits per sample.
        bits_per_sample: u16,
    },
    /// The file has no channels.
    #[error("the file has no channels")]
    NoChannels,
    /// The ambisonic channel count is not supported.
    ///
    /// The supported counts are 1, 3 to 9, 11 and 16. The two channels of
    /// a mid-side recording are not an [`AmbisonicFormat`](tutti_buffers::AmbisonicFormat), and the
    /// file format does not define other counts.
    #[error("ambisonics with {0:?} are not supported")]
    UnsupportedAmbisonicChannels(ChannelCount),
    /// The sample rate is zero.
    #[error("the sample rate is zero")]
    ZeroSampleRate,
    /// The frame size does not match the channel count and sample format.
    #[error("the frame size is {found} bytes, but should be {expected}")]
    FrameSizeMismatch {
        /// The frame size computed from the channel count and sample format, in bytes.
        expected: u32,
        /// The frame size stored in the file, in bytes.
        found: u16,
    },
}

impl From<ChunkError> for HeaderError {
    fn from(error: ChunkError) -> Self {
        match error {
            ChunkError::NotWav => Self::NotWav,
            ChunkError::Truncated { needed } => Self::Truncated { needed },
            ChunkError::MissingSizeChunk => Self::MissingSizeChunk,
            ChunkError::SizeChunkTooShort { expected, found } => {
                Self::SizeChunkTooShort { expected, found }
            }
        }
    }
}

/// The parsed header of a WAV file.
///
/// The header describes the samples and where they are in the file. Every frame has the same size,
/// so once the header is parsed, frames can be read in any order with a [`Decoder`].
///
/// # Examples
///
/// ```
/// use tutti_buffers::{AudioBuf, SampleFormat};
/// use tutti_units::{Frame, SampleRate};
/// use tutti_wav::Header;
///
/// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]))?;
/// let header = Header::parse(&file)?;
/// assert_eq!(header.sample_format(), SampleFormat::I16);
/// assert_eq!(header.frames(), Frame::new(3));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    format: FormatChunk,
    data_start: u64,
    data_len: u64,
    stated_file_len: u64,
}

impl Header {
    /// Parses the header at the start of `bytes`.
    ///
    /// `bytes` can be the whole file or only the start of it. The header ends where the samples
    /// begin. It is usually shorter than 100 bytes, but can be longer if the file stores metadata
    /// before the samples.
    ///
    /// The size of the file that the header states does not affect the result, because it is often
    /// wrong. [`stated_file_len`](Self::stated_file_len) returns it.
    ///
    /// # Errors
    ///
    /// Returns [`HeaderError::Truncated`] if `bytes` ends before the header does. Returns another
    /// error if the header is invalid or not supported.
    pub fn parse(bytes: &[u8]) -> Result<Self, HeaderError> {
        // Compare the bytes that are present, so that other files are rejected early.
        let file_id = &bytes[..bytes.len().min(4)];
        let wave_id = bytes.get(8..bytes.len().min(12)).unwrap_or_default();
        if !FILE_IDS.iter().any(|id| id.starts_with(file_id)) || !b"WAVE".starts_with(wave_id) {
            return Err(HeaderError::NotWav);
        }
        let chunks = ChunkReader::new(bytes)?;
        let mut format = None;
        let mut offset = ChunkReader::FIRST;
        loop {
            let chunk = chunks.chunk(offset).ok_or(HeaderError::Truncated {
                needed: offset.saturating_add(8),
            })?;
            match &chunk.id {
                b"fmt " if format.is_none() => {
                    format = Some(FormatChunk::parse(bytes, chunk.start, chunk.len)?);
                }
                b"data" => {
                    return Ok(Self {
                        format: format.ok_or(HeaderError::MissingFormatChunk)?,
                        data_start: chunk.start,
                        data_len: chunk.end() - chunk.start,
                        stated_file_len: chunks.stated_file_len(),
                    });
                }
                _ => {}
            }
            offset = chunk.next();
        }
    }

    /// Returns this header with its samples limited to those in a file of `file_len` bytes.
    ///
    /// Use this method to read an incomplete file, whose header describes more samples than the
    /// file contains. It cannot add samples: an unfinished RF64 file often states that it has none.
    #[must_use]
    pub fn with_file_len(mut self, file_len: u64) -> Self {
        self.data_len = self.data_len.min(file_len.saturating_sub(self.data_start));
        self
    }

    /// Returns the size of the file that the header states, in bytes.
    ///
    /// This is the size of the `RIFF` chunk with its header. It differs from the size of the actual
    /// file if the file is incomplete, if a program appended data without updating the header, or if
    /// the size was not known when the header was written. In the last case it is often 8 or
    /// 4,294,967,303 bytes, for a stored size of 0 or `u32::MAX`. RF64 and BW64 files state their
    /// size in a `ds64` chunk.
    #[must_use]
    pub const fn stated_file_len(&self) -> u64 {
        self.stated_file_len
    }

    /// Returns the channel map and sample rate.
    ///
    /// The channel map is [`Discrete`] if the file does not specify the speakers. This includes
    /// every plain PCM file with more than two channels, for which WAV does not define the
    /// speakers, and files with speakers for more than 64 channels, which a channel map cannot
    /// hold.
    ///
    /// [`Discrete`]: tutti_buffers::ChannelMap::Discrete
    #[must_use]
    pub const fn spec(&self) -> SignalSpec {
        self.format.spec
    }

    /// Returns the format of the samples.
    #[must_use]
    pub const fn sample_format(&self) -> SampleFormat {
        self.format.sample_format
    }

    /// Returns the number of complete frames, which is also the position of the end of the file.
    #[must_use]
    pub fn frames(&self) -> Frame {
        Frame::new(self.data_len / self.bytes_per_frame())
    }

    /// Returns a decoder for the samples.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::SampleFormatMismatch`] if `S` is not the
    /// [`sample_format`](Self::sample_format) of the file.
    pub fn decoder<S: WavSample>(&self) -> Result<Decoder<S>, DecodeError> {
        Decoder::new(*self)
    }

    /// Returns the position of the first sample in the file, in bytes.
    pub(crate) const fn data_start(&self) -> u64 {
        self.data_start
    }

    /// Returns the size of a frame in bytes, which is never zero.
    pub(crate) fn bytes_per_frame(&self) -> u64 {
        u64::from(self.format.bytes_per_frame)
    }
}

/// The contents of a `fmt ` chunk.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FormatChunk {
    spec: SignalSpec,
    sample_format: SampleFormat,
    bytes_per_frame: u16,
}

impl FormatChunk {
    /// Parses the chunk whose body is `len` bytes long and starts at `start`.
    fn parse(bytes: &[u8], start: u64, len: u64) -> Result<Self, HeaderError> {
        if len < 16 {
            return Err(HeaderError::FormatChunkTooShort(len as u32));
        }
        let fields: [u8; 16] = read_array(bytes, start)?;
        let mut format_tag = read_u16(&fields, 0);
        let channel_count = ChannelCount::from(read_u16(&fields, 2));
        let sample_rate = read_u32(&fields, 4);
        let bytes_per_frame = read_u16(&fields, 12);
        let bits_per_sample = read_u16(&fields, 14);

        let mut channel_layout = None;
        if format_tag == FORMAT_EXTENSIBLE {
            if len < 40 {
                return Err(HeaderError::FormatChunkTooShort(len as u32));
            }
            let extension: [u8; 24] = read_array(bytes, start + 16)?;
            let extension_len = read_u16(&extension, 0);
            let valid_bits = read_u16(&extension, 2);
            let speaker_mask = read_u32(&extension, 4);
            format_tag = read_u16(&extension, 8);
            let guid_suffix = &extension[10..];

            if extension_len < 22 {
                return Err(HeaderError::ExtensionTooShort(extension_len));
            }
            if valid_bits > bits_per_sample {
                return Err(HeaderError::TooManyValidBits {
                    valid_bits,
                    bits_per_sample,
                });
            }
            channel_layout = if !bits_per_sample.is_multiple_of(8) {
                None
            } else if guid_suffix == STANDARD_GUID_SUFFIX {
                Some(ChannelLayout::SpeakerMask(speaker_mask))
            } else if guid_suffix == AMBISONIC_GUID_SUFFIX {
                Some(ChannelLayout::Ambisonic)
            } else {
                None
            };
            if channel_layout.is_none() {
                return Err(HeaderError::UnsupportedFormat {
                    format_tag,
                    bits_per_sample,
                });
            }
        }

        // Samples are stored in whole bytes. A narrower sample occupies the most significant bits,
        // so reading the whole bytes gives the correct value.
        let bytes_per_sample = bits_per_sample.div_ceil(8);
        let sample_format = match (format_tag, bytes_per_sample) {
            (FORMAT_PCM, 1) => SampleFormat::U8,
            (FORMAT_PCM, 2) => SampleFormat::I16,
            (FORMAT_PCM, 3) => SampleFormat::I24,
            (FORMAT_PCM, 4) => SampleFormat::I32,
            (FORMAT_FLOAT, _) if bits_per_sample == 32 => SampleFormat::F32,
            (FORMAT_FLOAT, _) if bits_per_sample == 64 => SampleFormat::F64,
            _ => {
                return Err(HeaderError::UnsupportedFormat {
                    format_tag,
                    bits_per_sample,
                });
            }
        };

        if channel_count.count() == 0 {
            return Err(HeaderError::NoChannels);
        }
        let sample_rate = SampleRate::from_hz(sample_rate).ok_or(HeaderError::ZeroSampleRate)?;
        let expected = u32::from(bytes_per_sample) * u32::from(u16::from(channel_count));
        if u32::from(bytes_per_frame) != expected {
            return Err(HeaderError::FrameSizeMismatch {
                expected,
                found: bytes_per_frame,
            });
        }
        let channel_map = match channel_layout {
            Some(channel_layout) => channel_layout
                .to_channel_map(channel_count)
                .ok_or(HeaderError::UnsupportedAmbisonicChannels(channel_count))?,
            None => default_channel_map(channel_count),
        };
        Ok(Self {
            spec: SignalSpec::new(channel_map, sample_rate),
            sample_format,
            bytes_per_frame,
        })
    }
}

/// Reads `N` bytes of the file, starting at `offset`.
fn read_array<const N: usize>(bytes: &[u8], offset: u64) -> Result<[u8; N], HeaderError> {
    usize::try_from(offset)
        .ok()
        .and_then(|offset| bytes.get(offset..)?.first_chunk())
        .copied()
        .ok_or(HeaderError::Truncated {
            needed: offset + N as u64,
        })
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}
