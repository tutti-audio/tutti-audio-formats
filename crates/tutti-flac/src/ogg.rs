//! The pages of an Ogg file with FLAC streams (RFC 3533, section 6, and RFC 9639, section 10.1).

use alloc::vec::Vec;

use crate::DecodeError;
use crate::byte_reader::ByteReader;
use tutti_audio_file::io::{self, Read, Seek};
use tutti_audio_file::ogg::{MAX_PAGE_LEN, PAGE_START_LEN, Page, PageError};

/// The bytes at the start of a stream, before those that a file without a container starts with.
///
/// They have the version of the mapping and the number of packets with metadata.
const MAPPING_HEADER_LEN: usize = 9;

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
    /// Reads all pages of the stream at the position of `reader`, which reads the bytes of the
    /// file.
    ///
    /// Returns an error if the first page is not that of a supported FLAC stream.
    pub(crate) fn read<R: Read + Seek>(reader: &mut ByteReader<R>) -> Result<Self, DecodeError> {
        let offset = reader.offset();
        let bytes = reader.fill(MAX_PAGE_LEN)?;
        let first = match Page::parse(bytes, offset) {
            Ok(page) => page,
            Err(PageError::Incomplete) => {
                return Err(DecodeError::InvalidData("the first Ogg page is incomplete"));
            }
            Err(PageError::Invalid(reason)) => return Err(DecodeError::InvalidData(reason)),
        };
        let contents = &bytes[first.header_len()..first.len];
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
        if !first.is_first {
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
                if find_page(reader, Page::is_start)?.is_some() {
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
        // Whether the last packet continues in the next page.
        let mut is_packet_incomplete = previous.segments.last() == Some(&255);
        while !previous.is_last {
            let offset = reader.offset();
            let bytes = reader.fill(MAX_PAGE_LEN)?;
            let page = match Page::parse(bytes, offset) {
                _ if bytes.is_empty() => return Ok(Err(StreamError::Missing)),
                Ok(page) => page,
                Err(PageError::Incomplete) => return Ok(Err(StreamError::Missing)),
                Err(PageError::Invalid(reason)) => return Ok(Err(StreamError::Invalid(reason))),
            };
            if page.is_first || page.serial != previous.serial {
                // Streams that alternate have their first pages before all others (RFC 3533, section
                // 4). Otherwise, the end of this stream is missing.
                return Ok(Err(if page.is_first && !previous.is_first {
                    StreamError::Missing
                } else {
                    StreamError::SeveralStreams
                }));
            }
            if page.sequence != previous.sequence.wrapping_add(1) {
                return Ok(Err(StreamError::Invalid("an Ogg page is missing")));
            }
            if page.is_continued != is_packet_incomplete {
                return Ok(Err(StreamError::Invalid(
                    "a part of an Ogg packet is missing",
                )));
            }
            self.push(reader, &page, 0);
            // A page without segments has no part of a packet.
            if let Some(&segment) = page.segments.last() {
                is_packet_incomplete = segment == 255;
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
        let start = page.header_len() + skipped_len;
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

    /// Returns the position in the file of the contents at `position`, and the number of
    /// consecutive bytes from there. Returns `None` at the end.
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
    let offset = reader.offset();
    Ok(match Page::parse(reader.fill(MAX_PAGE_LEN)?, offset) {
        Ok(page) if page.is_first => Ok(()),
        Ok(_) => Err(StreamError::SeveralStreams),
        Err(PageError::Incomplete) => Err(StreamError::Invalid("an Ogg page is incomplete")),
        Err(PageError::Invalid(reason)) => Err(StreamError::Invalid(reason)),
    })
}

/// Moves `reader` past the page at its position, which must be valid.
pub(crate) fn skip_page<R: Read + Seek>(reader: &mut ByteReader<R>) -> io::Result<()> {
    // The file can have changed.
    let offset = reader.offset();
    let len = Page::parse(reader.fill(MAX_PAGE_LEN)?, offset).map_or(0, |page| page.len);
    reader.consume(len);
    Ok(())
}

/// Returns the position of the next stream, whose first page is valid.
///
/// The position of the reader is unspecified afterwards.
pub(crate) fn find_stream<R: Read + Seek>(reader: &mut ByteReader<R>) -> io::Result<Option<u64>> {
    while let Some(offset) = find_page(reader, Page::is_stream_start)? {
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
            let position = find_page(&mut reader, Page::is_stream_start).unwrap();
            assert_eq!(position, Some(offset as u64));
        }
    }
}
