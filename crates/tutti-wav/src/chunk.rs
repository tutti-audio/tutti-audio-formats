//! The positions and sizes of the chunks of a WAV file.

use alloc::vec::Vec;

/// The identifiers at the start of a file. The last two are for files with 64-bit sizes.
pub(crate) const FILE_IDS: [&[u8; 4]; 3] = [b"RIFF", b"RF64", b"BW64"];

/// Returns whether `file` starts with the identifiers of a WAV file.
pub(crate) fn is_wav(file: &[u8]) -> bool {
    FILE_IDS.iter().any(|id| file.starts_with(*id)) && file.get(8..12) == Some(b"WAVE")
}

/// The size of a chunk's identifier and size, in bytes.
pub(crate) const HEADER_LEN: u64 = 8;
/// The size of the fields of a `ds64` chunk before its table, in bytes.
const SIZE_FIELDS_LEN: u64 = 28;
/// The size of an entry in the table of a `ds64` chunk, in bytes.
const TABLE_ENTRY_LEN: usize = 12;

/// An error returned when the chunks of a WAV file cannot be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChunkError {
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
}

/// A chunk, whose contents may be incomplete.
pub(crate) struct ChunkRange {
    pub(crate) id: [u8; 4],
    /// The position of the contents in the file, in bytes.
    pub(crate) start: u64,
    /// The size of the contents, in bytes.
    pub(crate) len: u64,
}

impl ChunkRange {
    /// Returns the position of the end of the contents, in bytes.
    pub(crate) fn end(&self) -> u64 {
        self.start.saturating_add(self.len)
    }

    /// Returns the position of the next chunk. Chunks are padded to an even length.
    pub(crate) fn next(&self) -> u64 {
        // The start is even, because every chunk before this one is padded.
        self.end().checked_next_multiple_of(2).unwrap_or(u64::MAX)
    }
}

/// The 64-bit sizes in a `ds64` chunk.
#[derive(Clone, Debug)]
struct LargeSizes {
    file: u64,
    data: u64,
    frames: u64,
    /// The identifiers and sizes of other chunks, sorted by identifier.
    ///
    /// Searching an unsorted table for every chunk would take minutes for a file made for that.
    table: Vec<([u8; 4], u64)>,
}

/// Reads the chunks at the start of a file.
#[derive(Clone, Debug)]
pub(crate) struct ChunkReader<'a> {
    pub(crate) bytes: &'a [u8],
    large_sizes: Option<LargeSizes>,
}

impl<'a> ChunkReader<'a> {
    /// The position of the first chunk in the file.
    pub(crate) const FIRST: u64 = 12;

    /// Creates a reader for a file that starts with one of [`FILE_IDS`].
    pub(crate) fn new(bytes: &'a [u8]) -> Result<Self, ChunkError> {
        let mut reader = Self {
            bytes,
            large_sizes: None,
        };
        if !bytes.starts_with(b"RF64") && !bytes.starts_with(b"BW64") {
            return Ok(reader);
        }
        let first = reader.chunk(Self::FIRST).ok_or(ChunkError::Truncated {
            needed: Self::FIRST + HEADER_LEN,
        })?;
        if &first.id != b"ds64" {
            return Err(ChunkError::MissingSizeChunk);
        }
        // The size is not a 64-bit one, because these are not known yet.
        let found = first.len as u32;
        let check_len = |expected| {
            if first.len < expected {
                return Err(ChunkError::SizeChunkTooShort { expected, found });
            }
            let end = first.start + expected;
            usize::try_from(end)
                .ok()
                .and_then(|end| bytes.get(first.start as usize..end))
                .ok_or(ChunkError::Truncated { needed: end })
        };
        let fields = check_len(SIZE_FIELDS_LEN)?;
        let table_len = u64::from(read_u32(fields, 24)) * TABLE_ENTRY_LEN as u64;
        let contents = check_len(SIZE_FIELDS_LEN + table_len)?;
        let (entries, _) = contents[SIZE_FIELDS_LEN as usize..].as_chunks::<TABLE_ENTRY_LEN>();
        let mut table: Vec<_> = entries
            .iter()
            .map(|entry| ([entry[0], entry[1], entry[2], entry[3]], read_u64(entry, 4)))
            .collect();
        // Entries with the same identifier keep their order, and the first one is used.
        table.sort_by_key(|(id, _)| *id);
        reader.large_sizes = Some(LargeSizes {
            file: read_u64(fields, 0),
            data: read_u64(fields, 8),
            frames: read_u64(fields, 16),
            table,
        });
        Ok(reader)
    }

