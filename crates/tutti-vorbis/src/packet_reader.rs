//! Reading of the packets in an Ogg stream (RFC 3533, section 4).

use alloc::vec::Vec;

use crate::byte_reader::ByteReader;
use crate::io::{self, Read, Seek};
use crate::page::{MAX_PAGE_LEN, PAGE_START_LEN, Page, PageError};
use crate::stream_index::StreamError;

/// A position between two packets.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PacketPosition {
    /// The position in bytes of the page in which the previous packet ends.
    pub(crate) page_offset: u64,
    /// The number of packets that end in the page before this position.
    pub(crate) packets: usize,
}

/// The properties of a packet.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Packet {
    /// Whether the packet is the last one that ends in its page.
    pub(crate) is_last_in_page: bool,
    /// Whether the packet ends in the last page.
    pub(crate) is_last_page: bool,
    /// The position after the last sample of the last packet in the page, if it is stated.
    pub(crate) page_end: Option<i64>,
}

/// Reads the packets of a file that contains one stream.
#[derive(Debug)]
pub(crate) struct PacketReader<R> {
    reader: ByteReader<R>,
    /// The number that identifies the stream, after the first page was read.
    serial: Option<u32>,
    page: Option<Page>,
    /// The contents of the page.
    page_data: Vec<u8>,
    /// The number of bytes and segments of the page that were read.
    page_position: (usize, usize),
    /// The number of packets that were read or skipped in the page.
    packets_read: usize,
    /// The number of packets to skip in the page.
    packets_to_skip: usize,
    /// The contents of the current packet, or of the part in the previous pages.
    packet: Vec<u8>,
    is_packet_complete: bool,
}

impl<R: Read + Seek> PacketReader<R> {
    /// Creates a reader at the start of the file.
    pub(crate) fn new(reader: R) -> io::Result<Self> {
        Ok(Self {
            reader: ByteReader::new(reader)?,
            serial: None,
            page: None,
            page_data: Vec::new(),
            page_position: (0, 0),
            packets_read: 0,
            packets_to_skip: 0,
            packet: Vec::new(),
            is_packet_complete: true,
        })
    }

    /// Creates a reader at the start of the same stream in `reader`.
    pub(crate) fn with_reader<S: Read + Seek>(&self, reader: S) -> io::Result<PacketReader<S>> {
        Ok(PacketReader {
            serial: self.serial,
            ..PacketReader::new(reader)?
        })
    }

    /// Returns the size of the file.
    pub(crate) fn len(&self) -> u64 {
        self.reader.len()
    }

    /// Returns the contents of the last packet.
    pub(crate) fn packet(&self) -> &[u8] {
        &self.packet
    }

    /// Returns the position after the last packet.
    pub(crate) fn position(&self) -> PacketPosition {
        PacketPosition {
            page_offset: self.page.as_ref().map_or(0, |page| page.offset),
            packets: self.packets_read,
        }
    }

    /// Moves the reader to `position`.
    pub(crate) fn seek(&mut self, position: PacketPosition) -> io::Result<()> {
        self.page = None;
        self.packets_to_skip = position.packets;
        self.packet.clear();
        self.is_packet_complete = true;
        self.reader.seek(position.page_offset)
    }

    /// Reads the next packet, or returns `None` at the end of the stream.
    ///
    /// After an error, the same data is read again.
    pub(crate) fn next_packet(&mut self) -> Result<Option<Packet>, ReadError> {
        if self.is_packet_complete {
            self.packet.clear();
        }
        loop {
            let Some(page) = self
                .page
                .as_ref()
                .filter(|page| self.page_position.1 < page.segments.len())
            else {
                if self.page.as_ref().is_some_and(|page| page.is_last) {
                    return if self.is_packet_complete {
                        Ok(None)
                    } else {
                        Err(StreamError::Invalid("the last packet is incomplete").into())
                    };
                }
                self.read_page()?;
                continue;
            };
            let (start, first_segment) = self.page_position;
            let segments = &page.segments[first_segment..];
            let last_segment = segments.iter().position(|&segment| segment < 255);
            let segment_count = last_segment.map_or(segments.len(), |index| index + 1);
            let len = segments[..segment_count]
                .iter()
                .copied()
                .map(usize::from)
                .sum::<usize>();
            self.packet
                .extend_from_slice(&self.page_data[start..start + len]);
            self.page_position = (start + len, first_segment + segment_count);
            self.is_packet_complete = last_segment.is_some();
            if !self.is_packet_complete {
                continue;
            }
            self.packets_read += 1;
            if self.packets_read <= self.packets_to_skip {
                self.packet.clear();
                continue;
            }
            return Ok(Some(Packet {
                is_last_in_page: self.packets_read == page.packet_count(),
                is_last_page: page.is_last,
                page_end: page.end,
            }));
        }
    }

    /// Reads the next page of the stream.
    fn read_page(&mut self) -> Result<(), ReadError> {
        let offset = self.reader.offset();
        let bytes = self.reader.fill(MAX_PAGE_LEN)?;
        if bytes.is_empty() {
            return Err(StreamError::UnexpectedEnd.into());
        }
        let page = Page::parse(bytes, offset).map_err(|error| match error {
            PageError::Incomplete => StreamError::UnexpectedEnd,
            PageError::Invalid(reason) => StreamError::Invalid(reason),
        })?;
        let is_only_stream = match self.serial {
            Some(serial) => page.serial == serial && (!page.is_first || offset == 0),
            None => page.is_first,
        };
        if !is_only_stream {
            return Err(StreamError::SeveralStreams.into());
        }
        // After a seek, the page can start with the rest of a packet to skip.
        if let Some(previous) = &self.page {
            if page.sequence != previous.sequence.wrapping_add(1) {
                return Err(StreamError::Invalid("a page is missing").into());
            }
            if page.is_continued == self.is_packet_complete {
                return Err(StreamError::Invalid("a part of a packet is missing").into());
            }
        }
        self.page_data.clear();
        self.page_data
            .extend_from_slice(&bytes[page.header_len()..page.len]);
        self.reader.consume(page.len);
        if self.page.is_some() {
            self.packets_to_skip = 0;
        }
        self.serial = Some(page.serial);
        self.page = Some(page);
        self.page_position = (0, 0);
        self.packets_read = 0;
        Ok(())
    }

    /// Returns whether another page follows the last one of the stream.
    ///
    /// The position of the reader is unspecified afterwards.
    pub(crate) fn has_other_page(&mut self) -> io::Result<bool> {
        loop {
            let bytes = self.reader.fill(PAGE_START_LEN)?;
            if bytes.len() < PAGE_START_LEN {
                return Ok(false);
            }
            // The checksum is not necessary to tell a page from other data, such as tags.
            if bytes.windows(PAGE_START_LEN).any(Page::is_start) {
                return Ok(true);
            }
            let len = bytes.len() - (PAGE_START_LEN - 1);
            self.reader.consume(len);
        }
    }
}

/// An error returned when a packet cannot be read.
#[derive(Debug)]
pub(crate) enum ReadError {
    Io(io::Error),
    Stream(StreamError),
}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<StreamError> for ReadError {
    fn from(error: StreamError) -> Self {
        Self::Stream(error)
    }
}
