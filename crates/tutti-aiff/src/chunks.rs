//! Listing of the chunks of an AIFF file.

use crate::chunk::{ChunkRange, Truncated, is_aiff, read_slice};
use crate::header::stated_file_len;

/// The size of the identifier and size of a chunk, in bytes.
const HEADER_LEN: u64 = 8;

/// An error returned when the chunks of an AIFF file cannot be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChunkError {
    /// The data does not start with `FORM`, followed by `AIFF` or `AIFC`.
    #[error("not an AIFF file")]
    NotAiff,
    /// The file ends too early.
    #[error("at least {needed} bytes of the file are needed")]
    Truncated {
        /// The minimum number of bytes needed, counted from the start of the file.
        needed: u64,
    },
}

/// A part of an AIFF file with data of one kind.
///
/// [`chunks`] returns the chunks of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct Chunk<'a> {
    /// The identifier of the kind of data, such as `*b"COMM"`. Shorter ones end with spaces.
    pub id: [u8; 4],
    /// The data, without the byte that pads it to an even length.
    pub contents: &'a [u8],
}

/// An iterator over the chunks of an AIFF file, which [`chunks`] creates.
///
/// After an error, it returns no more chunks.
#[derive(Clone, Debug)]
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct Chunks<'a> {
    file: &'a [u8],
    /// The position of the next chunk, or `None` after the last one.
    position: Option<u64>,
}

/// Returns an iterator over the chunks of an AIFF file, in the order of the file.
///
/// This gives access to chunks that this crate does not parse, such as those of other programs.
/// `file` is the whole file, which can be an AIFF or AIFF-C file.
///
/// The chunks are read up to the end of `file`, even if the header states another size: some
/// programs append chunks without updating it. After the stated end, the iterator stops at data
/// that is not a complete chunk with a printable identifier, such as padding. Other data there,
/// such as an ID3 tag, can still look like a chunk and be returned.
///
/// # Errors
///
/// Returns [`ChunkError::NotAiff`] if `file` is not an AIFF file. The iterator returns
/// [`ChunkError::Truncated`] instead of an incomplete chunk before the stated end, or anywhere if
/// the stated size is zero.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::SampleRate;
///
/// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2]))?;
/// for chunk in tutti_aiff::chunks(&file)? {
///     let chunk = chunk?;
///     println!("{}: {} bytes", chunk.id.escape_ascii(), chunk.contents.len());
/// }
/// # let ids: Result<Vec<_>, _> = tutti_aiff::chunks(&file)?.map(|chunk| Ok(chunk?.id)).collect();
/// # assert_eq!(ids, Ok::<_, tutti_aiff::ChunkError>(vec![*b"COMM", *b"SSND"]));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn chunks(file: &[u8]) -> Result<Chunks<'_>, ChunkError> {
    if !is_aiff(file) {
        return Err(ChunkError::NotAiff);
    }
    Ok(Chunks {
        file,
        position: Some(ChunkRange::FIRST),
    })
}

impl<'a> Iterator for Chunks<'a> {
    type Item = Result<Chunk<'a>, ChunkError>;

    fn next(&mut self) -> Option<Self::Item> {
        let position = self.position.take()?;
        if position >= self.file.len() as u64 {
            return None;
        }
        let contents_start = position + HEADER_LEN;
        let stated_len = stated_file_len(self.file);
        // Programs that write a file step by step can leave a size of zero.
        let is_len_stated = stated_len > HEADER_LEN;
        let is_after_end = is_len_stated && contents_start > stated_len;

        let truncated = Truncated {
            needed: contents_start,
        };
        let chunk = ChunkRange::parse(self.file, position).ok_or(truncated);
        match chunk.and_then(|range| Ok((read_slice(self.file, range.start, range.len)?, range))) {
            Ok((_, range)) if is_after_end && !is_text(range.id) => None,
            Ok((contents, range)) => {
                self.position = Some(range.next());
                let id = range.id;
                Some(Ok(Chunk { id, contents }))
            }
            Err(_) if is_after_end => None,
            Err(Truncated { needed }) => Some(Err(ChunkError::Truncated { needed })),
        }
    }
}

/// Returns whether an identifier has only printable characters. The specification allows no others.
fn is_text(id: [u8; 4]) -> bool {
    id.iter().all(|byte| matches!(byte, b' '..=b'~'))
}

impl core::iter::FusedIterator for Chunks<'_> {}
