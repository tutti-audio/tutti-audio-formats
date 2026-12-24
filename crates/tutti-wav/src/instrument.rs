//! Parsing of the `smpl` chunk of a WAV file.

use alloc::vec::Vec;
use core::num::NonZeroU32;
use core::ops::Range;

use tutti_units::{Cents, Frame};

use crate::chunk::{Chunk, ChunkError, ChunkReader, FILE_IDS, read_u32};

/// The size of the fields of a `smpl` chunk before its loops, in bytes.
const FIELDS_LEN: u64 = 36;
/// The size of a loop in a `smpl` chunk, in bytes.
const LOOP_LEN: usize = 24;
/// The number of values of a 32-bit fraction.
const FRACTIONS_PER_UNIT: f64 = 4_294_967_296.0;

/// An error returned when the instrument in a WAV file cannot be parsed.
///
/// The samples of the file may still be valid, because they do not depend on the instrument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InstrumentError {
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
    /// The `smpl` chunk is too short for its fields and loops.
    #[error("the `smpl` chunk has {found} bytes, but needs {expected}")]
    ChunkTooShort {
        /// The size needed for the fields and loops, in bytes.
        expected: u64,
        /// The size of the chunk, in bytes.
        found: u64,
    },
}

impl From<ChunkError> for InstrumentError {
    fn from(error: ChunkError) -> Self {
        match error {
            ChunkError::Truncated { needed } => Self::Truncated { needed },
            ChunkError::MissingSizeChunk => Self::MissingSizeChunk,
            ChunkError::SizeChunkTooShort { expected, found } => {
                Self::SizeChunkTooShort { expected, found }
            }
        }
    }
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
    InvalidBaseNote(u32),
    /// The last frame of a loop is before its first frame.
    #[error("loop {index} starts at frame {start}, but its last frame is {last}")]
    InvalidLoop {
        /// The index of the loop in the file, starting at 0.
        index: usize,
        /// The position of the first frame.
        start: u32,
        /// The position of the last frame.
        last: u32,
    },
}

/// How a sampler plays a WAV file as an instrument.
///
/// This is the content of the `smpl` chunk. Invalid fields are in [`faults`](Self::faults), and the
/// others can be used.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::{Frame, SampleRate};
/// use tutti_wav::{Instrument, LoopKind};
///
/// let mut file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[0i16; 100]))?;
/// // Add an instrument with the base note 69 and a loop of the frames from 20 to 79.
/// file.extend_from_slice(b"smpl");
/// for field in [60, 0, 0, 0, 69, 0, 0, 0, 1, 0, /* The loop: */ 0, 0, 20, 79, 0, 0] {
///     file.extend_from_slice(&u32::to_le_bytes(field));
/// }
/// let riff_len = file.len() as u32 - 8;
/// file[4..8].copy_from_slice(&riff_len.to_le_bytes());
///
/// let instrument = Instrument::parse(&file)?.expect("the file has an instrument");
/// assert_eq!(instrument.base_note, Some(69));
/// assert_eq!(instrument.loops[0].kind, LoopKind::Forward);
/// assert_eq!(instrument.loops[0].frames, Frame::new(20)..Frame::new(80));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Instrument {
    /// The MIDI note that plays the samples at their original pitch, from 0 to 127.
    ///
    /// Middle C is 60. The note is `None` if it is invalid.
    pub base_note: Option<u8>,
    /// The interval from the base note up to the pitch of the samples.
    ///
    /// It is at least zero and less than a semitone. To play the base note in tune, lower the
    /// samples by this interval. This is the opposite of the detuning in an AIFF file, which is the
    /// interval by which to raise the samples.
    pub base_note_offset: Cents,
    /// The valid loops, in the order of the file.
    pub loops: Vec<Loop>,
    /// The invalid fields, in the order of the file.
    ///
    /// A wrong size of the file is also a fault.
    pub faults: Vec<InstrumentFault>,
}

/// A part of the samples that is repeated.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Loop {
    /// The direction in which the frames are played.
    pub kind: LoopKind,
    /// The frames of the loop, which are never empty.
    ///
    /// The file stores the position of the last frame, which is part of the loop, so this range ends
    /// one frame after it. Some programs store the end of the loop instead, and then the range ends
    /// one frame too late. A range can exceed the frames of the file: limit it to
    /// [`Header::frames`](crate::Header::frames).
    pub frames: Range<Frame>,
    /// The fraction of a frame that fine-tunes the loop, from 0 up to but not including 1.
    pub fraction: f64,
    /// The number of times to play the loop, or `None` to repeat it without end.
    pub play_count: Option<NonZeroU32>,
}

/// The direction in which a loop is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoopKind {
    /// From the first frame to the last.
    Forward,
    /// Forward and backward in turn.
    Alternating,
    /// From the last frame to the first.
    Backward,
    /// Another type, which the specification reserves or leaves to the manufacturer of a sampler.
    Other(u32),
}

