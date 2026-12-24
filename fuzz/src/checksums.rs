//! Repairs checksums, so that a changed file gets past them.

/// Returns the checksum of `bytes` that starts at zero and is not reflected.
fn checksum(bytes: &[u8], width: u32, polynomial: u32) -> u32 {
    let high_bit = 1 << (width - 1);
    let mask = u32::MAX >> (32 - width);
    bytes.iter().fold(0, |mut remainder, &byte| {
        remainder ^= u32::from(byte) << (width - 8);
        for _ in 0..8 {
            let carry = remainder & high_bit != 0;
            remainder = (remainder << 1 ^ if carry { polynomial } else { 0 }) & mask;
        }
        remainder
    })
}

/// Returns the positions of `pattern` in `file`.
fn positions(file: &[u8], pattern: &[u8]) -> Vec<usize> {
    let windows = file.windows(pattern.len()).enumerate();
    windows
        .filter(|(_, window)| *window == pattern)
        .map(|(position, _)| position)
        .collect()
}

/// Returns `file` with correct checksums in all complete Ogg pages (RFC 3533, section 6).
#[must_use]
pub fn repair_ogg(file: &[u8]) -> Vec<u8> {
    let mut file = file.to_vec();
    for start in positions(&file, b"OggS") {
        let page = &mut file[start..];
        let Some(&segment_count) = page.get(26) else {
            continue;
        };
        let header_len = 27 + usize::from(segment_count);
        let Some(segments) = page.get(27..header_len) else {
            continue;
        };
        let len = header_len + segments.iter().copied().map(usize::from).sum::<usize>();
        let Some(page) = page.get_mut(..len) else {
            continue;
        };
        page[22..26].fill(0);
        let checksum = checksum(page, 32, 0x04C1_1DB7);
        page[22..26].copy_from_slice(&checksum.to_le_bytes());
    }
    file
}

/// Returns the size of the FLAC frame header at the start of `bytes` without its checksum.
fn flac_header_len(bytes: &[u8]) -> Option<usize> {
    let &[0xFF, 0xF8 | 0xF9, codes, _, number, ..] = bytes else {
        return None;
    };
    let number_len = match number.leading_ones() {
        0 => 1,
        len @ 2..=7 => len as usize,
        _ => return None,
    };
    let block_size_len = match codes >> 4 {
        6 => 1,
        7 => 2,
        _ => 0,
    };
    let sample_rate_len = match codes & 0xF {
        12 => 1,
        13 | 14 => 2,
        _ => 0,
    };
    let len = 4 + number_len + block_size_len + sample_rate_len;
    (len < bytes.len()).then_some(len)
}

/// Returns whether the numbering of the frames of a FLAC file starts again, such as in two files in a
/// row.
///
/// Seeking then does not have to find the frame that decoding from the start returns. A single frame
/// with a wrong number does not count, because seeking has to ignore it.
pub fn has_repeated_frames(file: &[u8]) -> bool {
    let frames: Vec<(u64, u64)> = (0..file.len())
        .map(|start| &file[start..])
        .filter(|bytes| bytes.starts_with(&[0xFF, 0xF8]) || bytes.starts_with(&[0xFF, 0xF9]))
        .filter_map(|bytes| {
            let len = flac_header_len(bytes)?;
            let is_valid = checksum(&bytes[..len], 8, 0x07) as u8 == bytes[len];
            is_valid.then(|| (number_of(&bytes[4..]), block_size(&bytes[..len])))
        })
        .collect();
    let mut max = None;
    for (index, &(number, block_size)) in frames.iter().enumerate() {
        // The next frame confirms the number. The last one has none.
        let is_confirmed = frames
            .get(index + 1)
            .is_none_or(|&(next, _)| next == number + 1 || next == number + block_size);
        if is_confirmed && max.is_some_and(|max| number <= max) {
            return true;
        }
        if is_confirmed {
            max = Some(number);
        }
    }
    false
}

/// Returns the number of samples per channel that a header states.
fn block_size(header: &[u8]) -> u64 {
    let after_number = 4 + (header[4].leading_ones().max(1) as usize);
    match header[2] >> 4 {
        1 => 192,
        code @ 2..=5 => 576 << (code - 2),
        6 => u64::from(header[after_number]) + 1,
        7 => (u64::from(header[after_number]) << 8 | u64::from(header[after_number + 1])) + 1,
        code @ 8.. => 256 << (code - 8),
        0 => 0,
    }
}

/// Returns the number at the start of `bytes`, in the extended UTF-8 of FLAC.
fn number_of(bytes: &[u8]) -> u64 {
    let len = bytes[0].leading_ones().max(1) as usize;
    let first = u64::from(bytes[0]) & (0x7F >> (len - 1));
    bytes[1..len]
        .iter()
        .fold(first, |number, byte| number << 6 | u64::from(byte & 0x3F))
}

/// Returns `file` with correct checksums in its FLAC frames (RFC 9639, sections 9.1.8 and 9.3).
///
/// Only decoding a frame shows where it ends. A frame starts where the checksum of its header or of
/// the previous frame is correct, so this finds the frames if not both have changed.
#[must_use]
pub fn repair_flac(file: &[u8]) -> Vec<u8> {
    let crc8 = |bytes: &[u8]| checksum(bytes, 8, 0x07) as u8;
    let crc16 = |bytes: &[u8]| (checksum(bytes, 16, 0x8005) as u16).to_be_bytes();
    let mut file = file.to_vec();
    let mut starts: Vec<usize> = Vec::new();
    for start in positions(&file, &[0xFF, 0xF8])
        .into_iter()
        .chain(positions(&file, &[0xFF, 0xF9]))
    {
        let Some(len) = flac_header_len(&file[start..]) else {
            continue;
        };
        let has_correct_checksum = crc8(&file[start..start + len]) == file[start + len];
        let follows_frame = starts.last().is_none_or(|&previous| {
            previous + 2 <= start
                && start - previous <= 1 << 16
                && crc16(&file[previous..start - 2]) == file[start - 2..start]
        });
        if has_correct_checksum || follows_frame {
            starts.push(start);
        }
    }
    starts.sort_unstable();
    for (index, &start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(file.len());
        let frame = &mut file[start..end];
        let Some(len) = flac_header_len(frame).filter(|len| len + 3 <= frame.len()) else {
            continue;
        };
        frame[len] = crc8(&frame[..len]);
        let (contents, footer) = frame.split_at_mut(end - start - 2);
        footer.copy_from_slice(&crc16(contents));
    }
    file
}
