//! Creates Ogg files with any division into pages.

/// The packets of a stream.
#[derive(Clone)]
pub(crate) struct Stream {
    pub(crate) headers: [Vec<u8>; 3],
    pub(crate) packets: Vec<Vec<u8>>,
}

/// The properties of a file that a test creates.
#[derive(Clone, Copy)]
pub(crate) struct Options {
    /// The maximum number of segments in a page, which are up to 255 bytes long.
    pub(crate) segments_per_page: usize,
    /// The maximum number of packets that end in a page.
    pub(crate) packets_per_page: usize,
    /// The position in the stream of the first sample.
    pub(crate) start: i64,
    /// The number of samples to remove at the end.
    pub(crate) removed_at_end: i64,
    pub(crate) serial: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            segments_per_page: 40,
            packets_per_page: usize::MAX,
            start: 0,
            removed_at_end: 0,
            serial: 7,
        }
    }
}

const CONTINUED: u8 = 1;
const FIRST: u8 = 2;
const LAST: u8 = 4;

pub(crate) fn page(
    flags: u8,
    end: i64,
    serial: u32,
    sequence: u32,
    segments: &[u8],
    data: &[u8],
) -> Vec<u8> {
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend(end.to_le_bytes());
    page.extend(serial.to_le_bytes());
    page.extend(sequence.to_le_bytes());
    page.extend([0; 4]);
    page.push(segments.len() as u8);
    page.extend(segments);
    page.extend(data);
    update_checksum(&mut page);
    page
}

pub(crate) fn update_checksum(page: &mut [u8]) {
    page[22..26].fill(0);
    let checksum = page.iter().fold(0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte) << 24, |crc, _| {
            crc << 1 ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    });
    page[22..26].copy_from_slice(&checksum.to_le_bytes());
}

/// Returns the byte range of each page.
pub(crate) fn page_ranges(file: &[u8]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < file.len() {
        let segments = &file[start + 27..][..usize::from(file[start + 26])];
        let data_len: usize = segments.iter().copied().map(usize::from).sum();
        let end = start + 27 + segments.len() + data_len;
        ranges.push(start..end);
        start = end;
    }
    ranges
}

impl Stream {
    pub(crate) fn from_file(file: &[u8]) -> Self {
        let mut packets = vec![Vec::new()];
        for range in page_ranges(file) {
            let page = &file[range];
            let (segments, mut data) = page[27..].split_at(page[26].into());
            for &segment in segments {
                let (part, rest) = data.split_at(segment.into());
                data = rest;
                packets.last_mut().unwrap().extend(part);
                if segment < 255 {
                    packets.push(Vec::new());
                }
            }
        }
        packets.pop();
        let packets_after_headers = packets.split_off(3);
        Self {
            headers: packets.try_into().unwrap(),
            packets: packets_after_headers,
        }
    }

    /// Repeats the audio packets.
    pub(crate) fn repeat(&mut self, count: usize) {
        let len = self.packets.len() * count;
        self.packets = self.packets.iter().cloned().cycle().take(len).collect();
    }

    /// Returns the size of the block in a packet, for a stream with one mode for each size.
    fn block_len(&self, packet: &[u8]) -> i64 {
        let sizes = self.headers[0][28];
        1 << if packet[0] & 2 == 0 {
            sizes & 15
        } else {
            sizes >> 4
        }
    }

    /// Returns the end of each packet, if the first sample is at position 0.
    pub(crate) fn ends(&self) -> Vec<i64> {
        let mut end = 0;
        let mut previous = None;
        let lens = self.packets.iter().map(|packet| self.block_len(packet));
        lens.map(|len| {
            end += previous.map_or(0, |previous: i64| (previous + len) / 4);
            previous = Some(len);
            end
        })
        .collect()
    }

    pub(crate) fn to_file(&self, options: Options) -> Vec<u8> {
        let Options {
            segments_per_page,
            packets_per_page,
            start,
            removed_at_end,
            serial,
        } = options;
        let mut file = Vec::new();
        let mut sequence = 0;
        // The packets of a group end with a page.
        let mut write_group = |file: &mut Vec<u8>, packets: &[(&[u8], i64)], is_last_group| {
            let mut segments = Vec::new();
            for &(packet, end) in packets {
                segments.extend(
                    packet
                        .as_chunks::<255>()
                        .0
                        .iter()
                        .map(|chunk| (&chunk[..], None)),
                );
                let rest = packet.len() / 255 * 255;
                segments.push((&packet[rest..], Some(end)));
            }
            let mut is_continued = false;
            let mut segments = &segments[..];
            while !segments.is_empty() {
                let ends = segments.iter().enumerate();
                let mut ends = ends.filter(|(_, (_, end))| end.is_some());
                let len = ends
                    .nth(packets_per_page - 1)
                    .map_or(segments.len(), |(index, _)| index + 1)
                    .min(segments_per_page);
                let (page_segments, rest) = segments.split_at(len);
                segments = rest;
                let end = page_segments.iter().rev().find_map(|&(_, end)| end);
                let flags = if is_continued { CONTINUED } else { 0 }
                    | if sequence == 0 { FIRST } else { 0 }
                    | if is_last_group && rest.is_empty() {
                        LAST
                    } else {
                        0
                    };
                is_continued = page_segments.last().unwrap().1.is_none();
                let lens: Vec<_> = page_segments
                    .iter()
                    .map(|(data, _)| data.len() as u8)
                    .collect();
                let data: Vec<_> = page_segments
                    .iter()
                    .flat_map(|(data, _)| *data)
                    .copied()
                    .collect();
                file.extend(page(
                    flags,
                    end.unwrap_or(-1),
                    serial,
                    sequence,
                    &lens,
                    &data,
                ));
                sequence += 1;
            }
        };
        let [identification, comment, setup] = &self.headers;
        write_group(&mut file, &[(identification, 0)], false);
        write_group(
            &mut file,
            &[(comment, 0), (setup, 0)],
            self.packets.is_empty(),
        );
        let mut packets: Vec<_> = self
            .packets
            .iter()
            .zip(self.ends())
            .map(|(packet, end)| (&packet[..], start + end))
            .collect();
        if let Some((_, end)) = packets.last_mut() {
            *end -= removed_at_end;
        }
        write_group(&mut file, &packets, true);
        file
    }
}
