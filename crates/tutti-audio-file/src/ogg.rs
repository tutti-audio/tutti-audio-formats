//! The pages of Ogg files (RFC 3533, section 6).

use alloc::vec::Vec;

mod checksum;

pub use checksum::crc32;

/// The bytes at the start of every page.
pub const CAPTURE_PATTERN: &[u8; 4] = b"OggS";
/// The size of a header without its segment table.
pub const FIXED_HEADER_LEN: usize = 27;
/// The maximum size of a page in bytes.
pub const MAX_PAGE_LEN: usize = FIXED_HEADER_LEN + 255 + 255 * 255;

/// The number of bytes that tell a page from other data.
pub const PAGE_START_LEN: usize = 6;

/// The flag of a page that starts with the rest of a packet from the previous page.
pub const CONTINUED: u8 = 0x01;
/// The flag of the first page of a stream.
pub const FIRST_PAGE: u8 = 0x02;
/// The flag of the last page of a stream.
pub const LAST_PAGE: u8 = 0x04;

/// The properties of a page with a valid checksum.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Page {
    /// The position in the file in bytes.
    pub offset: u64,
    /// The size in bytes, including the header.
    pub len: usize,
    /// Whether the page starts with the rest of a packet from the previous page.
    pub is_continued: bool,
    /// Whether this is the first page of a stream.
    pub is_first: bool,
    /// Whether this is the last page of a stream.
    pub is_last: bool,
    /// The position after the last sample of the last packet that ends in the page, or `None` if
    /// no packet does.
    pub end: Option<i64>,
    /// The number that identifies the stream.
    pub serial: u32,
    /// The number of the page in the stream.
    pub sequence: u32,
    /// The size of each segment. A packet ends with the first segment of less than 255 bytes.
    pub segments: Vec<u8>,
}

/// The reason why a page cannot be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[expect(clippy::exhaustive_enums, reason = "decoders handle each case")]
pub enum PageError {
    /// The bytes end before the page does.
    #[error("an Ogg page is incomplete")]
    Incomplete,
    /// The bytes are not a valid page, for this reason.
    #[error("{0}")]
    Invalid(&'static str),
}

impl Page {
    /// Parses the page at the start of `bytes`, which are at `offset` in the file.
    ///
    /// # Errors
    ///
    /// Returns [`PageError::Incomplete`] if `bytes` are only the start of a page, and
    /// [`PageError::Invalid`] if they are not a page or its checksum does not match.
    #[expect(clippy::missing_panics_doc, reason = "the header is long enough")]
    pub fn parse(bytes: &[u8], offset: u64) -> Result<Self, PageError> {
        let pattern_len = bytes.len().min(CAPTURE_PATTERN.len());
        if bytes[..pattern_len] != CAPTURE_PATTERN[..pattern_len] {
            return Err(PageError::Invalid("an Ogg page is missing or damaged"));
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
            return Err(PageError::Invalid(
                "the checksum of an Ogg page does not match",
            ));
        }
        if version != 0 {
            return Err(PageError::Invalid("an Ogg page has an unknown version"));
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
    #[must_use]
    pub fn is_start(bytes: &[u8]) -> bool {
        matches!(bytes, [b'O', b'g', b'g', b'S', 0, 0..8, ..])
    }

    /// Returns whether `bytes` are probably the start of the first page of a stream.
    #[must_use]
    pub fn is_stream_start(bytes: &[u8]) -> bool {
        Self::is_start(bytes) && bytes[5] & FIRST_PAGE != 0
    }

    /// Returns the number of packets that end in the page.
    #[must_use]
    pub fn packet_count(&self) -> usize {
        self.segments
            .iter()
            .filter(|&&segment| segment < 255)
            .count()
    }

    /// Returns the size of the header in bytes.
    #[must_use]
    pub fn header_len(&self) -> usize {
        FIXED_HEADER_LEN + self.segments.len()
    }
}