    /// Returns the chunk at `offset`, or `None` if the bytes end before its contents.
    pub(crate) fn chunk(&self, offset: u64) -> Option<ChunkRange> {
        let header: &[u8; HEADER_LEN as usize] = self
            .bytes
            .get(usize::try_from(offset).ok()?..)?
            .first_chunk()?;
        let [id @ .., _, _, _, _] = *header;
        let len = self.size(read_u32(header, 4), |sizes| {
            if &id == b"data" {
                return Some(sizes.data);
            }
            let index = sizes.table.partition_point(|(entry_id, _)| *entry_id < id);
            let (entry_id, size) = sizes.table.get(index)?;
            (*entry_id == id).then_some(*size)
        });
        Some(ChunkRange {
            id,
            start: offset + HEADER_LEN,
            len,
        })
    }

    /// Returns the first wanted chunk at or after `offset`, whose contents may be incomplete.
    ///
    /// The bytes are the whole file. The search goes on to their end, even if the header states
    /// another size: some programs append chunks without updating it. An incomplete chunk is an
    /// error, except after the stated end. There it is ignored, because it can be something else,
    /// such as an ID3 tag.
    pub(crate) fn find(
        &self,
        mut offset: u64,
        is_wanted: impl Fn(&ChunkRange) -> bool,
    ) -> Result<Option<ChunkRange>, ChunkError> {
        let file_len = self.bytes.len() as u64;
        while offset < file_len {
            let contents_start = offset + HEADER_LEN;
            let chunk = self.chunk(offset);
            let needed = chunk.as_ref().map_or(contents_start, ChunkRange::end);
            offset = chunk.as_ref().map_or(file_len, ChunkRange::next);
            if chunk.as_ref().is_some_and(&is_wanted) {
                return Ok(chunk);
            }
            if needed > file_len {
                if contents_start >= self.stated_file_len() {
                    break;
                }
                return Err(ChunkError::Truncated { needed });
            }
        }
        Ok(None)
    }

    /// Returns the contents of a chunk.
    pub(crate) fn contents(&self, chunk: &ChunkRange) -> Result<&'a [u8], ChunkError> {
        self.slice(chunk.start, chunk.len)
    }

    /// Returns `len` bytes, starting at `offset`.
    pub(crate) fn slice(&self, offset: u64, len: u64) -> Result<&'a [u8], ChunkError> {
        let end = offset.saturating_add(len);
        usize::try_from(offset)
            .ok()
            .zip(usize::try_from(end).ok())
            .and_then(|(start, end)| self.bytes.get(start..end))
            .ok_or(ChunkError::Truncated { needed: end })
    }

    /// Returns the size of the file that its header states, in bytes.
    pub(crate) fn stated_file_len(&self) -> u64 {
        self.size(read_u32(self.bytes, 4), |sizes| Some(sizes.file))
            .saturating_add(HEADER_LEN)
    }

    /// Returns the number of frames that the file states, where `stored` is that in the `fact`
    /// chunk.
    pub(crate) fn stated_frames(&self, stored: u32) -> u64 {
        self.size(stored, |sizes| Some(sizes.frames))
    }

    /// Returns the size that the 32-bit field `stored` stands for.
    ///
    /// If it is `u32::MAX` and the file has 64-bit sizes, `large_size` returns the size.
    fn size(&self, stored: u32, large_size: impl FnOnce(&LargeSizes) -> Option<u64>) -> u64 {
        self.large_sizes
            .as_ref()
            .filter(|_| stored == u32::MAX)
            .and_then(large_size)
            .unwrap_or(u64::from(stored))
    }
}

pub(crate) fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// Reads a 64-bit number, whose lower half comes first.
pub(crate) fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from(read_u32(bytes, offset)) | u64::from(read_u32(bytes, offset + 4)) << 32
}

/// Returns the bytes before the first null character.
pub(crate) fn until_null(text: &[u8]) -> &[u8] {
    text.split(|byte| *byte == 0).next().unwrap_or_default()
}
