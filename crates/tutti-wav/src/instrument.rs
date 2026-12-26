//! Parsing and encoding of the `smpl` chunk of a WAV file.

use alloc::vec::Vec;
use core::num::NonZeroU32;
use core::ops::Range;

use tutti_units::{Cents, Frame, SampleRate};

use crate::MetadataError;
use crate::chunk::{ChunkError, ChunkRange, ChunkReader, is_wav, read_u32};

/// The size of the fields of a `smpl` chunk before its loops, in bytes.
const FIELDS_LEN: u64 = 36;
/// The size of a loop in a `smpl` chunk, in bytes.
const LOOP_LEN: usize = 24;
/// The identifier of the first encoded loop.
///
/// A loop with the identifier of a marker has its name, so this is larger than those of markers.
const FIRST_LOOP_ID: u32 = 1 << 31;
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
            ChunkError::NotWav => Self::NotWav,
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
/// A *sampler* is an instrument that plays a recording at the pitch of each note. It needs to know
/// which note the recording is, and which part to *loop* (repeat) while a key is down.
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
    /// The MIDI note number that plays the samples at their original pitch, from 0 to 127.
    ///
    /// Middle C is 60. The note is `None` if it is invalid.
    pub base_note: Option<u8>,
    /// The pitch of the samples above the base note, in cents (hundredths of a semitone).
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
    /// The file stores the position of the last frame, which is part of the loop, so this range
    /// ends one frame after it. Some programs store the end of the loop instead, and then the range
    /// ends one frame too late. A range can exceed the frames of the file: limit it to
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
    /// Creates an instrument with a base note from 0 to 127, and without loops.
    ///
    /// See [`Encoder::set_instrument`](crate::Encoder::set_instrument) for an example.
    #[must_use]
    pub const fn new(base_note: u8) -> Self {
        Self {
            base_note: Some(base_note),
            base_note_offset: Cents::ZERO,
            loops: Vec::new(),
            faults: Vec::new(),
        }
    }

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
    /// if the `smpl` chunk is too short. An invalid field is not an error, but one of the
    /// [`faults`](Self::faults).
    ///
    /// # Examples
    ///
    /// See [`Instrument`](Self#examples) for an example.
    pub fn parse(file: &[u8]) -> Result<Option<Self>, InstrumentError> {
        if !is_wav(file) {
            return Err(InstrumentError::NotWav);
        }
        let chunks = ChunkReader::new(file)?;
        let Some(chunk) = chunks.find(ChunkReader::FIRST, |chunk| &chunk.id == b"smpl")? else {
            return Ok(None);
        };
        let mut instrument = Self::parse_chunk(&chunks, &chunk)?;
        let stated = chunks.stated_file_len();
        let found = file.len() as u64;
        if stated != found {
            let fault = InstrumentFault::FileLenMismatch { stated, found };
            instrument.faults.insert(0, fault);
        }
        Ok(Some(instrument))
    }

    /// Parses a `smpl` chunk.
    fn parse_chunk(chunks: &ChunkReader<'_>, chunk: &ChunkRange) -> Result<Self, InstrumentError> {
        let check_len = |expected| {
            if chunk.len < expected {
                return Err(InstrumentError::ChunkTooShort {
                    expected,
                    found: chunk.len,
                });
            }
            Ok(())
        };
        check_len(FIELDS_LEN)?;
        let fields = chunks.slice(chunk.start, FIELDS_LEN)?;
        let base_note = read_u32(fields, 12);
        let loops_len = u64::from(read_u32(fields, 28)) * LOOP_LEN as u64;
        check_len(FIELDS_LEN + loops_len)?;
        let (loop_fields, _) = chunks
            .slice(chunk.start + FIELDS_LEN, loops_len)?
            .as_chunks();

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

impl Instrument {
    /// Encodes the contents of a `smpl` chunk.
    pub(crate) fn encode(&self, sample_rate: SampleRate) -> Result<Vec<u8>, MetadataError> {
        let base_note = self.base_note.ok_or(MetadataError::MissingBaseNote)?;
        if base_note > 127 {
            return Err(MetadataError::InvalidBaseNote(base_note));
        }
        let offset = self.base_note_offset;
        let pitch_fraction = encode_fraction(offset.get() / Cents::SEMITONE.get())
            .ok_or(MetadataError::InvalidBaseNoteOffset(offset))?;
        let loops_len = u32::try_from(self.loops.len()).map_err(|_| MetadataError::TooLong)?;
        // This is rounded, and only for the sampler to choose a sample rate.
        let nanoseconds = (1e9 / sample_rate.get() + 0.5) as u32;

        let mut contents = Vec::new();
        // The manufacturer, product and SMPTE offset are not known, which zeros state.
        for field in [0, 0, nanoseconds, u32::from(base_note), pitch_fraction] {
            contents.extend_from_slice(&u32::to_le_bytes(field));
        }
        for field in [0, 0, loops_len, 0] {
            contents.extend_from_slice(&u32::to_le_bytes(field));
        }
        for (index, each) in self.loops.iter().enumerate() {
            let fields = each
                .encode(FIRST_LOOP_ID + index as u32)
                .ok_or(MetadataError::InvalidLoop { index })?;
            for field in fields {
                contents.extend_from_slice(&field.to_le_bytes());
            }
        }
        Ok(contents)
    }
}

impl Loop {
    /// Creates a loop of `frames` that is played forward and without end.
    ///
    /// See [`Encoder::set_instrument`](crate::Encoder::set_instrument) for an example.
    #[must_use]
    pub const fn new(frames: Range<Frame>) -> Self {
        Self {
            kind: LoopKind::Forward,
            frames,
            fraction: 0.0,
            play_count: None,
        }
    }

    /// Returns the fields of the loop in the file, or `None` if they cannot represent it.
    fn encode(&self, id: u32) -> Option<[u32; 6]> {
        if self.frames.is_empty() {
            return None;
        }
        Some([
            id,
            match self.kind {
                LoopKind::Forward => 0,
                LoopKind::Alternating => 1,
                LoopKind::Backward => 2,
                LoopKind::Other(0..=2) => return None,
                LoopKind::Other(kind) => kind,
            },
            u32::try_from(self.frames.start.get()).ok()?,
            u32::try_from(self.frames.end.get() - 1).ok()?,
            encode_fraction(self.fraction)?,
            self.play_count.map_or(0, NonZeroU32::get),
        ])
    }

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

/// Converts a number from 0 up to but not including 1 to the nearest 32-bit fraction.
fn encode_fraction(value: f64) -> Option<u32> {
    // The conversion to an integer saturates, so a number just below 1 is the largest fraction.
    (0.0..1.0)
        .contains(&value)
        .then_some((value * FRACTIONS_PER_UNIT + 0.5) as u32)
}
