//! Parsing and encoding of the `bext` chunk of a WAV file.

use alloc::vec::Vec;

use tutti_units::Frame;

use crate::MetadataError;
use crate::chunk::{ChunkError, ChunkReader, is_wav, read_u64, until_null};
use crate::metadata::check_text;

/// The size of a `bext` chunk before its coding history, in bytes.
const FIELDS_LEN: usize = 602;
/// The stored value of a loudness that was not measured.
const NOT_MEASURED: i16 = 0x7FFF;

/// An error returned when the broadcast extension of a WAV file cannot be parsed.
///
/// The samples of the file may still be valid, because they do not depend on the extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BroadcastError {
    /// The data does not start with `RIFF`, `RF64` or `BW64`, followed by `WAVE`.
    #[error("not a WAV file")]
    NotWav,
    /// The file ends too early.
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
    /// The `bext` chunk is shorter than 602 bytes.
    #[error("a `bext` chunk of {0} bytes is too short")]
    ChunkTooShort(u64),
}

impl From<ChunkError> for BroadcastError {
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

/// A problem of a broadcast extension that does not prevent using its valid fields.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum BroadcastFault {
    /// The file does not have the size that its header states.
    ///
    /// The extension was found, but the file may be incomplete or not updated correctly.
    #[error("the file has {found} bytes, but its header states {stated}")]
    FileLenMismatch {
        /// The size that the header states, in bytes.
        stated: u64,
        /// The size of the file, in bytes.
        found: u64,
    },
    /// The date is not a year, month and day, such as `2026-12-24`.
    ///
    /// The bytes are the ones in the file.
    #[error("the date `{}` is invalid", .0.escape_ascii())]
    InvalidDate([u8; 10]),
    /// The time is not an hour, minute and second, such as `23:59:59`.
    ///
    /// The bytes are the ones in the file.
    #[error("the time `{}` is invalid", .0.escape_ascii())]
    InvalidTime([u8; 8]),
    /// A loudness is not in the range that the specification allows.
    ///
    /// The range is -99.99 to 99.99, or 0 to 99.99 for [`Loudness::range`].
    #[error("the loudness {value} is not in the allowed range ({kind:?})")]
    InvalidLoudness {
        /// The field of [`Loudness`] that is invalid.
        kind: LoudnessKind,
        /// The value in the file.
        value: f64,
    },
}

/// The fields of [`Loudness`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoudnessKind {
    /// The loudness of the whole recording.
    Integrated,
    /// The loudness range.
    Range,
    /// The maximum true peak level.
    MaxTruePeak,
    /// The maximum momentary loudness.
    MaxMomentary,
    /// The maximum short-term loudness.
    MaxShortTerm,
}

/// Information about the origin of a recording, which makes a WAV file a Broadcast Wave file.
///
/// Broadcasters and film crews use it to tell recordings apart and to line them up.
///
/// This is the content of the `bext` chunk. The most common use is to place the recording on a
/// timeline with [`time_reference`](Self::time_reference).
///
/// The texts are the bytes in the file, up to the first null character. They should be ASCII, but
/// some programs store UTF-8 or a code page of Windows.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::{Frame, SampleRate};
/// use tutti_wav::{BroadcastExtension, Date};
///
/// let mut file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[0i16; 100]))?;
/// // Add an extension with a description and a date. The recording starts at 1 a.m.
/// let mut extension = [0; 602];
/// extension[..6].copy_from_slice(b"Take 3");
/// extension[320..330].copy_from_slice(b"2026-12-24");
/// extension[338..346].copy_from_slice(&(60 * 60 * 48_000u64).to_le_bytes());
/// file.extend_from_slice(b"bext\x5A\x02\0\0");
/// file.extend_from_slice(&extension);
/// let riff_len = file.len() as u32 - 8;
/// file[4..8].copy_from_slice(&riff_len.to_le_bytes());
///
/// let extension = BroadcastExtension::parse(&file)?.expect("the file has an extension");
/// assert_eq!(extension.description, b"Take 3");
/// assert_eq!(extension.date, Some(Date { year: 2026, month: 12, day: 24 }));
/// assert_eq!(extension.time_reference, Frame::new(172_800_000));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct BroadcastExtension {
    /// The description of the recording.
    pub description: Vec<u8>,
    /// The name of the person, organization or program that created the file.
    pub originator: Vec<u8>,
    /// The reference that the originator gave to the recording.
    pub originator_reference: Vec<u8>,
    /// The date on which the recording was created, or `None` if it is not stated or invalid.
    pub date: Option<Date>,
    /// The time at which the recording was created, or `None` if it is not stated or invalid.
    pub time: Option<Time>,
    /// The position of the first frame on the timeline, in frames since midnight.
    ///
    /// It is zero if the recording starts at midnight, and also if the program did not store it.
    pub time_reference: Frame,
    /// The version of the chunk.
    pub version: u16,
    /// The unique identifier of the material (UMID, SMPTE ST 330).
    ///
    /// It is `None` if it is not stated, or if the version is 0, which does not have it. A basic
    /// identifier has 32 bytes, followed by zeros.
    pub unique_id: Option<[u8; 64]>,
    /// The loudness of the recording, which is only stated from version 2.
    pub loudness: Loudness,
    /// The steps with which the samples were encoded, one per line.
    pub coding_history: Vec<u8>,
    /// The invalid fields, in the order of the file.
    ///
    /// A wrong size of the file is also a fault.
    pub faults: Vec<BroadcastFault>,
}

