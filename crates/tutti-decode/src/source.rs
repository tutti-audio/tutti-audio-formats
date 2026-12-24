//! Adapter from a standard reader to a `symphonia` media source.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Mutex, PoisonError};

use symphonia::core::io::MediaSource;

/// The size of the header of a FLAC metadata block, and of the identifier of a FLAC file.
const FLAC_HEADER_LEN: usize = 4;
/// The type of a FLAC metadata block that decoders ignore.
const FLAC_PADDING: u8 = 1;
/// The type of a FLAC metadata block with positions for seeking.
const FLAC_SEEK_TABLE: u8 = 3;

/// A seekable reader and its length.
///
/// The seek table of a FLAC file is replaced with padding. If a table refers to positions after
/// the end of the file, for example because the file is incomplete, an integer overflows in
/// symphonia 0.6.1. Seeking does not require the table.
pub(crate) struct Source<R> {
    /// A media source must be `Sync`, which a mutex provides for any `Send` reader. It is only
    /// accessed through a mutable reference, so it is never locked.
    reader: Mutex<R>,
    len: u64,
    /// The position of the next byte.
    position: u64,
    /// The position of the header of the seek table.
    seek_table: Option<u64>,
}

impl<R: Read + Seek> Source<R> {
    pub(crate) fn new(mut reader: R) -> io::Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        let seek_table = find_flac_seek_table(&mut reader)?;
        reader.rewind()?;
        Ok(Self {
            reader: Mutex::new(reader),
            len,
            position: 0,
            seek_table,
        })
    }
}

impl<R> Source<R> {
    fn reader(&mut self) -> &mut R {
        self.reader
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl<R: Read> Read for Source<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.reader().read(buf)?;
        let seek_table = self
            .seek_table
            .and_then(|seek_table| seek_table.checked_sub(self.position))
            .and_then(|index| buf[..len].get_mut(usize::try_from(index).ok()?));
        if let Some(header) = seek_table {
            // The most significant bit marks the last metadata block.
            *header = *header & 0x80 | FLAC_PADDING;
        }
        self.position += len as u64;
        Ok(len)
    }
}

impl<R: Seek> Seek for Source<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.position = self.reader().seek(position)?;
        Ok(self.position)
    }
}

impl<R: Read + Seek + Send> MediaSource for Source<R> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// Returns the position of the header of the first seek table in a FLAC file.
///
/// Returns `None` if there is no seek table, or if the file has a different format.
fn find_flac_seek_table(reader: &mut (impl Read + Seek)) -> io::Result<Option<u64>> {
    reader.rewind()?;
    let mut position = 0;
    // The file can start with an ID3v2 tag, whose size has 7 bits per byte.
    if let Some([b'I', b'D', b'3', _, _, _, size @ ..]) = read_array::<10>(reader)? {
        position = 10
            + size
                .iter()
                .fold(0, |size, byte| size << 7 | u64::from(byte & 0x7F));
    }
    reader.seek(SeekFrom::Start(position))?;
    if read_array(reader)? != Some(*b"fLaC") {
        return Ok(None);
    }
    position += FLAC_HEADER_LEN as u64;
    while let Some([block_type, len @ ..]) = read_array::<FLAC_HEADER_LEN>(reader)? {
        if block_type & 0x7F == FLAC_SEEK_TABLE {
            return Ok(Some(position));
        }
        if block_type & 0x80 != 0 {
            break;
        }
        let len = len.iter().fold(0, |len, byte| len << 8 | u64::from(*byte));
        position += FLAC_HEADER_LEN as u64 + len;
        reader.seek(SeekFrom::Start(position))?;
    }
    Ok(None)
}

/// Reads the next `N` bytes, or returns `None` if the file ends before that.
fn read_array<const N: usize>(reader: &mut impl Read) -> io::Result<Option<[u8; N]>> {
    let mut bytes = [0; N];
    match reader.read_exact(&mut bytes) {
        Ok(()) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error),
    }
}
