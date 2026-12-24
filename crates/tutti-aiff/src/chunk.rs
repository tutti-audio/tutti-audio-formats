//! The chunks of a AIFF file.

/// A chunk, whose contents may be incomplete.
pub(crate) struct Chunk {
    pub(crate) id: [u8; 4],
    /// The position of the contents in the file, in bytes.
    pub(crate) start: u64,
    /// The size of the contents, in bytes.
    pub(crate) len: u32,
}

impl Chunk {
    /// The position of the first chunk in the file.
    pub(crate) const FIRST: u64 = 12;

    /// Parses the header of the chunk at `offset`, or returns `None` if `bytes` ends before it does.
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