/// A date.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[expect(clippy::exhaustive_structs, reason = "a date has no other parts")]
pub struct Date {
    /// The year, from 0 to 9999.
    pub year: u16,
    /// The month, from 1 to 12.
    pub month: u8,
    /// The day of the month, from 1.
    pub day: u8,
}

/// A time of day, without a time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[expect(clippy::exhaustive_structs, reason = "a time has no other parts")]
pub struct Time {
    /// The hour, from 0 to 23.
    pub hour: u8,
    /// The minute, from 0 to 59.
    pub minute: u8,
    /// The second, from 0 to 59.
    pub second: u8,
}

/// The loudness of a recording, measured as in EBU R 128.
///
/// *LUFS* is the unit of loudness relative to the loudest possible signal, and *LU* that of a
/// difference in loudness. A *true peak* in dBTP is the highest level of the signal, also between
/// its samples.
///
/// Each value has two decimal places. It is `None` if it is not stated or invalid.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Loudness {
    /// The loudness of the whole recording, in LUFS.
    pub integrated: Option<f64>,
    /// The loudness range, in LU.
    pub range: Option<f64>,
    /// The maximum true peak level, in dBTP.
    pub max_true_peak: Option<f64>,
    /// The maximum momentary loudness, in LUFS.
    pub max_momentary: Option<f64>,
    /// The maximum short-term loudness, in LUFS.
    pub max_short_term: Option<f64>,
}

impl Default for BroadcastExtension {
    fn default() -> Self {
        Self::new()
    }
}

impl BroadcastExtension {
    /// Creates an extension of version 2 whose fields are not stated.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            description: Vec::new(),
            originator: Vec::new(),
            originator_reference: Vec::new(),
            date: None,
            time: None,
            time_reference: Frame::ZERO,
            version: 2,
            unique_id: None,
            loudness: Loudness {
                integrated: None,
                range: None,
                max_true_peak: None,
                max_momentary: None,
                max_short_term: None,
            },
            coding_history: Vec::new(),
            faults: Vec::new(),
        }
    }

    /// Parses the broadcast extension of a WAV file.
    ///
    /// `file` is the whole file, because the extension can follow the samples. Returns `None` if
    /// the file has no `bext` chunk. Only the first one is used.
    ///
    /// The chunks are read up to the end of `file`, even if the header states another size: some
    /// programs append chunks without updating it. A different size is a
    /// [fault](BroadcastFault::FileLenMismatch). If there is no extension, compare the size with
    /// [`Header::stated_file_len`](crate::Header::stated_file_len).
    ///
    /// Incomplete chunks after the stated end are ignored, except the extension.
    ///
    /// # Errors
    ///
    /// Returns an error if `file` is not a WAV file, if it ends before the extension is found, or
    /// if the `bext` chunk is too short. An invalid field is not an error, but one of the
    /// [`faults`](Self::faults).
    ///
    /// # Examples
    ///
    /// See [`BroadcastExtension`](Self#examples) for an example.
    pub fn parse(file: &[u8]) -> Result<Option<Self>, BroadcastError> {
        if !is_wav(file) {
            return Err(BroadcastError::NotWav);
        }
        let chunks = ChunkReader::new(file)?;
        let Some(chunk) = chunks.find(ChunkReader::FIRST, |chunk| &chunk.id == b"bext")? else {
            return Ok(None);
        };
        let contents = chunks.contents(&chunk)?;
        let Some((fields, coding_history)) = contents.split_first_chunk::<FIELDS_LEN>() else {
            return Err(BroadcastError::ChunkTooShort(chunk.len));
        };

        let mut faults = Vec::new();
        let stated = chunks.stated_file_len();
        let found = file.len() as u64;
        if stated != found {
            faults.push(BroadcastFault::FileLenMismatch { stated, found });
        }
        let date_field = array_at(fields, 320);
        let date = Date::parse(&date_field);
        if date.is_none() && date_field != [0; 10] {
            faults.push(BroadcastFault::InvalidDate(date_field));
        }
        let time_field = array_at(fields, 330);
        let time = Time::parse(&time_field);
        if time.is_none() && time_field != [0; 8] {
            faults.push(BroadcastFault::InvalidTime(time_field));
        }
        let version = u16::from_le_bytes(array_at(fields, 346));
        let unique_id = array_at(fields, 348);
        let loudness = if version >= 2 {
            Loudness::parse(&array_at(fields, 412), &mut faults)
        } else {
            Loudness::default()
        };
        Ok(Some(Self {
            description: until_null(&fields[..256]).to_vec(),
            originator: until_null(&fields[256..288]).to_vec(),
            originator_reference: until_null(&fields[288..320]).to_vec(),
            date,
            time,
            time_reference: Frame::new(read_u64(fields, 338)),
            version,
            unique_id: (version >= 1 && unique_id != [0; 64]).then_some(unique_id),
            loudness,
            coding_history: until_null(coding_history).to_vec(),
            faults,
        }))
    }
}

