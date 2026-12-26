//! Repairs checksums, so that a changed file gets past them.

use std::ops::Range;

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

/// Returns an Ogg file with the contents of a FLAC file (RFC 9639, section 10.1).
///
/// The contents determine the sizes of the pages. Returns `None` if the file has no stream
/// information.
#[must_use]
pub fn to_ogg(file: &[u8]) -> Option<Vec<u8>> {
    let (first, mut rest) = file.split_at_checked(42)?;
    if !first.starts_with(b"fLaC") {
        return None;
    }
    let first = [b"\x7FFLAC\x01\0\0\0", first].concat();
    let mut ogg = Vec::new();
    let mut add_page = |flags: u8, sequence: u32, segments: &[u8], data: &[u8]| {
        let start = ogg.len();
        ogg.extend(b"OggS\0");
        ogg.push(flags);
        ogg.extend([0; 12]);
        ogg.extend(sequence.to_le_bytes());
        ogg.extend([0; 4]);
        ogg.push(segments.len() as u8);
        ogg.extend(segments);
        ogg.extend(data);
        // The contents can have the bytes of a page, so this cannot be done by `repair_ogg`.
        let checksum = checksum(&ogg[start..], 32, 0x04C1_1DB7);
        ogg[start + 22..start + 26].copy_from_slice(&checksum.to_le_bytes());
    };
    add_page(2, 0, &[first.len() as u8], &first);
    let mut sequence = 1;
    loop {
        let max_segments = 1 + rest.first().map_or(0, |&byte| usize::from(byte % 255));
        let (page, next) = rest.split_at(rest.len().min(max_segments * 255));
        // The packets are not those of the frames, which a decoder does not depend on.
        let mut segments = vec![255; page.len() / 255];
        let mut flags = u8::from(sequence > 1);
        if next.is_empty() {
            flags |= 4;
            // The last segment does not fit after 255 others.
            if segments.len() < 255 {
                segments.push((page.len() % 255) as u8);
            }
        }
        add_page(flags, sequence, &segments, page);
        if next.is_empty() {
            return Some(ogg);
        }
        rest = next;
        sequence += 1;
    }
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

/// Returns whether a FLAC file has several frames for the same samples, such as two files in a row,
/// or a frame that is longer than the distance to the next one.
///
/// Seeking then does not have to find the frame that decoding from the start returns. A frame only
/// counts if the one before or after it confirms its position, because seeking has to ignore
/// others.
pub fn has_overlapping_frames(file: &[u8]) -> bool {
    // An ID3 tag can precede the file.
    let Some(file) = positions(file, b"fLaC")
        .first()
        .map(|&start| &file[start..])
    else {
        return false;
    };
    let Some(&[min_high, min_low, max_high, max_low]) = file.get(8..12) else {
        return false;
    };
    let max_block_size = u64::from(u16::from_be_bytes([max_high, max_low]));
    // Old files with frames of different sizes do not mark them (RFC 9639, appendix B.1).
    let has_variable_size = [min_high, min_low] != [max_high, max_low];
    let headers: Vec<&[u8]> = (0..file.len())
        .map(|start| &file[start..])
        .filter_map(|bytes| {
            let len = flac_header_len(bytes)?;
            let is_valid = checksum(&bytes[..len], 8, 0x07) as u8 == bytes[len];
            is_valid.then_some(&bytes[..len])
        })
        .collect();
    let fixed_block_size = headers
        .first()
        .filter(|header| number_of(&header[4..]) == 0)
        .map_or(max_block_size, |header| block_size(header));
    let ranges: Vec<Range<u64>> = headers
        .into_iter()
        .map(|header| {
            let number = number_of(&header[4..]);
            if has_variable_size || header[1] == 0xF9 {
                number..number + block_size(header)
            } else {
                number * fixed_block_size..(number + 1) * fixed_block_size
            }
        })
        .collect();
    let mut max_end = 0;
    for (index, range) in ranges.iter().enumerate() {
        let follows_previous = index > 0 && ranges[index - 1].end == range.start;
        // The last frame has no next one.
        let precedes_next = ranges
            .get(index + 1)
            .is_none_or(|next| next.start == range.end);
        if follows_previous || precedes_next {
            if range.start < max_end {
                return true;
            }
            max_end = range.end;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns a file with the headers of frames of 16 samples, which have the given numbers.
    fn file(max_block_size: u8, marker: u8, numbers: &[u8]) -> Vec<u8> {
        let mut file = b"fLaC\x80\0\0\x22\0\x10\0".to_vec();
        file.push(max_block_size);
        file.extend([0; 30]);
        for &number in numbers {
            let header = [0xFF, marker, 0x60, 0, number, 15];
            file.extend(header);
            file.push(checksum(&header, 8, 0x07) as u8);
            file.extend([0; 4]);
        }
        file
    }

    #[test]
    fn overlapping_frames() {
        for (max_block_size, marker, numbers, expected) in [
            (16, 0xF8, &[0, 1, 2, 3][..], false),
            (16, 0xF8, &[0, 1, 2, 0, 1, 2], true),
            (16, 0xF8, &[0, 1, 2, 2, 3], true),
            // Only one frame has a wrong number.
            (16, 0xF8, &[0, 1, 9, 3, 4], false),
            (16, 0xF8, &[0, 1, 2, 1, 4], false),
            (32, 0xF9, &[0, 16, 32, 48], false),
            (32, 0xF8, &[0, 16, 32, 48], false),
            (32, 0xF9, &[0, 16, 40, 48], false),
            (32, 0xF9, &[0, 16, 24, 48], false),
            // The second frame ends after the start of the third one.
            (32, 0xF9, &[0, 16, 24, 40], true),
        ] {
            let file = file(max_block_size, marker, numbers);
            assert_eq!(has_overlapping_frames(&file), expected, "{numbers:?}");
            let with_tag = [&b"ID3\x04\0\0\0\0\0\x01\0"[..], &file].concat();
            assert_eq!(has_overlapping_frames(&with_tag), expected, "{numbers:?}");
        }
    }
}
