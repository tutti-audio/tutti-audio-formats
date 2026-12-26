//! Buffered reading of a file.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::ogg::OggStream;
use tutti_audio_file::io::{self, Read, Seek, SeekFrom};

/// The minimum number of bytes to read at a time.
const READ_LEN: usize = 1 << 15;

/// The maximum number of unused bytes of the buffer to keep, which is more than reading frames
/// needs.
const MAX_UNUSED_LEN: usize = 4 * READ_LEN;

/// A reader of a file, or of the contents of a stream in an Ogg file, whose buffer can hold any
/// number of consecutive bytes.
#[derive(Debug)]
pub(crate) struct ByteReader<R> {
    /// The reader of the file.
    reader: R,
    /// Whether `reader` is at the end of `buffer`. It is not after an error, or at the end of a
    /// page.
    is_reader_at_end: bool,
    /// The size of the file.
    file_len: u64,
    /// The stream to read, or `None` to read the file.
    stream: Option<Arc<OggStream>>,
    buffer: Vec<u8>,
    /// The position of `buffer` in the file or in the stream.
    buffer_offset: u64,
    /// The number of bytes in `buffer` that were consumed.
    consumed: usize,
}

impl<R: Read + Seek> ByteReader<R> {
    /// Creates a reader at the start of the file.
    pub(crate) fn new(mut reader: R) -> io::Result<Self> {
        let file_len = reader.seek(SeekFrom::End(0))?;
        reader.rewind()?;
        Ok(Self {
            reader,
            is_reader_at_end: true,
            file_len,
            stream: None,
            buffer: Vec::new(),
            buffer_offset: 0,
            consumed: 0,
        })
    }

    /// Returns the size of the file.
    pub(crate) fn file_len(&self) -> u64 {
        self.file_len
    }

    /// Returns the size of the file, or of the contents of the stream.
    pub(crate) fn len(&self) -> u64 {
        let stream = self.stream.as_ref();
        stream.map_or(self.file_len, |stream| stream.len())
    }

    /// Returns the stream that is read, or `None` if it is the file.
    pub(crate) fn stream(&self) -> Option<&Arc<OggStream>> {
        self.stream.as_ref()
    }

    /// Selects the stream to read, or the file, and moves to its start.
    pub(crate) fn select_stream(&mut self, stream: Option<Arc<OggStream>>) {
        self.stream = stream;
        self.move_reader(0);
    }

    /// Moves the reader to `offset`, and clears the buffer.
    fn move_reader(&mut self, offset: u64) {
        self.is_reader_at_end = false;
        self.buffer.clear();
        self.buffer_offset = offset;
        self.consumed = 0;
    }

    /// Returns the position in the file or in the stream.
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
            self.read(missing)?;
        }
        Ok(&self.buffer[self.consumed..])
    }

    /// Reads the next `len` bytes into the buffer, or fewer at the end.
    fn read(&mut self, len: usize) -> io::Result<()> {
        let end = self.buffer.len() + len;
        while self.buffer.len() < end {
            let position = self.buffer_offset + self.buffer.len() as u64;
            let (offset, rest) = match &self.stream {
                None => (position, u64::MAX),
                Some(stream) => match stream.find(position) {
                    Some(range) => range,
                    None => break,
                },
            };
            if !self.is_reader_at_end {
                self.reader.seek(SeekFrom::Start(offset))?;
            }
            // After an error, the position of the reader is unknown.
            self.is_reader_at_end = false;
            let limit = rest.min((end - self.buffer.len()) as u64);
            let count = self
                .reader
                .by_ref()
                .take(limit)
                .read_to_end(&mut self.buffer)?;
            self.is_reader_at_end = limit < rest;
            if (count as u64) < limit {
                break;
            }
        }
        Ok(())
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
    pub(crate) fn seek(&mut self, offset: u64) {
        let index = offset
            .checked_sub(self.buffer_offset)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|&index| index <= self.buffer.len());
        if let Some(index) = index {
            self.consumed = index;
            return;
        }
        self.move_reader(offset);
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
        reader.seek(5);
        assert_eq!(reader.fill(100).unwrap()[..100], file[5..105]);

        // Seeking removes the bytes from the buffer, but keeps its memory.
        reader.fill(200_000).unwrap();
        reader.seek(299_000);
        reader.release_consumed();
        assert!(reader.buffer.capacity() < 200_000);
        assert_eq!(reader.fill(100).unwrap()[..100], file[299_000..299_100]);
    }
}
