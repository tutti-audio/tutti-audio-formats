//! The pages of an Ogg file with FLAC streams (RFC 3533, section 6, and RFC 9639, section 10.1).

use alloc::vec::Vec;

use crate::DecodeError;
use crate::byte_reader::ByteReader;
use crate::checksum::crc32;
use crate::io::{self, Read, Seek};

/// The bytes at the start of every page.
pub(crate) const CAPTURE_PATTERN: &[u8; 4] = b"OggS";
/// The size of a page header without its segment table.
const FIXED_HEADER_LEN: usize = 27;
/// The maximum size of a page in bytes.
const MAX_PAGE_LEN: usize = FIXED_HEADER_LEN + 255 + 255 * 255;
/// The number of bytes that tell a page from other data.
const PAGE_START_LEN: usize = 6;

const CONTINUED: u8 = 0x01;
const FIRST_PAGE: u8 = 0x02;
const LAST_PAGE: u8 = 0x04;

/// The bytes at the start of a stream, before those that a file without a container starts with.
///
/// They have the version of the mapping and the number of packets with metadata.
const MAPPING_HEADER_LEN: usize = 9;

/// A page with a valid checksum.
struct Page {
    header_len: usize,
    /// The size in bytes, including the header.
    len: usize,
    flags: u8,
    /// The number that identifies the stream.
    serial: u32,
    /// The number of the page in the stream.
    sequence: u32,
    /// Whether the last packet continues in the next page.
    has_incomplete_packet: bool,
}

/// The reason why a page cannot be read.
enum PageError {
    /// The bytes end before the page does.
    Incomplete,
    Invalid(&'static str),
}

impl Page {
    /// Parses the page at the start of `bytes`.
    fn parse(bytes: &[u8]) -> Result<Self, PageError> {
        let pattern_len = bytes.len().min(CAPTURE_PATTERN.len());
        if bytes[..pattern_len] != CAPTURE_PATTERN[..pattern_len] {
            return Err(PageError::Invalid("an Ogg page is missing or damaged"));
        }
        let header = bytes
            .first_chunk::<FIXED_HEADER_LEN>()
            .ok_or(PageError::Incomplete)?;
        let header_len = FIXED_HEADER_LEN + usize::from(header[26]);
        let segments = bytes
            .get(FIXED_HEADER_LEN..header_len)
            .ok_or(PageError::Incomplete)?;
        let len = header_len + segments.iter().copied().map(usize::from).sum::<usize>();
        let page = bytes.get(..len).ok_or(PageError::Incomplete)?;

        let read_u32 = |start: usize| {
            u32::from_le_bytes([
                header[start],
                header[start + 1],
                header[start + 2],
                header[start + 3],
            ])
        };
        // The checksum is calculated with zeros in its place.
        if crc32(crc32(crc32(0, &page[..22]), &[0; 4]), &page[26..]) != read_u32(22) {
            return Err(PageError::Invalid(
                "the checksum of an Ogg page does not match",
            ));
        }
        if header[4] != 0 {
            return Err(PageError::Invalid("an Ogg page has an unknown version"));
        }
        Ok(Self {
            header_len,
            len,
            flags: header[5],
            serial: read_u32(14),
            sequence: read_u32(18),
            has_incomplete_packet: segments.last() == Some(&255),
        })
    }

    fn is_first(&self) -> bool {
        self.flags & FIRST_PAGE != 0
    }
}

/// Returns whether `bytes` are probably the start of a page.
fn is_page_start(bytes: &[u8]) -> bool {
    matches!(bytes, [b'O', b'g', b'g', b'S', 0, 0..8, ..])
}

/// Returns whether `bytes` are probably the start of the first page of a stream.
fn is_stream_start(bytes: &[u8]) -> bool {
    is_page_start(bytes) && bytes[5] & FIRST_PAGE != 0
}

/// Contents of the stream that are consecutive in the file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Section {
    /// The position in the stream.
    pub(crate) start: u64,
    /// The position in the file.
    pub(crate) offset: u64,
}

