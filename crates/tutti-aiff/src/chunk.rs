//! The positions and sizes of the chunks of an AIFF file.

use crate::header::stated_file_len;

/// A chunk, whose contents may be incomplete.
pub(crate) struct ChunkRange {
    pub(crate) id: [u8; 4],
    /// The position of the contents in the file, in bytes.
    pub(crate) start: u64,
    /// The size of the contents, in bytes.
    pub(crate) len: u32,
}

impl ChunkRange {
    /// The position of the first chunk in the file.
    pub(crate) const FIRST: u64 = 12;

    /// Parses the header of the chunk at `offset`, or returns `None` if `bytes` ends before it
    /// does.
    pub(crate) fn parse(bytes: &[u8], offset: u64) -> Option<Self> {
        let header: &[u8; 8] = bytes.get(usize::try_from(offset).ok()?..)?.first_chunk()?;
        let [id @ .., len_0, len_1, len_2, len_3] = *header;
        Some(Self {
            id,
            start: offset + header.len() as u64,
            len: u32::from_be_bytes([len_0, len_1, len_2, len_3]),
        })
    }

    /// Returns the position of the end of the contents, in bytes.
    pub(crate) fn end(&self) -> u64 {
        self.start + u64::from(self.len)
    }

    /// Returns the position of the next chunk. Chunks are padded to an even length.
    pub(crate) fn next(&self) -> u64 {
        self.start + u64::from(self.len).next_multiple_of(2)
    }
}

/// Returns whether `file` starts with the identifiers of an AIFF file.
pub(crate) fn is_aiff(file: &[u8]) -> bool {
    file.starts_with(b"FORM") && matches!(file.get(8..12), Some(b"AIFF" | b"AIFC"))
}

/// An error returned when the file ends before `needed` bytes.
pub(crate) struct Truncated {
    pub(crate) needed: u64,
}

/// Returns the first wanted chunk of `file` at or after `offset`, whose contents may be incomplete.
///
/// The search goes on to the end of `file`, even if the header states another size: some programs
/// append chunks without updating it. An incomplete chunk is an error, except after the stated end.
/// There it is ignored, because it can be something else, such as an ID3 tag.
pub(crate) fn find_chunk(
    file: &[u8],
    mut offset: u64,
    is_wanted: impl Fn(&ChunkRange) -> bool,
) -> Result<Option<ChunkRange>, Truncated> {
    let file_len = file.len() as u64;
    while offset < file_len {
        let contents_start = offset + 8;
        let chunk = ChunkRange::parse(file, offset);
        let needed = chunk.as_ref().map_or(contents_start, ChunkRange::end);
        offset = chunk.as_ref().map_or(file_len, ChunkRange::next);
        if chunk.as_ref().is_some_and(&is_wanted) {
            return Ok(chunk);
        }
        if needed > file_len {
            if contents_start >= stated_file_len(file) {
                break;
            }
            return Err(Truncated { needed });
        }
    }
    Ok(None)
}

/// Returns `len` bytes of the file, starting at `offset`.
pub(crate) fn read_slice(file: &[u8], offset: u64, len: u32) -> Result<&[u8], Truncated> {
    let end = offset + u64::from(len);
    usize::try_from(offset)
        .ok()
        .zip(usize::try_from(end).ok())
        .and_then(|(start, end)| file.get(start..end))
        .ok_or(Truncated { needed: end })
}
