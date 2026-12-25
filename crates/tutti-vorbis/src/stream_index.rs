//! The positions of the packets in a file.

use alloc::vec::Vec;

use crate::packet_decoder::PacketDecoder;
use crate::packet_reader::{PacketPosition, PacketReader, ReadError};
use tutti_audio_file::io::{self, Read, Seek};
use tutti_audio_file::ogg::Page;

/// The audio packets of a stream, whose positions were checked.
///
/// The positions of samples are relative to the center of the first block, which is where the
/// first samples are that a decoder returns.
#[derive(Debug)]
pub(crate) struct StreamIndex {
    /// The number of samples to remove at the start.
    pub(crate) start: u64,
    /// The number of samples that can be decoded, including the ones to remove at the start.
    pub(crate) end: u64,
    /// The reason why the stream ends there, if it is not complete.
    pub(crate) error: Option<StreamError>,
    /// The position in the file of the stream that follows.
    pub(crate) next_stream: Option<u64>,
    /// The first audio packet that starts in each page, in ascending order.
    entries: Vec<Entry>,
}

/// A packet from which decoding can start.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub(crate) packet: PacketPosition,
    /// The position of the samples that the next packet returns.
    pub(crate) end: u64,
}

/// The reason why a stream is not complete.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StreamError {
    Invalid(&'static str),
    SeveralStreams,
    UnexpectedEnd,
}

impl StreamIndex {
    /// Reads all packets from the position of `reader`, which is after the headers.
    pub(crate) fn new<R: Read + Seek>(
        reader: &mut PacketReader<R>,
        decoder: &PacketDecoder,
    ) -> io::Result<Self> {
        let mut index = Self {
            start: 0,
            end: 0,
            error: None,
            next_stream: None,
            entries: Vec::new(),
        };
        index.error = index.read_packets(reader, decoder)?.err();
        match index.error {
            None => {
                if reader.find_page(Page::is_start)?.is_some() {
                    // If this is not the start of a stream, some audio is left out.
                    index.error = reader.check_stream_start()?.err();
                    index.next_stream = reader.find_stream()?;
                }
            }
            Some(_) => index.next_stream = reader.find_stream()?,
        }
        Ok(index)
    }

    /// Reads all packets, and returns the first error in them.
    fn read_packets<R: Read + Seek>(
        &mut self,
        reader: &mut PacketReader<R>,
        decoder: &PacketDecoder,
    ) -> io::Result<Result<(), StreamError>> {
        const WRONG_POSITION: StreamError = StreamError::Invalid("a page has the wrong position");
        /// Returns from this function if there is an error in the file.
        macro_rules! check {
            ($result:expr) => {
                match $result {
                    Ok(value) => value,
                    Err(error) => return Ok(Err(error)),
                }
            };
        }

        // The position in the file of the first sample, once a page has stated its position.
        let mut stream_start: Option<i128> = None;
        // The position that the previous page stated.
        let mut page_start = 0;
        let mut previous_len = None;
        loop {
            let position = reader.position();
            let packet = match reader.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => break,
                Err(ReadError::Io(error)) => return Err(error),
                Err(ReadError::Stream(error)) => return Ok(Err(error)),
            };
            let block_len = check!(
                decoder
                    .block_len(reader.packet())
                    .map_err(StreamError::Invalid)
            );
            let mut end = self.end;
            if let Some(len) = block_len {
                end += previous_len.map_or(0, |previous_len| (previous_len + len) as u64 / 4);
                previous_len = Some(len);
            }
            let stated = packet.page_end.filter(|_| packet.is_last_in_page);
            if packet.is_last_in_page && packet.is_last_page && stated.is_none() {
                return Ok(Err(StreamError::Invalid("the last page has no position")));
            }
            // Old encoders omit the position of some pages. The next one confirms their samples.
            if let Some(stated) = stated {
                let stated = i128::from(stated);
                let is_first = stream_start.is_none();
                let start = *stream_start.get_or_insert_with(|| {
                    let start = stated - i128::from(end);
                    // The last page states the samples to remove at the end, not at the start.
                    if packet.is_last_page {
                        start.max(0)
                    } else {
                        start
                    }
                });
                if is_first {
                    self.start = u64::try_from(-start).unwrap_or(0);
                }
                let stated = check!(u64::try_from(stated - start).map_err(|_| WRONG_POSITION));
                let is_valid = if packet.is_last_page {
                    (page_start..=end).contains(&stated)
                } else {
                    stated == end
                };
                if !is_valid {
                    return Ok(Err(WRONG_POSITION));
                }
                (page_start, end) = (stated, stated);
            }
            self.end = end;
            let is_new_page = self
                .entries
                .last()
                .is_none_or(|entry| entry.packet.page_offset != position.page_offset);
            if block_len.is_some() && is_new_page {
                self.entries.push(Entry {
                    packet: position,
                    end,
                });
            }
        }
        Ok(Ok(()))
    }

    /// Returns the last packet from which the sample at `position` can be decoded, or `None` if
    /// there are no samples.
    pub(crate) fn find(&self, position: u64) -> Option<Entry> {
        let count = self.entries.partition_point(|entry| entry.end <= position);
        self.entries.get(count.checked_sub(1)?).copied()
    }
}
