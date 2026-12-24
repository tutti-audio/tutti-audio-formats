//! Parsing of Ogg pages (RFC 3533, section 6).

use crate::checksum::crc32;
use alloc::vec::Vec;

/// The bytes at the start of every page.
pub(crate) const CAPTURE_PATTERN: &[u8; 4] = b"OggS";
/// The size of a header without its segment table.
const FIXED_HEADER_LEN: usize = 27;
/// The maximum size of a page in bytes.
pub(crate) const MAX_PAGE_LEN: usize = FIXED_HEADER_LEN + 255 + 255 * 255;

/// The number of bytes that tell a page from other data.
pub(crate) const PAGE_START_LEN: usize = 6;

pub(crate) const CONTINUED: u8 = 0x01;
pub(crate) const FIRST_PAGE: u8 = 0x02;
pub(crate) const LAST_PAGE: u8 = 0x04;

/// The properties of a page with a valid checksum.
#[derive(Clone, Debug)]
pub(crate) struct Page {
    /// The position in the file in bytes.
    pub(crate) offset: u64,
    /// The size in bytes, including the header.
    pub(crate) len: usize,
    /// Whether the page starts with the rest of a packet from the previous page.
    pub(crate) is_continued: bool,
    /// Whether this is the first page of a stream.
    pub(crate) is_first: bool,
    /// Whether this is the last page of a stream.
    pub(crate) is_last: bool,
    /// The position after the last sample of the last packet that ends in the page, or `None` if
    /// no packet does.
    pub(crate) end: Option<i64>,
    /// The number that identifies the stream.
    pub(crate) serial: u32,
    /// The number of the page in the stream.
    pub(crate) sequence: u32,
    /// The size of each segment. A packet ends with the first segment of less than 255 bytes.
    pub(crate) segments: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageError {
    /// More bytes are needed.
    Incomplete,
    /// The bytes are not a valid page.
    Invalid(&'static str),
}

impl Page {
    /// Parses the page at the start of `bytes`, which are at `offset` in the file.
    pub(crate) fn parse(bytes: &[u8], offset: u64) -> Result<Self, PageError> {
        let pattern_len = bytes.len().min(CAPTURE_PATTERN.len());
        if bytes[..pattern_len] != CAPTURE_PATTERN[..pattern_len] {
            return Err(PageError::Invalid("a page is missing or damaged"));
        }
        let header = bytes
            .first_chunk::<FIXED_HEADER_LEN>()
            .ok_or(PageError::Incomplete)?;
        let (version, flags) = (header[4], header[5]);
        let end = i64::from_le_bytes(
            *header[6..]
                .first_chunk()
                .expect("the header is longer than this"),
        );
        let read_u32 = |start: usize| {
            u32::from_le_bytes([
                header[start],
                header[start + 1],
                header[start + 2],
                header[start + 3],
            ])
        };
        let header_len = FIXED_HEADER_LEN + usize::from(header[26]);
        let segments = bytes
            .get(FIXED_HEADER_LEN..header_len)
            .ok_or(PageError::Incomplete)?;
        let len = header_len + segments.iter().copied().map(usize::from).sum::<usize>();
        let page = bytes.get(..len).ok_or(PageError::Incomplete)?;

        // The checksum is calculated with zeros in its place.
        let checksum = crc32(crc32(crc32(0, &page[..22]), &[0; 4]), &page[26..]);
        if checksum != read_u32(22) {
            return Err(PageError::Invalid("the checksum of a page does not match"));
        }
        if version != 0 {
            return Err(PageError::Invalid("a page has an unknown version"));
        }
        let ends_packet = segments.iter().any(|&segment| segment < 255);
        Ok(Self {
            offset,
            len,
            is_continued: flags & CONTINUED != 0,
            is_first: flags & FIRST_PAGE != 0,
            is_last: flags & LAST_PAGE != 0,
            end: Some(end).filter(|&end| ends_packet && end != -1),
            serial: read_u32(14),
            sequence: read_u32(18),
            segments: segments.to_vec(),
        })
    }

    /// Returns whether `bytes` are probably the start of a page.
    pub(crate) fn is_start(bytes: &[u8]) -> bool {
        matches!(bytes, [b'O', b'g', b'g', b'S', 0, 0..8, ..])
    }

    /// Returns whether `bytes` are probably the start of the first page of a stream.
    pub(crate) fn is_stream_start(bytes: &[u8]) -> bool {
        Self::is_start(bytes) && bytes[5] & FIRST_PAGE != 0
    }

    /// Returns the number of packets that end in the page.
    pub(crate) fn packet_count(&self) -> usize {
        self.segments
            .iter()
            .filter(|&&segment| segment < 255)
            .count()
    }

    /// Returns the size of the header in bytes.
    pub(crate) fn header_len(&self) -> usize {
        FIXED_HEADER_LEN + self.segments.len()
    }
}
