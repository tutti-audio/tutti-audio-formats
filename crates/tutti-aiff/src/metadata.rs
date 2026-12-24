//! Encoding of the chunks that describe the samples.

use alloc::vec::Vec;

use tutti_units::{Cents, Db, Frame};

use crate::{Instrument, Loop, LoopKind, Marker};

/// The maximum number of markers, whose identifiers are positive 16-bit integers.
const MAX_MARKERS: usize = 0x7FFF;

/// An error returned when an AIFF file cannot represent an instrument, markers or texts.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum MetadataError {
    /// The instrument has no base note, which the file must state.
    #[error("the instrument has no base note")]
    MissingBaseNote,
    /// A note is not a MIDI note, which is between 0 and 127.
    #[error("the note {0} is not between 0 and 127")]
    InvalidNote(u8),
    /// A velocity is not between 1 and 127.
    ///
    /// Parsing keeps such a velocity, so an instrument from an invalid file can have one.
    #[error("the velocity {0} is not between 1 and 127")]
    InvalidVelocity(u8),
    /// The detuning is not a whole number of cents from -50 to 50.
    #[error("the detuning of {} cents is not a whole number from -50 to 50", .0.get())]
    InvalidDetune(Cents),
    /// The gain is not a whole number of decibels from -32768 to 32767.
    #[error("the gain of {} dB is not a whole number from -32768 to 32767", .0.get())]
    InvalidGain(Db),
    /// A loop has no frames.
    #[error("a loop at frame {} has no frames", .0.get())]
    EmptyLoop(Frame),
    /// A marker, or the start or end of a loop, is after the first 2^32 - 1 frames.
    #[error("a marker at frame {} is too far from the start", .0.get())]
    MarkerTooFar(Frame),
    /// There are more than 32767 markers, including those of the loops.
    #[error("there are more than 32767 markers")]
    TooManyMarkers,
    /// A name has more than 255 bytes, or a comment has more than 65535.
    #[error("a text has {found} bytes, but the maximum is {max}")]
    TextTooLong {
        /// The maximum size, in bytes.
        max: usize,
        /// The size of the text, in bytes.
        found: usize,
    },
    /// A text of [`TextChunks`](crate::TextChunks) ends with a null character.
    ///
    /// Such characters are not a part of the text when the file is read, because some programs use
    /// them as padding.
    #[error("a text ends with a null character")]
    NullAtEnd,
    /// The file would be larger than 2 GiB.
    #[error("the file has not enough space")]
    TooLong,
}

/// Encodes the `MARK`, `COMT` and `INST` chunks, except for those without contents.
pub(crate) fn encode(
    instrument: Option<&Instrument>,
    markers: &[Marker],
) -> Result<Vec<u8>, MetadataError> {
    let mut positions: Vec<Frame> = markers.iter().map(|marker| marker.position).collect();
    let instrument = instrument
        .map(|instrument| encode_instrument(instrument, &mut positions))
        .transpose()?;
    if positions.len() > MAX_MARKERS {
        return Err(MetadataError::TooManyMarkers);
    }

    let mut marker_chunk = (positions.len() as u16).to_be_bytes().to_vec();
    let mut comments = Vec::new();
    let mut comment_count = 0u16;
    for (index, position) in positions.iter().enumerate() {
        let id = marker_id(index);
        // The markers of the loops follow the others, and have no texts.
        let (name, comment) = markers
            .get(index)
            .map_or((&[][..], &[][..]), |marker| (&marker.name, &marker.comment));
        let stored =
            u32::try_from(position.get()).map_err(|_| MetadataError::MarkerTooFar(*position))?;
        marker_chunk.extend_from_slice(&id.to_be_bytes());
        marker_chunk.extend_from_slice(&stored.to_be_bytes());
        let name_len = text_len(name, usize::from(u8::MAX))? as u8;
        marker_chunk.push(name_len);
        marker_chunk.extend_from_slice(name);
        marker_chunk.resize(marker_chunk.len().next_multiple_of(2), 0);

        if !comment.is_empty() {
            let comment_len = text_len(comment, usize::from(u16::MAX))? as u16;
            comment_count += 1;
            comments.extend_from_slice(&[0; 4]); // The time, which is not known.
            comments.extend_from_slice(&id.to_be_bytes());
            comments.extend_from_slice(&comment_len.to_be_bytes());
            comments.extend_from_slice(comment);
            comments.resize(comments.len().next_multiple_of(2), 0);
        }
    }

    let mut chunks = Vec::new();
    if !positions.is_empty() {
        push_chunk(&mut chunks, b"MARK", &[&marker_chunk])?;
    }
    if comment_count > 0 {
        push_chunk(
            &mut chunks,
            b"COMT",
            &[&comment_count.to_be_bytes(), &comments],
        )?;
    }
    if let Some(instrument) = instrument {
        push_chunk(&mut chunks, b"INST", &[&instrument])?;
    }
    Ok(chunks)
}

