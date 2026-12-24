//! Parsing of the `INST` and `MARK` chunks of an AIFF file.

use alloc::vec::Vec;
use core::ops::{Range, RangeInclusive};

use tutti_units::{Cents, Db, Frame};

use crate::chunk::Chunk;
use crate::header::{read_u16, read_u32, stated_file_len};

/// The size of an `INST` chunk, in bytes.
const INSTRUMENT_LEN: u32 = 20;

/// An error returned when the instrument in an AIFF file cannot be parsed.
///
/// The samples of the file may still be valid, because they do not depend on the instrument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InstrumentError {
    /// The data does not start with the `FORM` identifier and the type `AIFF` or `AIFC`.
    #[error("not an AIFF file")]
    NotAiff,
    /// The file ends too early.
    #[error("at least {needed} bytes of the file are needed")]
    Truncated {
        /// The minimum number of bytes needed, counted from the start of the file.
        needed: u64,
    },
    /// The `INST` chunk is shorter than 20 bytes.
    #[error("an `INST` chunk of {0} bytes is too short")]
    InstrumentChunkTooShort(u32),
}

/// A problem of an instrument that does not prevent using its valid fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InstrumentFault {
    /// The file does not have the size that its header states.
    ///
    /// The instrument was found, but the file may be incomplete or not updated correctly.
    #[error("the file has {found} bytes, but its header states {stated}")]
    FileLenMismatch {
        /// The size that the header states, in bytes.
        stated: u64,
        /// The size of the file, in bytes.
        found: u64,
    },
    /// The base note is not a MIDI note, which is between 0 and 127.
    #[error("the base note {0} is not between 0 and 127")]
    InvalidBaseNote(u8),
    /// The sustain loop is invalid.
    #[error("the sustain loop is invalid: {0}")]
    InvalidSustainLoop(LoopError),
    /// The release loop is invalid.
    #[error("the release loop is invalid: {0}")]
    InvalidReleaseLoop(LoopError),
}

/// The reason why a loop is invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LoopError {
    /// The play mode is not defined.
    #[error("the play mode {0} is not defined")]
    InvalidPlayMode(u16),
    /// The marker with this identifier does not exist.
    #[error("the marker {0} does not exist")]
    MissingMarker(u16),
    /// The `MARK` chunk ends before the marker with this identifier is found.
    #[error("the `MARK` chunk ends before the marker {0} is found")]
    MarkerChunkTooShort(u16),
}

/// How a sampler plays an AIFF file as an instrument.
///
/// This is the content of the `INST` chunk, with the positions of its loops from the `MARK` chunk.
/// An invalid base note or loop is in [`faults`](Self::faults), and the other fields can be used. The
/// remaining fields are never faults, even if they exceed the limits of the specification.
///
/// # Examples
///
/// ```
/// use tutti_aiff::{Instrument, LoopKind};
/// use tutti_buffers::AudioBuf;
/// use tutti_units::{Frame, SampleRate};
///
/// let mut file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[0i16; 100]))?;
/// // Add the markers 1 and 2, at the frames 20 and 80, without names.
/// file.extend_from_slice(b"MARK\0\0\0\x12\0\x02");
/// file.extend_from_slice(b"\0\x01\0\0\0\x14\0\0");
/// file.extend_from_slice(b"\0\x02\0\0\0\x50\0\0");
/// // Add an instrument with the base note 69 and a sustain loop between the markers.
/// file.extend_from_slice(b"INST\0\0\0\x14\x45\0\0\x7F\x01\x7F\0\0");
/// file.extend_from_slice(b"\0\x01\0\x01\0\x02\0\0\0\0\0\0");
/// let form_len = file.len() as u32 - 8;
/// file[4..8].copy_from_slice(&form_len.to_be_bytes());
///
/// let instrument = Instrument::parse(&file)?.expect("the file has an instrument");
/// assert_eq!(instrument.base_note, Some(69));
/// let sustain_loop = instrument.sustain_loop.expect("the instrument has a sustain loop");
/// assert_eq!(sustain_loop.kind, LoopKind::Forward);
/// assert_eq!(sustain_loop.frames, Frame::new(20)..Frame::new(80));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Instrument {
    /// The MIDI note that plays the samples without changing their pitch, from 0 to 127.
    ///
    /// Middle C is 60. The note is `None` if it is invalid.
    pub base_note: Option<u8>,
    /// The interval by which to raise the pitch of the samples when playing them.
    ///
    /// It is negative to lower the pitch. This is the opposite of the pitch fraction in a WAV file,
    /// which is how far the samples are above the base note. The specification limits the interval to
    /// 50 cents up or down, but a file can exceed this.
    pub detune: Cents,
    /// The suggested MIDI notes for the samples, as stored in the file.
    pub note_range: RangeInclusive<u8>,
    /// The suggested MIDI velocities for the samples, as stored in the file.
    pub velocity_range: RangeInclusive<u8>,
    /// The gain to apply to the samples when playing them.
    pub gain: Db,
    /// The loop to play while a note is held.
    pub sustain_loop: Option<Loop>,
    /// The loop to play after a note is released.
    pub release_loop: Option<Loop>,
    /// The invalid fields, in the order of the file.
    ///
    /// A wrong size of the file is also a fault.
    pub faults: Vec<InstrumentFault>,
}

