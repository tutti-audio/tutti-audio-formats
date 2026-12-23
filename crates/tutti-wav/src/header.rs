//! [`Header`]: what a WAV file says of its samples and where they are.

use tutti_buffers::{ChannelCount, SampleFormat, SignalSpec};
use tutti_units::{Frame, SampleRate};

use crate::channels::{Stated, map_of_count};
use crate::{DecodeError, Decoder, WavSample};

/// `WAVE_FORMAT_PCM`.
pub(crate) const PCM: u16 = 1;
/// `WAVE_FORMAT_IEEE_FLOAT`.
pub(crate) const FLOAT: u16 = 3;
/// `WAVE_FORMAT_EXTENSIBLE`: the format is in the sub-format GUID, whose first four bytes are a
/// format tag and whose other twelve say what family it is of.
pub(crate) const EXTENSIBLE: u16 = 0xFFFE;
/// The twelve bytes after the tag in `KSDATAFORMAT_SUBTYPE_*`.
pub(crate) const KSDATAFORMAT_TAIL: [u8; 12] = [
    0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
/// The twelve bytes after the tag in `SUBTYPE_AMBISONIC_B_FORMAT_*`.
pub(crate) const AMBISONIC_TAIL: [u8; 12] = [
    0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0x00, 0x00, 0x00,
];

/// Why bytes are not the start of a WAV file this crate reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HeaderError {
    /// The bytes do not start with `RIFF` and `WAVE`.
    #[error("not a WAV file")]
    NotWave,
    /// The bytes end too soon: at least the first `needed` of the file are. A file that has no
    /// more is cut short, or has no samples chunk.
    #[error("the first {needed} bytes of the file are needed")]
    Truncated {
        /// How many bytes from the start of the file to pass.
        needed: u64,
    },
    /// The samples come before the chunk that says what they are.
    #[error("the file has no format chunk before its samples")]
    NoFormat,
    /// The format chunk is shorter than its own format takes.
    #[error("a format chunk of {0} bytes is too short")]
    ShortFormat(u32),
    /// The extension of an extensible format chunk states fewer than its 22 bytes.
    #[error("a format extension of {0} bytes is too short")]
    ShortExtension(u16),
    /// The file states more bits of precision than its samples have.
    #[error("{valid} valid bits do not fit samples of {container}")]
    ValidBits {
        /// The stated bits of precision.
        valid: u16,
        /// The bits of a sample.
        container: u16,
    },
    /// The file is B-format of a channel count that is not a full-sphere order: horizontal or
    /// mixed-order (3, 5, 6, 7, 8 or 11 channels), which a
    /// [`ChannelMap`](tutti_buffers::ChannelMap) cannot state, or a count B-format does not have.
    #[error("B-format of {0:?} is not a full-sphere order")]
    BFormatChannels(ChannelCount),
    /// The samples are in a format this crate does not read: a compressed one, or a width that is
    /// not 8, 16, 24 or 32 bits of integer or 32 or 64 of float.
    #[error("format {tag:#06x} at {bits} bits is not one this crate reads")]
    Unsupported {
        /// The format tag, from the sub-format of an extensible file.
        tag: u16,
        /// The bits of a sample.
        bits: u16,
    },
    /// The file states no channels.
    #[error("the file states no channels")]
    NoChannels,
    /// The file states a rate of 0.
    #[error("the file states no sample rate")]
    NoSampleRate,
    /// The stated bytes of a frame are not its channels' samples.
    #[error("the file states frames of {found} bytes where its format takes {expected}")]
    FrameBytes {
        /// The channels times the bytes of a sample.
        expected: u32,
        /// What the file states.
        found: u16,
    },
}

/// What a WAV file says of its samples, and where in the file they are.
///
/// Samples are stored at a fixed size, so where any frame lies is arithmetic: read a header once
/// and [`Decoder::byte_range`] says which bytes to fetch, in any order.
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
/// assert_eq!(header.format(), SampleFormat::I16);
/// assert_eq!(header.frames(), Frame::new(3));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    format: Format,
    data_start: u64,
    data_len: u64,
}

/// What a `fmt ` chunk says.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Format {
    spec: SignalSpec,
    sample: SampleFormat,
    frame_bytes: u16,
}

impl Header {
    /// Reads the header at the start of `file`, which is the whole file or its first bytes.
    ///
    /// The header ends where the samples start. Most take under 100 bytes, but a file may keep
    /// other chunks (a title, a cover) before its samples.
    ///
    /// # Errors
    ///
    /// [`HeaderError::Truncated`] when `file` ends before the header does: pass at least as many
    /// bytes as it says. Any other [`HeaderError`] is final.
    pub fn parse(file: &[u8]) -> Result<Self, HeaderError> {
        let known = file.len().min(4);
        let form = file.get(8..file.len().min(12)).unwrap_or_default();
        if file[..known] != b"RIFF"[..known] || form != &b"WAVE"[..form.len()] {
            return Err(HeaderError::NotWave);
        }
        let mut format = None;
        let mut at = 12u64;
        loop {
            let head: [u8; 8] = array(file, at)?;
            let size = u32_at(&head, 4);
            let body = at + 8;
            match &head[..4] {
                b"fmt " if format.is_none() => format = Some(Format::parse(file, body, size)?),
                b"data" => {
                    return Ok(Self {
                        format: format.ok_or(HeaderError::NoFormat)?,
                        data_start: body,
                        data_len: u64::from(size),
                    });
                }
                _ => {}
            }
            // A chunk of odd length is followed by a byte of padding.
            at = body + u64::from(size) + u64::from(size % 2);
        }
    }

