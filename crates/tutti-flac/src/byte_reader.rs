//! Buffered reading of a file.

use alloc::vec::Vec;

use crate::io::{self, Read, Seek, SeekFrom};

/// The minimum number of bytes to read at a time.
const READ_LEN: usize = 1 << 15;

/// The maximum number of unused bytes of the buffer to keep, which is more than reading frames needs.
const MAX_UNUSED_LEN: usize = 4 * READ_LEN;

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

    /// Releases the memory that is not needed for the bytes after the position, if there is much.
    pub(crate) fn release_consumed(&mut self) {
        let unused = self.buffer.capacity() - self.buffer.len();
        if self.consumed > READ_LEN || unused > MAX_UNUSED_LEN {
            self.buffer.drain(..self.consumed);
            self.buffer.shrink_to_fit();
            self.buffer_offset += self.consumed as u64;
            self.consumed = 0;
        }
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

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::SliceReader;

    #[test]
    fn release_consumed() {
        let file: Vec<u8> = (0..300_000u32).map(|index| (index % 251) as u8).collect();
        let mut reader = ByteReader::new(SliceReader::new(&file)).unwrap();
        reader.fill(200_000).unwrap();
        reader.consume(199_990);
        reader.release_consumed();
        assert!(reader.buffer.capacity() < 200_000);
        assert_eq!(reader.offset(), 199_990);
        assert_eq!(reader.fill(100).unwrap()[..100], file[199_990..200_090]);
        reader.seek(5).unwrap();
        assert_eq!(reader.fill(100).unwrap()[..100], file[5..105]);

        // Seeking removes the bytes from the buffer, but keeps its memory.
        reader.fill(200_000).unwrap();
        reader.seek(299_000).unwrap();
        reader.release_consumed();
        assert!(reader.buffer.capacity() < 200_000);
        assert_eq!(reader.fill(100).unwrap()[..100], file[299_000..299_100]);
    }
}