/// A part of the samples that is repeated.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Loop {
    /// The direction in which the frames are played.
    pub kind: LoopKind,
    /// The frames of the loop, which are never empty.
    ///
    /// The file stores positions between frames, so the end is not part of the loop. A range can
    /// exceed the frames of the file: limit it to [`Header::frames`](crate::Header::frames).
    pub frames: Range<Frame>,
}

/// The direction in which a loop is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoopKind {
    /// From the first frame to the last.
    Forward,
    /// Forward and backward in turn.
    Alternating,
}

impl Instrument {
    /// Parses the instrument in an AIFF file.
    ///
    /// `file` is the whole file, because the instrument can follow the samples. Returns `None` if
    /// the file has no `INST` chunk. Only the first `INST` and `MARK` chunks are used.
    ///
    /// The chunks are read up to the end of `file`, even if the header states another size: some
    /// programs append the instrument without updating it. A different size is a
    /// [fault](InstrumentFault::FileLenMismatch). If there is no instrument, compare the size with
    /// [`Header::stated_file_len`](crate::Header::stated_file_len).
    ///
    /// Incomplete chunks after the stated end are ignored, except those of the instrument.
    ///
    /// A loop is `None` if it is invalid, if its play mode is "no looping", or if it does not end
    /// after its start, which also means "no looping" in AIFF. Only an invalid loop is a fault.
    ///
    /// # Errors
    ///
    /// Returns an error if `file` is not an AIFF file, if it ends before the instrument and its
    /// markers are found, or if the `INST` chunk is too short. An invalid field is not an error, but one of the [`faults`](Self::faults).
    pub fn parse(file: &[u8]) -> Result<Option<Self>, InstrumentError> {
        if !file.starts_with(b"FORM") || !matches!(file.get(8..12), Some(b"AIFF" | b"AIFC")) {
            return Err(InstrumentError::NotAiff);
        }
        let stated_len = stated_file_len(file);
        let file_len = file.len() as u64;
        let mut instrument = None;
        let mut markers = None;
        let mut offset = Chunk::FIRST;
        while offset < file_len
            && (instrument.is_none() || markers.is_none() && instrument.is_some_and(has_loops))
        {
            let chunk = Chunk::parse(file, offset);
            match &chunk {
                Some(chunk) if &chunk.id == b"INST" && instrument.is_none() => {
                    if chunk.len < INSTRUMENT_LEN {
                        return Err(InstrumentError::InstrumentChunkTooShort(chunk.len));
                    }
                    let fields = read_slice(file, chunk.start, u64::from(INSTRUMENT_LEN))?;
                    instrument = Some(fields);
                }
                Some(chunk) if &chunk.id == b"MARK" && markers.is_none() => {
                    markers = Some(read_slice(file, chunk.start, u64::from(chunk.len))?);
                }
                _ => {
                    let needed = chunk.as_ref().map_or(offset + 8, Chunk::end);
                    if needed > file_len {
                        // The contents would be after the stated end, so these are other bytes, such as an ID3
                        // tag.
                        if offset + 8 >= stated_len {
                            break;
                        }
                        return Err(InstrumentError::Truncated { needed });
                    }
                }
            }
            offset = chunk.map_or(file_len, |chunk| chunk.next());
        }
        let Some(fields) = instrument else {
            return Ok(None);
        };
        let mut faults = Vec::new();
        if stated_len != file_len {
            faults.push(InstrumentFault::FileLenMismatch {
                stated: stated_len,
                found: file_len,
            });
        }
        let base_note = (fields[0] <= 127).then_some(fields[0]);
        if base_note.is_none() {
            faults.push(InstrumentFault::InvalidBaseNote(fields[0]));
        }
        let sustain_loop = Loop::parse(&fields[8..14], markers).unwrap_or_else(|error| {
            faults.push(InstrumentFault::InvalidSustainLoop(error));
            None
        });
        let release_loop = Loop::parse(&fields[14..20], markers).unwrap_or_else(|error| {
            faults.push(InstrumentFault::InvalidReleaseLoop(error));
            None
        });
        Ok(Some(Self {
            base_note,
            detune: Cents::new(f64::from(fields[1].cast_signed())),
            note_range: fields[2]..=fields[3],
            velocity_range: fields[4]..=fields[5],
            gain: Db::new(f64::from(read_u16(fields, 6).cast_signed())),
            sustain_loop,
            release_loop,
            faults,
        }))
    }
}