    /// The header with its samples cut to those a file of `file_len` bytes holds, when it states
    /// more: a file cut short, or one whose sizes were unknown when its header was written.
    #[must_use]
    pub fn with_file_len(mut self, file_len: u64) -> Self {
        self.data_len = self.data_len.min(file_len.saturating_sub(self.data_start));
        self
    }

    /// The channels and the sample rate.
    ///
    /// The channels are [`Discrete`](tutti_buffers::ChannelMap::Discrete) when the file does not
    /// say what they are. A plain header of more than two channels does not: their speakers are
    /// undefined, and [`ChannelMap::default_for`](tutti_buffers::ChannelMap::default_for) is a
    /// guess for the caller to make.
    #[must_use]
    pub const fn spec(&self) -> SignalSpec {
        self.format.spec
    }

    /// The format the samples are stored in: the `S` that [`decoder`](Self::decoder) takes.
    #[must_use]
    pub const fn format(&self) -> SampleFormat {
        self.format.sample
    }

    /// The end of the samples: how many whole frames there are.
    #[must_use]
    pub fn frames(&self) -> Frame {
        Frame::new(self.data_len / self.frame_bytes())
    }

    /// The decoder of the file's samples as `S`, the format they are stored in.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Format`] when they are stored in another.
    pub fn decoder<S: WavSample>(&self) -> Result<Decoder<S>, DecodeError> {
        Decoder::new(*self)
    }

    /// Where the samples start in the file.
    pub(crate) const fn data_start(&self) -> u64 {
        self.data_start
    }

    /// The bytes of a frame; at least one.
    pub(crate) fn frame_bytes(&self) -> u64 {
        u64::from(self.format.frame_bytes)
    }
}

impl Format {
    /// Reads the `fmt ` chunk of `size` bytes at `body`.
    fn parse(file: &[u8], body: u64, size: u32) -> Result<Self, HeaderError> {
        if size < 16 {
            return Err(HeaderError::ShortFormat(size));
        }
        let plain: [u8; 16] = array(file, body)?;
        let count = ChannelCount::from(u16_at(&plain, 2));
        let bits = u16_at(&plain, 14);
        let mut tag = u16_at(&plain, 0);
        let mut stated = None;
        if tag == EXTENSIBLE {
            if size < 40 {
                return Err(HeaderError::ShortFormat(size));
            }
            let extension: [u8; 24] = array(file, body + 16)?;
            let extension_size = u16_at(&extension, 0);
            if extension_size < 22 {
                return Err(HeaderError::ShortExtension(extension_size));
            }
            let valid = u16_at(&extension, 2);
            if valid > bits {
                return Err(HeaderError::ValidBits {
                    valid,
                    container: bits,
                });
            }
            tag = u16_at(&extension, 8);
            let family = &extension[10..];
            // Here the bits are those of the container, whole bytes by definition.
            stated = Some(if family[..2] != [0, 0] || !bits.is_multiple_of(8) {
                return Err(HeaderError::Unsupported { tag, bits });
            } else if family[2..] == KSDATAFORMAT_TAIL {
                Stated::Mask(u32_at(&extension, 4))
            } else if family[2..] == AMBISONIC_TAIL {
                Stated::AmbisonicB
            } else {
                return Err(HeaderError::Unsupported { tag, bits });
            });
        }
        // A sample narrower than its bytes fills their high bits, so the whole bytes hold its
        // value at full scale.
        let sample = match (tag, bits.div_ceil(8)) {
            (PCM, 1) => SampleFormat::U8,
            (PCM, 2) => SampleFormat::I16,
            (PCM, 3) => SampleFormat::I24,
            (PCM, 4) => SampleFormat::I32,
            (FLOAT, _) if bits == 32 => SampleFormat::F32,
            (FLOAT, _) if bits == 64 => SampleFormat::F64,
            _ => return Err(HeaderError::Unsupported { tag, bits }),
        };
        if count.count() == 0 {
            return Err(HeaderError::NoChannels);
        }
        let rate = SampleRate::from_hz(u32_at(&plain, 4)).ok_or(HeaderError::NoSampleRate)?;
        let frame_bytes = u16_at(&plain, 12);
        let expected = u32::from(bits.div_ceil(8)) * u32::from(u16::from(count));
        if u32::from(frame_bytes) != expected {
            return Err(HeaderError::FrameBytes {
                expected,
                found: frame_bytes,
            });
        }
        let channels = match stated {
            Some(stated) => stated
                .map(count)
                .ok_or(HeaderError::BFormatChannels(count))?,
            None => map_of_count(count),
        };
        Ok(Self {
            spec: SignalSpec::new(channels, rate),
            sample,
            frame_bytes,
        })
    }
}

/// The `N` bytes of `file` at `at`.
fn array<const N: usize>(file: &[u8], at: u64) -> Result<[u8; N], HeaderError> {
    let end = at + N as u64;
    usize::try_from(at)
        .ok()
        .and_then(|at| file.get(at..)?.first_chunk())
        .copied()
        .ok_or(HeaderError::Truncated { needed: end })
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
