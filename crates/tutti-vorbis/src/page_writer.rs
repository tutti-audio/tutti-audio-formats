//! Writing of Ogg pages (RFC 3533, section 6).

use alloc::vec::Vec;

use crate::checksum::crc32;
use crate::page::{CAPTURE_PATTERN, CONTINUED, FIRST_PAGE, LAST_PAGE};

/// The size of the header of a page without the lengths of the segments.
const HEADER_LEN: usize = 27;
/// The size of the contents after which a page ends.
const PAGE_LEN: usize = 4096;
/// The maximum number of segments in a page.
const MAX_SEGMENTS: usize = 255;
/// The position of a page in which no packet ends.
const NO_POSITION: u64 = u64::MAX;

/// Divides the packets of a stream into pages.
#[derive(Debug)]
pub(crate) struct PageWriter {
    /// The complete pages.
    pages: Vec<u8>,
    serial: u32,
    sequence: u32,
    is_continued: bool,
    /// The position after the last packet that ends in the page.
    position: u64,
    segments: Vec<u8>,
    contents: Vec<u8>,
}

impl PageWriter {
    /// Creates a writer for the stream that `serial` identifies.
    pub(crate) fn new(serial: u32) -> Self {
        Self {
            pages: Vec::new(),
            serial,
            sequence: 0,
            is_continued: false,
            position: NO_POSITION,
            segments: Vec::new(),
            contents: Vec::new(),
        }
    }

    /// Writes a packet that ends at `position`, in frames. Returns whether the previous page ended.
    pub(crate) fn write_packet(&mut self, packet: &[u8], position: u64) -> bool {
        let sequence = self.sequence;
        if self.contents.len() >= PAGE_LEN {
            self.end_page(false);
        }
        // A packet ends with a segment of less than 255 bytes, which can be empty.
        for index in 0..=packet.len() / 255 {
            if self.segments.len() == MAX_SEGMENTS {
                self.end_page(false);
                self.is_continued = index > 0;
            }
            let segment = &packet[index * 255..packet.len().min((index + 1) * 255)];
            self.segments.push(segment.len() as u8);
            self.contents.extend_from_slice(segment);
        }
        self.position = position;
        self.sequence > sequence
    }

    /// Writes the page, so that the next packet starts a new one.
    pub(crate) fn end_page(&mut self, is_last: bool) {
        let mut flags = 0;
        for (flag, is_set) in [
            (CONTINUED, self.is_continued),
            (FIRST_PAGE, self.sequence == 0),
            (LAST_PAGE, is_last),
        ] {
            flags |= if is_set { flag } else { 0 };
        }
        let start = self.pages.len();
        self.pages.extend_from_slice(CAPTURE_PATTERN);
        self.pages.extend_from_slice(&[0, flags]);
        self.pages.extend_from_slice(&self.position.to_le_bytes());
        self.pages.extend_from_slice(&self.serial.to_le_bytes());
        self.pages.extend_from_slice(&self.sequence.to_le_bytes());
        self.pages.extend_from_slice(&[0; 4]);
        self.pages.push(self.segments.len() as u8);
        self.pages.extend_from_slice(&self.segments);
        self.pages.extend_from_slice(&self.contents);
        let checksum = crc32(0, &self.pages[start..]);
        self.pages[start + 22..start + 26].copy_from_slice(&checksum.to_le_bytes());

        self.sequence += 1;
        self.is_continued = false;
        self.position = NO_POSITION;
        self.segments.clear();
        self.contents.clear();
    }

    /// Returns the size of the pages that were not taken, including the one that is not complete.
    pub(crate) fn len(&self) -> usize {
        self.pages.len() + HEADER_LEN + self.segments.len() + self.contents.len()
    }

    /// Moves the complete pages to `buf`.
    pub(crate) fn take_pages(&mut self, buf: &mut Vec<u8>) {
        buf.append(&mut self.pages);
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    #[test]
    fn len_includes_the_last_page() {
        for packet_len in [0, 100, 255, 5000, 70_000] {
            let mut pages = PageWriter::new(1);
            pages.write_packet(&[1; 10], 0);
            pages.write_packet(&vec![2; packet_len], 5);
            let len = pages.len();
            pages.end_page(true);
            let mut file = Vec::new();
            pages.take_pages(&mut file);
            assert_eq!(file.len(), len);
        }
    }
}