/// The reason why the last page of a stream is not known.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StreamError {
    /// The file or the stream ends before it.
    Missing,
    /// A page before it is not valid.
    Invalid(&'static str),
    /// Pages of other streams are between those of this one.
    SeveralStreams,
}

/// The contents of a stream in an Ogg file.
///
/// The packets contain the signature, the metadata blocks and the frames, in the same order as in a
/// file without a container. Without the pages around them, they are the contents of such a file.
#[derive(Debug)]
pub(crate) struct OggStream {
    /// The contents of the pages, in ascending order.
    sections: Vec<Section>,
    /// The number of bytes in all sections.
    len: u64,
    /// The reason why the stream ends there, if it is not complete.
    pub(crate) error: Option<StreamError>,
    /// The position in the file of the stream that follows.
    pub(crate) next_stream: Option<u64>,
}

impl OggStream {
    /// Reads all pages of the stream at the position of `reader`, which reads the bytes of the file.
    ///
    /// Returns an error if the first page is not that of a supported FLAC stream.
    pub(crate) fn read<R: Read + Seek>(reader: &mut ByteReader<R>) -> Result<Self, DecodeError> {
        let bytes = reader.fill(MAX_PAGE_LEN)?;
        let first = match Page::parse(bytes) {
            Ok(page) => page,
            Err(PageError::Incomplete) => {
                return Err(DecodeError::InvalidData("the first Ogg page is incomplete"));
            }
            Err(PageError::Invalid(reason)) => return Err(DecodeError::InvalidData(reason)),
        };
        let contents = &bytes[first.header_len..first.len];
        if !contents.starts_with(b"\x7FFLAC") {
            return Err(DecodeError::NotFlac);
        }
        let Some(&[major_version, ..]) = contents.get(5..MAPPING_HEADER_LEN) else {
            return Err(DecodeError::InvalidData(
                "the first Ogg packet is incomplete",
            ));
        };
        if major_version != 1 {
            return Err(DecodeError::Unsupported("the version of FLAC in Ogg"));
        }
        if !first.is_first() {
            return Err(DecodeError::InvalidData("the first Ogg page is missing"));
        }

        let mut stream = Self {
            sections: Vec::new(),
            len: 0,
            error: None,
            next_stream: None,
        };
        stream.push(reader, &first, MAPPING_HEADER_LEN);
        stream.error = stream.read_pages(reader, first)?.err();
        match stream.error {
            None => {
                if find_page(reader, is_page_start)?.is_some() {
                    // If this is not the start of a stream, some audio is left out.
                    stream.error = check_stream_start(reader)?.err();
                    stream.next_stream = find_stream(reader)?;
                }
            }
            Some(_) => stream.next_stream = find_stream(reader)?,
        }
        Ok(stream)
    }

    /// Reads the pages after `previous`, and returns the first error in them.
    fn read_pages<R: Read + Seek>(
        &mut self,
        reader: &mut ByteReader<R>,
        mut previous: Page,
    ) -> io::Result<Result<(), StreamError>> {
        while previous.flags & LAST_PAGE == 0 {
            let bytes = reader.fill(MAX_PAGE_LEN)?;
            let mut page = match Page::parse(bytes) {
                _ if bytes.is_empty() => return Ok(Err(StreamError::Missing)),
                Ok(page) => page,
                Err(PageError::Incomplete) => return Ok(Err(StreamError::Missing)),
                Err(PageError::Invalid(reason)) => return Ok(Err(StreamError::Invalid(reason))),
            };
            if page.is_first() || page.serial != previous.serial {
                // Streams that alternate have their first pages before all others (RFC 3533, section
                // 4). Otherwise, the end of this stream is missing.
                return Ok(Err(if page.is_first() && !previous.is_first() {
                    StreamError::Missing
                } else {
                    StreamError::SeveralStreams
                }));
            }
            if page.sequence != previous.sequence.wrapping_add(1) {
                return Ok(Err(StreamError::Invalid("an Ogg page is missing")));
            }
            if (page.flags & CONTINUED != 0) != previous.has_incomplete_packet {
                return Ok(Err(StreamError::Invalid(
                    "a part of an Ogg packet is missing",
                )));
            }
            self.push(reader, &page, 0);
            if page.len == FIXED_HEADER_LEN {
                // The page has no part of a packet.
                page.has_incomplete_packet = previous.has_incomplete_packet;
            }
            previous = page;
        }
        Ok(Ok(()))
    }

