//! Reading of a file in memory.

use crate::io::{self, Cursor, Read, Seek, SeekFrom};

/// Reads a file from bytes in memory.
///
/// This is the only reader if no crate of the build enables the feature `std`. With the feature it
/// implements [`Read`] and [`Seek`] of `std::io`, so that code for builds without `std` also works
/// in the others.
///
/// # Examples
///
/// ```
/// use tutti_audio_file::SliceReader;
/// use tutti_audio_file::io::{Read, Seek, SeekFrom};
///
/// let mut reader = SliceReader::new(b"RIFF");
/// reader.seek(SeekFrom::Start(2))?;
/// let mut bytes = [0; 4];
/// assert_eq!(reader.read(&mut bytes)?, 2);
/// assert_eq!(bytes, *b"FF\0\0");
/// # Ok::<(), tutti_audio_file::io::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct SliceReader<'a>(Cursor<&'a [u8]>);

impl<'a> SliceReader<'a> {
    /// Creates a reader at the start of `file`.
    ///
    /// See [`SliceReader`](Self#examples) for an example.
    #[must_use]
    pub fn new(file: &'a [u8]) -> Self {
        Self(Cursor::new(file))
    }
}

impl Read for SliceReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Seek for SliceReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}