impl BroadcastExtension {
    /// Encodes the contents of a `bext` chunk.
    pub(crate) fn encode(&self) -> Result<Vec<u8>, MetadataError> {
        if self.version < 1 && self.unique_id.is_some()
            || self.version < 2 && self.loudness != Loudness::default()
        {
            return Err(MetadataError::NotInVersion(self.version));
        }
        if self.unique_id == Some([0; 64]) {
            return Err(MetadataError::ZeroUniqueId);
        }
        let mut contents = Vec::with_capacity(FIELDS_LEN + self.coding_history.len());
        push_field(&mut contents, &self.description, 256)?;
        push_field(&mut contents, &self.originator, 32)?;
        push_field(&mut contents, &self.originator_reference, 32)?;
        contents.extend_from_slice(&self.date.map_or(Ok([0; 10]), Date::encode)?);
        contents.extend_from_slice(&self.time.map_or(Ok([0; 8]), Time::encode)?);
        contents.extend_from_slice(&self.time_reference.get().to_le_bytes());
        contents.extend_from_slice(&self.version.to_le_bytes());
        contents.extend_from_slice(&self.unique_id.unwrap_or([0; 64]));
        if self.version >= 2 {
            contents.extend_from_slice(&self.loudness.encode()?);
        }
        contents.resize(FIELDS_LEN, 0);
        contents.extend_from_slice(check_text(&self.coding_history)?);
        Ok(contents)
    }
}

/// Appends `text` with zeros after it, up to `len` bytes.
fn push_field(contents: &mut Vec<u8>, text: &[u8], len: usize) -> Result<(), MetadataError> {
    if text.len() > len {
        return Err(MetadataError::TextTooLong {
            max: len,
            found: text.len(),
        });
    }
    let end = contents.len() + len;
    contents.extend_from_slice(check_text(text)?);
    contents.resize(end, 0);
    Ok(())
}

impl Date {
    /// Parses a date, whose separators can be any characters.
    fn parse(field: &[u8; 10]) -> Option<Self> {
        let date = Self {
            year: parse_number(&field[..4])?,
            month: parse_number(&field[5..7])? as u8,
            day: parse_number(&field[8..])? as u8,
        };
        let is_leap_year = date.year.is_multiple_of(4) && !date.year.is_multiple_of(100)
            || date.year.is_multiple_of(400);
        let days = match date.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if is_leap_year => 29,
            2 => 28,
            _ => return None,
        };
        (1..=days).contains(&date.day).then_some(date)
    }
}