/// Appends a chunk, with a padding byte if its size is odd.
pub(crate) fn push_chunk(
    chunks: &mut Vec<u8>,
    id: &[u8; 4],
    contents: &[&[u8]],
) -> Result<(), MetadataError> {
    let len = contents.iter().map(|part| part.len()).sum::<usize>();
    let len = i32::try_from(len).map_err(|_| MetadataError::TooLong)?;
    chunks.extend_from_slice(id);
    chunks.extend_from_slice(&len.to_be_bytes());
    for part in contents {
        chunks.extend_from_slice(part);
    }
    chunks.resize(chunks.len().next_multiple_of(2), 0);
    Ok(())
}

fn text_len(text: &[u8], max: usize) -> Result<usize, MetadataError> {
    if text.len() > max {
        return Err(MetadataError::TextTooLong {
            max,
            found: text.len(),
        });
    }
    Ok(text.len())
}

/// Returns the identifier of the marker at `index`, which starts at 1.
fn marker_id(index: usize) -> u16 {
    // `encode` returns an error if there are too many markers.
    (index + 1) as u16
}

/// Encodes the contents of an `INST` chunk, and adds missing markers for its loops to `positions`.
fn encode_instrument(
    instrument: &Instrument,
    positions: &mut Vec<Frame>,
) -> Result<Vec<u8>, MetadataError> {
    let whole_number = |value: f64, min: f64, max: f64| {
        let number = value as i16;
        ((min..=max).contains(&value) && f64::from(number) == value).then_some(number)
    };
    let base_note = instrument.base_note.ok_or(MetadataError::MissingBaseNote)?;
    let notes = [
        base_note,
        *instrument.note_range.start(),
        *instrument.note_range.end(),
    ];
    let velocities = [
        *instrument.velocity_range.start(),
        *instrument.velocity_range.end(),
    ];
    if let Some(note) = notes.into_iter().find(|note| *note > 127) {
        return Err(MetadataError::InvalidNote(note));
    }
    if let Some(velocity) = velocities
        .into_iter()
        .find(|velocity| !(1..=127).contains(velocity))
    {
        return Err(MetadataError::InvalidVelocity(velocity));
    }
    let detune = whole_number(instrument.detune.get(), -50.0, 50.0)
        .ok_or(MetadataError::InvalidDetune(instrument.detune))?;
    let gain = whole_number(instrument.gain.get(), -32_768.0, 32_767.0)
        .ok_or(MetadataError::InvalidGain(instrument.gain))?;

    let mut contents = Vec::from([
        base_note,
        (detune as i8).cast_unsigned(),
        notes[1],
        notes[2],
    ]);
    contents.extend_from_slice(&velocities);
    contents.extend_from_slice(&gain.to_be_bytes());
    for each in [&instrument.sustain_loop, &instrument.release_loop] {
        for field in encode_loop(each.as_ref(), positions)? {
            contents.extend_from_slice(&field.to_be_bytes());
        }
    }
    Ok(contents)
}

/// Returns the play mode of a loop, and the identifiers of the markers at its start and end.
fn encode_loop(each: Option<&Loop>, positions: &mut Vec<Frame>) -> Result<[u16; 3], MetadataError> {
    let Some(Loop { kind, frames }) = each else {
        return Ok([0; 3]);
    };
    if frames.is_empty() {
        return Err(MetadataError::EmptyLoop(frames.start));
    }
    let mut marker_at = |position: Frame| {
        let existing = positions.iter().position(|each| *each == position);
        marker_id(existing.unwrap_or_else(|| {
            positions.push(position);
            positions.len() - 1
        }))
    };
    let play_mode = match kind {
        LoopKind::Forward => 1,
        LoopKind::Alternating => 2,
    };
    Ok([play_mode, marker_at(frames.start), marker_at(frames.end)])
}
