//! The parts of `std::io` that the decoder uses, for builds without `std`.
//!
//! `alloc::io` can replace this module once it is stable.

use alloc::vec::Vec;

/// The number of bytes to read at a time when the size is not known.
const READ_LEN: usize = 1 << 15;

/// An error that cannot occur, because reading from memory cannot fail.
#[derive(Debug)]
pub enum Error {}

pub(crate) type Result<T> = core::result::Result<T, Error>;

/// A position in a file.
#[derive(Debug)]
pub enum SeekFrom {
    Start(u64),
    End(i64),
}

pub trait Read {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize>;

    fn by_ref(&mut self) -> &mut Self {
        self
    }

    fn take(self, limit: u64) -> Take<Self>
    where
        Self: Sized,
    {
        Take {
            reader: self,
            limit,
        }
    }
}

impl<R: Read> Read for &mut R {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        (**self).read(buffer)
    }
}

pub trait Seek {
    fn seek(&mut self, position: SeekFrom) -> Result<u64>;

    fn rewind(&mut self) -> Result<()> {
        self.seek(SeekFrom::Start(0))?;
        Ok(())
    }
}

/// A reader of up to `limit` bytes.
#[derive(Debug)]
pub struct Take<R> {
    reader: R,
    limit: u64,
}

impl<R: Read> Take<R> {
    /// Appends all bytes to `buffer`.
    pub(crate) fn read_to_end(mut self, buffer: &mut Vec<u8>) -> Result<usize> {
        let start = buffer.len();
        loop {
            let len = buffer.len();
            // The limit can be much larger than the file.
            let missing = usize::try_from(self.limit).unwrap_or(usize::MAX);
            buffer.resize(len + missing.min(READ_LEN), 0);
            let count = self.reader.read(&mut buffer[len..])?;
            buffer.truncate(len + count);
            self.limit -= count as u64;
            if count == 0 {
                return Ok(len - start);
            }
        }
    }
}

/// A reader of bytes in memory.
#[derive(Clone, Debug)]
pub(crate) struct Cursor<T> {
    bytes: T,
    position: u64,
}

impl<T> Cursor<T> {
    pub(crate) fn new(bytes: T) -> Self {
        Self { bytes, position: 0 }
    }
}

impl<T: AsRef<[u8]>> Read for Cursor<T> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let start = usize::try_from(self.position).unwrap_or(usize::MAX);
        let rest = self.bytes.as_ref().get(start..).unwrap_or_default();
        let len = rest.len().min(buffer.len());
        buffer[..len].copy_from_slice(&rest[..len]);
        self.position += len as u64;
        Ok(len)
    }
}

impl<T: AsRef<[u8]>> Seek for Cursor<T> {
    fn seek(&mut self, position: SeekFrom) -> Result<u64> {
        let len = self.bytes.as_ref().len() as u64;
        self.position = match position {
            SeekFrom::Start(position) => position,
            SeekFrom::End(offset) => len.saturating_add_signed(offset),
        };
        Ok(self.position)
    }
}