impl Date {
    /// Encodes the date as `yyyy-mm-dd`.
    fn encode(self) -> Result<[u8; 10], MetadataError> {
        let [year_0, year_1] = two_digits((self.year / 100) as u8);
        let [year_2, year_3] = two_digits((self.year % 100) as u8);
        let [month_0, month_1] = two_digits(self.month);
        let [day_0, day_1] = two_digits(self.day);
        let field = [
            year_0, year_1, year_2, year_3, b'-', month_0, month_1, b'-', day_0, day_1,
        ];
        // An invalid date does not have the same digits, or cannot be parsed.
        if Self::parse(&field) != Some(self) {
            return Err(MetadataError::InvalidDate(self));
        }
        Ok(field)
    }
}

impl Time {
    /// Encodes the time as `hh:mm:ss`.
    fn encode(self) -> Result<[u8; 8], MetadataError> {
        let [hour_0, hour_1] = two_digits(self.hour);
        let [minute_0, minute_1] = two_digits(self.minute);
        let [second_0, second_1] = two_digits(self.second);
        let field = [
            hour_0, hour_1, b':', minute_0, minute_1, b':', second_0, second_1,
        ];
        if Self::parse(&field) != Some(self) {
            return Err(MetadataError::InvalidTime(self));
        }
        Ok(field)
    }
}

impl Time {
    /// Parses a time, whose separators can be any characters.
    fn parse(field: &[u8; 8]) -> Option<Self> {
        let time = Self {
            hour: parse_number(&field[..2])? as u8,
            minute: parse_number(&field[3..5])? as u8,
            second: parse_number(&field[6..])? as u8,
        };
        (time.hour < 24 && time.minute < 60 && time.second < 60).then_some(time)
    }
}

impl Loudness {
    /// Parses the values, and adds the ones that are not allowed to `faults`.
    fn parse(fields: &[u8; 10], faults: &mut Vec<BroadcastFault>) -> Self {
        let mut value_at = |offset, min, kind| {
            let stored = i16::from_le_bytes(array_at(fields, offset));
            let value = f64::from(stored) / 100.0;
            if (min..=9999).contains(&stored) {
                return Some(value);
            }
            if stored != NOT_MEASURED {
                faults.push(BroadcastFault::InvalidLoudness { kind, value });
            }
            None
        };
        Self {
            integrated: value_at(0, -9999, LoudnessKind::Integrated),
            range: value_at(2, 0, LoudnessKind::Range),
            max_true_peak: value_at(4, -9999, LoudnessKind::MaxTruePeak),
            max_momentary: value_at(6, -9999, LoudnessKind::MaxMomentary),
            max_short_term: value_at(8, -9999, LoudnessKind::MaxShortTerm),
        }
    }
}

impl Loudness {
    /// Encodes the values, rounded to two decimal places.
    fn encode(&self) -> Result<[u8; 10], MetadataError> {
        let mut fields = [0; 10];
        let values = [
            (self.integrated, LoudnessKind::Integrated),
            (self.range, LoudnessKind::Range),
            (self.max_true_peak, LoudnessKind::MaxTruePeak),
            (self.max_momentary, LoudnessKind::MaxMomentary),
            (self.max_short_term, LoudnessKind::MaxShortTerm),
        ];
        for (field, (value, kind)) in fields.as_chunks_mut().0.iter_mut().zip(values) {
            let stored = match value {
                None => NOT_MEASURED,
                Some(value) => {
                    let min = if kind == LoudnessKind::Range {
                        0
                    } else {
                        -9999
                    };
                    // The conversion to an integer rounds towards zero, and saturates.
                    let rounded = (value * 100.0 + 0.5f64.copysign(value)) as i16;
                    if value.is_nan() || !(min..=9999).contains(&rounded) {
                        return Err(MetadataError::InvalidLoudness { kind, value });
                    }
                    rounded
                }
            };
            *field = stored.to_le_bytes();
        }
        Ok(fields)
    }
}

/// Parses a number of up to four decimal digits.
fn parse_number(digits: &[u8]) -> Option<u16> {
    digits.iter().try_fold(0, |number, digit| {
        digit
            .is_ascii_digit()
            .then(|| number * 10 + u16::from(digit - b'0'))
    })
}

/// Returns the `N` bytes at `offset`, which `fields` must contain.
fn array_at<const N: usize>(fields: &[u8], offset: usize) -> [u8; N] {
    let mut array = [0; N];
    array.copy_from_slice(&fields[offset..offset + N]);
    array
}

/// Returns the last two decimal digits of `number` in ASCII.
fn two_digits(number: u8) -> [u8; 2] {
    [b'0' + number / 10 % 10, b'0' + number % 10]
}
