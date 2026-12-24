//! Buffered reading of a file.

use alloc::vec::Vec;

use crate::io::{self, Read, Seek, SeekFrom};

/// The minimum number of bytes to read at a time.
const READ_LEN: usize = 1 << 15;

/// A reader whose buffer can hold any number of consecutive bytes.
#[derive(Debug)]
pub(crate) struct ByteReader<R> {
    /// The reader, which is positioned at the end of `buffer`.
    reader: R,
    /// The size of the file.
    len: u64,
    buffer: Vec<u8>,
    /// The position of `buffer` in the file.
    buffer_offset: u64,
    /// The number of bytes in `buffer` that were consumed.
    consumed: usize,
}

impl<R: Read + Seek> ByteReader<R> {
    /// Creates a reader at the start of the file.
    pub(crate) fn new(mut reader: R) -> io::Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        reader.rewind()?;
        Ok(Self {
            reader,
            len,
            buffer: Vec::new(),
            buffer_offset: 0,
            consumed: 0,
        })
    }

    /// Returns the size of the file.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Returns the position in the file.
    pub(crate) fn offset(&self) -> u64 {
        self.buffer_offset + self.consumed as u64
    }

    /// Returns the next bytes without consuming them.
    ///
    /// There are fewer than `len` only at the end of the file, and there can be more.
    pub(crate) fn fill(&mut self, len: usize) -> io::Result<&[u8]> {
        let available = self.buffer.len() - self.consumed;
        if available < len {
            self.buffer.drain(..self.consumed);
            self.buffer_offset += self.consumed as u64;
            self.consumed = 0;
            let missing = (len - available).max(READ_LEN);
            self.reader
                .by_ref()
                .take(missing as u64)
                .read_to_end(&mut self.buffer)?;
        }
        Ok(&self.buffer[self.consumed..])
    }

    /// Moves past the next `len` bytes, which must be in the buffer.
    pub(crate) fn consume(&mut self, len: usize) {
        debug_assert!(len <= self.buffer.len() - self.consumed);
        self.consumed += len;
    }

    /// Moves to `offset`.
    pub(crate) fn seek(&mut self, offset: u64) -> io::Result<()> {
        let index = offset
            .checked_sub(self.buffer_offset)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|&index| index <= self.buffer.len());
        if let Some(index) = index {
            self.consumed = index;
            return Ok(());
        }
        self.buffer_offset = self.reader.seek(SeekFrom::Start(offset))?;
        self.buffer.clear();
        self.consumed = 0;
        Ok(())
    }
}