impl Instrument {
    /// Parses the instrument in a WAV file.
    ///
    /// `file` is the whole file, because the instrument usually follows the samples. Returns `None`
    /// if the file has no `smpl` chunk. Only the first one is used.
    ///
    /// The chunks are read up to the end of `file`, even if the header states another size: some
    /// programs append the instrument without updating it. A different size is a
    /// [fault](InstrumentFault::FileLenMismatch). If there is no instrument, compare the size with
    /// [`Header::stated_file_len`](crate::Header::stated_file_len).
    ///
    /// Incomplete chunks after the stated end are ignored, except those of the instrument.
    ///
    /// # Errors
    ///
    /// Returns an error if `file` is not a WAV file, if it ends before the instrument is found, or
    /// if the `smpl` chunk is too short. An invalid field is not an error, but one of the [`faults`](Self::faults).
    pub fn parse(file: &[u8]) -> Result<Option<Self>, InstrumentError> {
        let has_file_id = FILE_IDS.iter().any(|id| file.starts_with(*id));
        if !has_file_id || file.get(8..12) != Some(b"WAVE") {
            return Err(InstrumentError::NotWav);
        }
        let chunks = ChunkReader::new(file)?;
        let stated_len = chunks.stated_file_len();
        let file_len = file.len() as u64;
        let mut offset = ChunkReader::FIRST;
        while offset < file_len {
            let chunk = chunks.chunk(offset);
            if let Some(chunk) = &chunk
                && &chunk.id == b"smpl"
            {
                let mut instrument = Self::parse_chunk(file, chunk.start, chunk.len)?;
                if stated_len != file_len {
                    let fault = InstrumentFault::FileLenMismatch {
                        stated: stated_len,
                        found: file_len,
                    };
                    instrument.faults.insert(0, fault);
                }
                return Ok(Some(instrument));
            }
            let needed = chunk.as_ref().map_or(offset + 8, Chunk::end);
            if needed > file_len {
                // The contents would be after the stated end, so these are other bytes, such as an ID3
                // tag.
                if offset + 8 >= stated_len {
                    break;
                }
                return Err(InstrumentError::Truncated { needed });
            }
            offset = chunk.map_or(file_len, |chunk| chunk.next());
        }
        Ok(None)
    }

    /// Parses the chunk whose body is `len` bytes long and starts at `start`.
    fn parse_chunk(file: &[u8], start: u64, len: u64) -> Result<Self, InstrumentError> {
        let check_len = |expected| {
            if len < expected {
                return Err(InstrumentError::ChunkTooShort {
                    expected,
                    found: len,
                });
            }
            Ok(())
        };
        check_len(FIELDS_LEN)?;
        let fields = read_slice(file, start, FIELDS_LEN)?;
        let base_note = read_u32(fields, 12);
        let loops_len = u64::from(read_u32(fields, 28)) * LOOP_LEN as u64;
        check_len(FIELDS_LEN + loops_len)?;
        let (loop_fields, _) = read_slice(file, start + FIELDS_LEN, loops_len)?.as_chunks();

        let mut faults = Vec::new();
        let valid_base_note = u8::try_from(base_note).ok().filter(|note| *note <= 127);
        if valid_base_note.is_none() {
            faults.push(InstrumentFault::InvalidBaseNote(base_note));
        }
        let mut loops = Vec::with_capacity(loop_fields.len());
        for (index, fields) in loop_fields.iter().enumerate() {
            match Loop::parse(fields, index) {
                Ok(valid_loop) => loops.push(valid_loop),
                Err(fault) => faults.push(fault),
            }
        }
        Ok(Self {
            base_note: valid_base_note,
            base_note_offset: Cents::SEMITONE * fraction(read_u32(fields, 16)),
            loops,
            faults,
        })
    }
}

impl Loop {
    /// Parses the loop at `index` in the chunk.
    fn parse(fields: &[u8; LOOP_LEN], index: usize) -> Result<Self, InstrumentFault> {
        let start = read_u32(fields, 8);
        let last = read_u32(fields, 12);
        if last < start {
            return Err(InstrumentFault::InvalidLoop { index, start, last });
        }
        Ok(Self {
            kind: match read_u32(fields, 4) {
                0 => LoopKind::Forward,
                1 => LoopKind::Alternating,
                2 => LoopKind::Backward,
                other => LoopKind::Other(other),
            },
            frames: Frame::new(u64::from(start))..Frame::new(u64::from(last) + 1),
            fraction: fraction(read_u32(fields, 16)),
            play_count: NonZeroU32::new(read_u32(fields, 20)),
        })
    }
}

/// Converts a 32-bit fraction to a number from 0 up to but not including 1.
fn fraction(value: u32) -> f64 {
    f64::from(value) / FRACTIONS_PER_UNIT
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
