//! Encoding of the chunks that describe the samples.

use alloc::vec::Vec;

use tutti_units::{Cents, Frame};

use crate::{Date, LoudnessKind, Time};

/// An error returned when a WAV file cannot represent an instrument, markers or other metadata.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum MetadataError {
    /// The instrument has no base note, which the file must state.
    #[error("the instrument has no base note")]
    MissingBaseNote,
    /// The base note is not a MIDI note, which is between 0 and 127.
    #[error("the base note {0} is not between 0 and 127")]
    InvalidBaseNote(u8),
    /// The offset of the base note is negative, or not less than a semitone.
    #[error("the base note offset of {} cents is not from 0 to less than 100", .0.get())]
    InvalidBaseNoteOffset(Cents),
    /// A loop is empty, has frames after the first 2^32, or has an invalid fraction or kind.
    ///
    /// The fraction must be from 0 to less than 1. [`LoopKind::Other`](crate::LoopKind::Other) must
    /// not contain 0, 1 or 2, which are the other kinds.
    #[error("loop {index} is empty, too far from the start, or has an invalid fraction or kind")]
    InvalidLoop {
        /// The index of the loop.
        index: usize,
    },
    /// A marker is after the first 2^32 frames.
    ///
    /// Only encoders with space for 64-bit sizes can write such markers.
    #[error("a marker at frame {} is too far from the start", .0.get())]
    MarkerTooFar(Frame),
    /// The region of a marker has more than 2^32 - 1 frames.
    #[error("the region of the marker at frame {} is too long", .0.get())]
    RegionTooLong(Frame),
    /// A text contains a null character, which marks the end of a text in the file.
    #[error("a text contains a null character")]
    NullInText,
    /// The identifier of a text has a character that is not printable ASCII.
    #[error("the identifier `{}` has a character that is not printable ASCII", .0.escape_ascii())]
    InvalidInfoId([u8; 4]),
    /// A text of a broadcast extension is longer than its field.
    #[error("a text has {found} bytes, but its field has {max}")]
    TextTooLong {
        /// The size of the field, in bytes.
        max: usize,
        /// The size of the text, in bytes.
        found: usize,
    },
    /// The date does not exist, or its year has more than four digits.
    #[error("the date {0:?} is invalid")]
    InvalidDate(Date),
    /// The time does not exist.
    #[error("the time {0:?} is invalid")]
    InvalidTime(Time),
    /// A loudness is not in the range that the specification allows.
    ///
    /// The range is -99.99 to 99.99, or 0 to 99.99 for [`Loudness::range`](crate::Loudness::range).
    #[error("the loudness {value} is not in the allowed range ({kind:?})")]
    InvalidLoudness {
        /// The field of [`Loudness`](crate::Loudness) that is invalid.
        kind: LoudnessKind,
        /// The value.
        value: f64,
    },
    /// The unique identifier of the broadcast extension is zero, which means that it is not stated.
    #[error("the unique identifier is zero")]
    ZeroUniqueId,
    /// The broadcast extension has a field that its version does not have.
    ///
    /// The unique identifier needs version 1, and the loudness needs version 2.
    #[error("version {0} of the broadcast extension does not have all of the fields")]
    NotInVersion(u16),
    /// The file would be larger than its sizes can state.
    #[error("the file has not enough space")]
    TooLong,
}

/// Creates a chunk, with a padding byte if its size is odd.
pub(crate) fn encode_chunk(id: &[u8; 4], contents: &[u8]) -> Result<Vec<u8>, MetadataError> {
    let len = u32::try_from(contents.len()).map_err(|_| MetadataError::TooLong)?;
    let mut chunk = Vec::with_capacity(contents.len() + 9);
    chunk.extend_from_slice(id);
    chunk.extend_from_slice(&len.to_le_bytes());
    chunk.extend_from_slice(contents);
    chunk.resize(chunk.len().next_multiple_of(2), 0);
    Ok(chunk)
}

/// Returns `text`, or an error if it contains a null character.
pub(crate) fn check_text(text: &[u8]) -> Result<&[u8], MetadataError> {
    if text.contains(&0) {
        return Err(MetadataError::NullInText);
    }
    Ok(text)
}