    /// Adds the contents of `page` after the first `skipped_len` bytes, and moves `reader` past it.
    fn push<R: Read + Seek>(
        &mut self,
        reader: &mut ByteReader<R>,
        page: &Page,
        skipped_len: usize,
    ) {
        let start = page.header_len + skipped_len;
        self.sections.push(Section {
            start: self.len,
            offset: reader.offset() + start as u64,
        });
        self.len += (page.len - start) as u64;
        reader.consume(page.len);
    }

    /// Returns the size of the contents.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Returns the position in the file of the contents at `position`, and the number of consecutive
    /// bytes from there. Returns `None` at the end.
    pub(crate) fn find(&self, position: u64) -> Option<(u64, u64)> {
        if position >= self.len {
            return None;
        }
        let next = self
            .sections
            .partition_point(|section| section.start <= position);
        let section = self.sections[next - 1];
        let end = self.sections.get(next).map_or(self.len, |next| next.start);
        Some((section.offset + (position - section.start), end - position))
    }
}

/// Returns the reason why no stream starts with the page at the position of `reader`, which must be
/// the start of one.
fn check_stream_start<R: Read + Seek>(
    reader: &mut ByteReader<R>,
) -> io::Result<Result<(), StreamError>> {
    Ok(match Page::parse(reader.fill(MAX_PAGE_LEN)?) {
        Ok(page) if page.is_first() => Ok(()),
        Ok(_) => Err(StreamError::SeveralStreams),
        Err(PageError::Incomplete) => Err(StreamError::Invalid("an Ogg page is incomplete")),
        Err(PageError::Invalid(reason)) => Err(StreamError::Invalid(reason)),
    })
}

/// Moves `reader` past the page at its position, which must be valid.
pub(crate) fn skip_page<R: Read + Seek>(reader: &mut ByteReader<R>) -> io::Result<()> {
    // The file can have changed.
    let len = Page::parse(reader.fill(MAX_PAGE_LEN)?).map_or(0, |page| page.len);
    reader.consume(len);
    Ok(())
}

/// Returns the position of the next stream, whose first page is valid.
///
/// The position of the reader is unspecified afterwards.
pub(crate) fn find_stream<R: Read + Seek>(reader: &mut ByteReader<R>) -> io::Result<Option<u64>> {
    while let Some(offset) = find_page(reader, is_stream_start)? {
        if check_stream_start(reader)?.is_ok() {
            return Ok(Some(offset));
        }
        reader.consume(1);
    }
    Ok(None)
}

/// Returns the position of the next page for whose start `is_wanted` returns `true`.
///
/// The position of the reader is unspecified afterwards.
fn find_page<R: Read + Seek>(
    reader: &mut ByteReader<R>,
    is_wanted: fn(&[u8]) -> bool,
) -> io::Result<Option<u64>> {
    loop {
        let bytes = reader.fill(PAGE_START_LEN)?;
        if bytes.len() < PAGE_START_LEN {
            return Ok(None);
        }
        // The checksum is not necessary to tell a page from other data, such as tags.
        let index = bytes.windows(PAGE_START_LEN).position(is_wanted);
        let len = index.unwrap_or(bytes.len() - (PAGE_START_LEN - 1));
        reader.consume(len);
        if index.is_some() {
            return Ok(Some(reader.offset()));
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;
    use crate::SliceReader;

    /// The start of a page can be in two of the blocks that are read.
    #[test]
    fn find_page_at_any_position() {
        for offset in (0..20).chain(32_750..32_780) {
            let mut file = vec![b'O'; offset];
            file.extend(b"OggS\0\x02");
            let mut reader = ByteReader::new(SliceReader::new(&file)).unwrap();
            let position = find_page(&mut reader, is_stream_start).unwrap();
            assert_eq!(position, Some(offset as u64));
        }
    }
}
