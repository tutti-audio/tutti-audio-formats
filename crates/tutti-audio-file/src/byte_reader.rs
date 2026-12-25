//! Buffered reading of a file.

use alloc::vec::Vec;

use crate::io::{self, Read, Seek, SeekFrom};

/// The minimum number of bytes to read at a time.
const READ_LEN: usize = 1 << 15;

/// A reader whose buffer can hold any number of consecutive bytes.
#[derive(Debug)]
pub struct ByteReader<R> {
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
    ///
    /// # Errors
    ///
    /// Returns an error if the size of the file cannot be read.
    pub fn new(mut reader: R) -> io::Result<Self> {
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
    #[must_use]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Returns whether the file is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the position in the file.
    #[must_use]
    pub fn offset(&self) -> u64 {
        self.buffer_offset + self.consumed as u64
    }

    /// Returns the next bytes without consuming them.
    ///
    /// There are fewer than `len` only at the end of the file, and there can be more.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read.
    pub fn fill(&mut self, len: usize) -> io::Result<&[u8]> {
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

    /// Moves past the next `len` bytes, which [`fill`](Self::fill) must have returned.
    ///
    /// # Panics
    ///
    /// Panics if fewer bytes are in the buffer.
    pub fn consume(&mut self, len: usize) {
        assert!(
            len <= self.buffer.len() - self.consumed,
            "the bytes are not in the buffer"
        );
        self.consumed += len;
    }

    /// Moves to `offset`.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read.
    pub fn seek(&mut self, offset: u64) -> io::Result<()> {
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
