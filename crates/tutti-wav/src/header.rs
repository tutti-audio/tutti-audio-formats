//! Parsing of the header of a WAV file.

use tutti_buffers::{ChannelCount, SampleFormat, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::channel_layout::{ChannelLayout, default_channel_map};
use crate::chunk::{ChunkError, ChunkRange, ChunkReader, FILE_IDS, read_u32};
use crate::compression::{Adpcm, PREDICTORS};
use crate::{Compression, DecodeError, Decoder, WavSample};

/// The format tag of integer PCM (`WAVE_FORMAT_PCM`).
pub(crate) const FORMAT_PCM: u16 = 0x0001;
/// The format tag of floating-point PCM (`WAVE_FORMAT_IEEE_FLOAT`).
pub(crate) const FORMAT_FLOAT: u16 = 0x0003;
/// The format tag of Microsoft ADPCM (`WAVE_FORMAT_ADPCM`).
const FORMAT_MICROSOFT_ADPCM: u16 = 0x0002;
/// The format tag of A-law (`WAVE_FORMAT_ALAW`).
const FORMAT_A_LAW: u16 = 0x0006;
/// The format tag of µ-law (`WAVE_FORMAT_MULAW`).
const FORMAT_MU_LAW: u16 = 0x0007;
/// The format tag of IMA ADPCM (`WAVE_FORMAT_DVI_ADPCM`).
const FORMAT_IMA_ADPCM: u16 = 0x0011;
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
    /// The samples are in a wave list. Use [`segments`](fn@crate::segments) to decode them.
    #[error("the samples are in a wave list")]
    WaveList,
    /// A chunk of silence is too short for its length.
    #[error("a `slnt` chunk of {0} bytes is too short")]
    SilenceChunkTooShort(u64),
    /// A chunk in a wave list is larger than the rest of the list.
    #[error("a chunk at byte {position} ends after the wave list")]
    ChunkExceedsWaveList {
        /// The position of the chunk in the file, in bytes.
        position: u64,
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
    /// The supported formats are integers of up to 32 bits, floats of 32 or 64 bits, and those of
    /// [`Compression`].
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
    /// The blocks of compressed samples do not have a valid number of frames for their size.
    #[error("a block of {len} bytes cannot have {frames} frames")]
    InvalidBlockSize {
        /// The size of a block, in bytes.
        len: u16,
        /// The number of frames in a block.
        frames: u16,
    },
    /// The file has more than two channels of Microsoft ADPCM, which is not defined.
    #[error("Microsoft ADPCM is not defined for {0:?}")]
    TooManyAdpcmChannels(ChannelCount),
    /// The predictors of Microsoft ADPCM do not start with those that every file must have.
    #[error("the file has other predictors than the standard ones")]
    NonstandardPredictors,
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
/// The header describes the samples and where they are in the file. Once it is parsed, frames can
/// be read in any order with a [`Decoder`].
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
    /// The number of frames in the `fact` chunk.
    stated_frames: Option<u64>,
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
    /// Returns [`HeaderError::Truncated`] if `bytes` ends before the header does, or
    /// [`HeaderError::WaveList`] if the samples are in a wave list. Returns another error if the
    /// header is invalid or not supported.
    ///
    /// # Examples
    ///
    /// A file that is cut off inside its header, and data of another format:
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_units::SampleRate;
    /// use tutti_wav::{Header, HeaderError};
    ///
    /// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]))?;
    /// assert!(matches!(Header::parse(&file[..20]), Err(HeaderError::Truncated { .. })));
    /// assert_eq!(Header::parse(b"OggS"), Err(HeaderError::NotWav));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<Self, HeaderError> {
        // Compare the bytes that are present, so that other files are rejected early.
        let file_id = &bytes[..bytes.len().min(4)];
        let wave_id = bytes.get(8..bytes.len().min(12)).unwrap_or_default();
        if !FILE_IDS.iter().any(|id| id.starts_with(file_id)) || !b"WAVE".starts_with(wave_id) {
            return Err(HeaderError::NotWav);
        }
        let chunks = ChunkReader::new(bytes)?;
        let (header, is_wave_list) = Self::find(&chunks)?;
        if is_wave_list {
            return Err(HeaderError::WaveList);
        }
        Ok(header)
    }

    /// Returns the header with the first `data` chunk or wave list, and whether it is a wave list.
    pub(crate) fn find(chunks: &ChunkReader<'_>) -> Result<(Self, bool), HeaderError> {
        let bytes = chunks.bytes;
        let mut format = None;
        let mut stated_frames = None;
        let mut offset = ChunkReader::FIRST;
        loop {
            let chunk = chunks.chunk(offset).ok_or(HeaderError::Truncated {
                needed: offset.saturating_add(8),
            })?;
            match &chunk.id {
                b"fmt " if format.is_none() => {
                    format = Some(FormatChunk::parse(bytes, chunk.start, chunk.len)?);
                }
                b"fact" if stated_frames.is_none() && chunk.len >= 4 => {
                    let frames = read_array(bytes, chunk.start)?;
                    stated_frames = Some(chunks.stated_frames(u32::from_le_bytes(frames)));
                }
                b"data" | b"LIST" => {
                    let is_wave_list = &chunk.id == b"LIST";
                    // The other lists have texts.
                    if !is_wave_list
                        || chunk.len >= 4 && read_array(bytes, chunk.start)? == *b"wavl"
                    {
                        let header = Self {
                            format: format.ok_or(HeaderError::MissingFormatChunk)?,
                            data_start: chunk.start,
                            data_len: chunk.end() - chunk.start,
                            stated_frames,
                            stated_file_len: chunks.stated_file_len(),
                        };
                        return Ok((header, is_wave_list));
                    }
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
    ///
    /// # Examples
    ///
    /// Reading a file that lost its last frame:
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::Header;
    ///
    /// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]))?;
    /// let cut = &file[..file.len() - 2];
    /// let header = Header::parse(cut)?;
    /// assert_eq!(header.frames(), Frame::new(3)); // what the header says
    /// assert!(tutti_wav::decode(cut).is_err());
    ///
    /// assert_eq!(header.with_file_len(cut.len() as u64).frames(), Frame::new(2));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn with_file_len(mut self, file_len: u64) -> Self {
        self.data_len = self.data_len.min(file_len.saturating_sub(self.data_start));
        self
    }

    /// Returns this header with the samples of a `data` chunk in its wave list.
    pub(crate) fn with_chunk(mut self, chunk: &ChunkRange) -> Self {
        self.data_start = chunk.start;
        self.data_len = chunk.end() - chunk.start;
        // This is the number of all frames in the list.
        self.stated_frames = None;
        self
    }

    /// Returns the size of the file that the header states, in bytes.
    ///
    /// This is the size of the `RIFF` chunk with its header. It differs from the size of the actual
    /// file if the file is incomplete, if a program appended data without updating the header, or
    /// if the size was not known when the header was written. In the last case it is often 8 or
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

    /// Returns the format of the samples. This is `i16` for a compressed file.
    #[must_use]
    pub const fn sample_format(&self) -> SampleFormat {
        match self.format.encoding {
            Encoding::Uncompressed(sample_format) => sample_format,
            Encoding::ALaw | Encoding::MuLaw | Encoding::Adpcm(_) => SampleFormat::I16,
        }
    }

    /// Returns the compression format, or `None` if the samples are not compressed.
    #[must_use]
    pub const fn compression(&self) -> Option<Compression> {
        match self.format.encoding {
            Encoding::Uncompressed(_) => None,
            Encoding::ALaw => Some(Compression::ALaw),
            Encoding::MuLaw => Some(Compression::MuLaw),
            Encoding::Adpcm(Adpcm::Microsoft) => Some(Compression::MicrosoftAdpcm),
            Encoding::Adpcm(Adpcm::Ima { .. }) => Some(Compression::ImaAdpcm),
        }
    }

    /// Returns the number of complete frames, which is also the position of the end of the file.
    #[must_use]
    pub fn frames(&self) -> Frame {
        let format = &self.format;
        let blocks = self.data_len / format.bytes_per_block();
        let frames = blocks.saturating_mul(format.frames_per_block());
        let Encoding::Adpcm(adpcm) = format.encoding else {
            return Frame::new(frames);
        };
        let rest = self.data_len % format.bytes_per_block();
        let rest = adpcm.frames_in(rest, format.spec.channels.channels().count());
        let frames = frames.saturating_add(rest.min(format.frames_per_block()));
        // The last block is often filled up. Programs that do not know the length store zero.
        let stated_frames = self.stated_frames.filter(|&frames| frames != 0);
        Frame::new(stated_frames.map_or(frames, |stated| frames.min(stated)))
    }

    /// Returns the number of frames that can only be decoded together.
    ///
    /// This is 1, except for ADPCM. Each block of ADPCM needs to be decoded from its start, so it
    /// is faster to decode a multiple of this number of frames, starting at a multiple of it. A
    /// `Reader` is as fast with any number, because it keeps the last block.
    #[must_use]
    pub const fn frames_per_block(&self) -> Samples {
        Samples::new(self.format.frames_per_block as usize)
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
    /// use tutti_buffers::AudioBuf;
    /// use tutti_units::SampleRate;
    /// use tutti_wav::Header;
    ///
    /// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16]))?;
    /// let header = Header::parse(&file)?;
    /// assert!(header.decoder::<i16>().is_ok());
    /// assert!(header.decoder::<f32>().is_err()); // nothing converts the samples
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn decoder<S: WavSample>(&self) -> Result<Decoder<S>, DecodeError> {
        Decoder::new(*self)
    }

    /// Returns the position of the first sample in the file, in bytes.
    pub(crate) const fn data_start(&self) -> u64 {
        self.data_start
    }

    /// Returns the position of the end of the samples in the file, in bytes.
    pub(crate) const fn data_end(&self) -> u64 {
        self.data_start + self.data_len
    }

    /// Returns the size in bytes of the [`frames_per_block`](Self::frames_per_block), which is
    /// never zero.
    pub(crate) fn bytes_per_block(&self) -> u64 {
        self.format.bytes_per_block()
    }

    pub(crate) const fn encoding(&self) -> Encoding {
        self.format.encoding
    }
}

/// How the samples are stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Encoding {
    Uncompressed(SampleFormat),
    ALaw,
    MuLaw,
    Adpcm(Adpcm),
}

/// The contents of a `fmt ` chunk.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FormatChunk {
    spec: SignalSpec,
    encoding: Encoding,
    /// The number of frames that are stored together, which is 1 except for ADPCM and never zero.
    frames_per_block: u16,
    /// The size of these frames, which is never zero.
    bytes_per_block: u16,
}

impl FormatChunk {
    fn frames_per_block(&self) -> u64 {
        self.frames_per_block.into()
    }

    fn bytes_per_block(&self) -> u64 {
        self.bytes_per_block.into()
    }

    /// Parses the chunk whose body is `len` bytes long and starts at `start`.
    fn parse(bytes: &[u8], start: u64, len: u64) -> Result<Self, HeaderError> {
        if len < 16 {
            return Err(HeaderError::FormatChunkTooShort(len as u32));
        }
        let fields: [u8; 16] = read_array(bytes, start)?;
        let mut format_tag = read_u16(&fields, 0);
        let channel_count = ChannelCount::from(read_u16(&fields, 2));
        let sample_rate = read_u32(&fields, 4);
        let bytes_per_block = read_u16(&fields, 12);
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
        let encoding = match (format_tag, bytes_per_sample) {
            (FORMAT_PCM, 1) => Encoding::Uncompressed(SampleFormat::U8),
            (FORMAT_PCM, 2) => Encoding::Uncompressed(SampleFormat::I16),
            (FORMAT_PCM, 3) => Encoding::Uncompressed(SampleFormat::I24),
            (FORMAT_PCM, 4) => Encoding::Uncompressed(SampleFormat::I32),
            (FORMAT_FLOAT, _) if bits_per_sample == 32 => Encoding::Uncompressed(SampleFormat::F32),
            (FORMAT_FLOAT, _) if bits_per_sample == 64 => Encoding::Uncompressed(SampleFormat::F64),
            (FORMAT_A_LAW, _) if bits_per_sample == 8 => Encoding::ALaw,
            (FORMAT_MU_LAW, _) if bits_per_sample == 8 => Encoding::MuLaw,
            // An extensible header has no space for the fields of ADPCM.
            (FORMAT_MICROSOFT_ADPCM, _) if bits_per_sample == 4 && channel_layout.is_none() => {
                Encoding::Adpcm(Adpcm::Microsoft)
            }
            (FORMAT_IMA_ADPCM, _)
                if matches!(bits_per_sample, 3 | 4) && channel_layout.is_none() =>
            {
                Encoding::Adpcm(Adpcm::Ima {
                    bits_per_code: bits_per_sample as u8,
                })
            }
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
        let frames_per_block = if let Encoding::Adpcm(adpcm) = encoding {
            parse_adpcm_fields(bytes, start, len, adpcm, channel_count, bytes_per_block)?
        } else {
            let expected = u32::from(bytes_per_sample) * u32::from(u16::from(channel_count));
            if u32::from(bytes_per_block) != expected {
                return Err(HeaderError::FrameSizeMismatch {
                    expected,
                    found: bytes_per_block,
                });
            }
            1
        };
        let channel_map = match channel_layout {
            Some(channel_layout) => channel_layout
                .to_channel_map(channel_count)
                .ok_or(HeaderError::UnsupportedAmbisonicChannels(channel_count))?,
            None => default_channel_map(channel_count),
        };
        Ok(Self {
            spec: SignalSpec::new(channel_map, sample_rate),
            encoding,
            frames_per_block,
            bytes_per_block,
        })
    }
}

/// Parses the fields that only ADPCM has, and returns the number of frames per block.
fn parse_adpcm_fields(
    bytes: &[u8],
    start: u64,
    len: u64,
    adpcm: Adpcm,
    channel_count: ChannelCount,
    bytes_per_block: u16,
) -> Result<u16, HeaderError> {
    let needed = match adpcm {
        Adpcm::Microsoft => 50,
        Adpcm::Ima { .. } => 20,
    };
    if len < needed {
        return Err(HeaderError::FormatChunkTooShort(len as u32));
    }
    let frames_per_block = u16::from_le_bytes(read_array(bytes, start + 18)?);
    if adpcm == Adpcm::Microsoft {
        if channel_count.count() > 2 {
            return Err(HeaderError::TooManyAdpcmChannels(channel_count));
        }
        // The count of the predictors precedes them. A block with one of the additional predictors
        // that a file can have is an error when it is decoded.
        let predictors: [u8; 28] = read_array(bytes, start + 22)?;
        let expected = PREDICTORS.as_flattened().iter();
        if !expected
            .flat_map(|factor| factor.to_le_bytes())
            .eq(predictors)
        {
            return Err(HeaderError::NonstandardPredictors);
        }
    }
    let max_frames = adpcm.frames_in(bytes_per_block.into(), channel_count.count());
    // The state at the start of a block contains the first frames.
    let min_frames = if adpcm == Adpcm::Microsoft { 2 } else { 1 };
    if !(min_frames..=max_frames).contains(&u64::from(frames_per_block)) {
        return Err(HeaderError::InvalidBlockSize {
            len: bytes_per_block,
            frames: frames_per_block,
        });
    }
    Ok(frames_per_block)
}

/// Reads `N` bytes of the file, starting at `offset`.
pub(crate) fn read_array<const N: usize>(
    bytes: &[u8],
    offset: u64,
) -> Result<[u8; N], HeaderError> {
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