/// Returns whether a loop of the `INST` chunk with the contents `fields` has a play mode.
fn has_loops(fields: &[u8]) -> bool {
    read_u16(fields, 8) != 0 || read_u16(fields, 14) != 0
}

impl Loop {
    /// Parses a loop, whose positions are in the `MARK` chunk with the contents `markers`.
    fn parse(fields: &[u8], markers: Option<&[u8]>) -> Result<Option<Self>, LoopError> {
        let kind = match read_u16(fields, 0) {
            0 => return Ok(None),
            1 => LoopKind::Forward,
            2 => LoopKind::Alternating,
            other => return Err(LoopError::InvalidPlayMode(other)),
        };
        let start = marker_position(markers, read_u16(fields, 2))?;
        let end = marker_position(markers, read_u16(fields, 4))?;
        Ok((start < end).then_some(Self {
            kind,
            frames: start..end,
        }))
    }
}

/// Returns the position of the marker with the identifier `id`.
fn marker_position(markers: Option<&[u8]>, id: u16) -> Result<Frame, LoopError> {
    let chunk = markers.ok_or(LoopError::MissingMarker(id))?;
    let too_short = LoopError::MarkerChunkTooShort(id);
    let (marker_count, mut rest) = chunk.split_first_chunk().ok_or(too_short)?;
    for _ in 0..u16::from_be_bytes(*marker_count) {
        // A marker has an identifier, a position, and a name that starts with its length.
        let fields: &[u8; 7] = rest.first_chunk().ok_or(too_short)?;
        if read_u16(fields, 0) == id {
            return Ok(Frame::new(u64::from(read_u32(fields, 2))));
        }
        // The name is padded, so that the marker has an even length.
        let marker_len = (fields.len() + usize::from(fields[6])).next_multiple_of(2);
        rest = rest.get(marker_len..).unwrap_or_default();
    }
    Err(LoopError::MissingMarker(id))
}

/// Returns `len` bytes of the file, starting at `offset`.
fn read_slice(file: &[u8], offset: u64, len: u64) -> Result<&[u8], InstrumentError> {
    let end = offset + len;
    usize::try_from(offset)
        .ok()
        .zip(usize::try_from(end).ok())
        .and_then(|(start, end)| file.get(start..end))
        .ok_or(InstrumentError::Truncated { needed: end })
}
