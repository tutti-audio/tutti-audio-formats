//! Reading of a file in memory.

use crate::io::{self, Cursor, Read, Seek, SeekFrom};

/// Reads a file from bytes in memory.
///
/// This is the only reader for a [`Decoder`](crate::Decoder) without the `std` feature. With the
/// feature it implements [`Read`] and [`Seek`], so that code for
/// builds without `std` also works in the others.
///
/// # Examples
///
/// ```no_run
/// use tutti_vorbis::{Decoder, SliceReader};
///
/// # let file: &[u8] = &[];
/// let decoder = Decoder::new(SliceReader::new(file))?;
/// println!("{:?}", decoder.spec());
/// # Ok::<(), tutti_vorbis::DecodeError>(())
/// ```
///
/// [`Read`]: https://doc.rust-lang.org/std/io/trait.Read.html
/// [`Seek`]: https://doc.rust-lang.org/std/io/trait.Seek.html
#[derive(Clone, Debug)]
pub struct SliceReader<'a>(Cursor<&'a [u8]>);

impl<'a> SliceReader<'a> {
    /// Creates a reader at the start of `file`.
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
