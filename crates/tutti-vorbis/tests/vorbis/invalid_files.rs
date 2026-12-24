//! Tests that a file that is not complete and valid returns an error, and no wrong samples.

use tutti_buffers::InterleavedMut;
use tutti_units::Frame;
use tutti_vorbis::{DecodeError, Decoder, SliceReader};

use crate::ogg::{Options, Stream, page_ranges, update_checksum};
use crate::{MONO, STEREO, decode, decode_with};

/// Returns a mono file with several small pages.
fn file_with_pages() -> Vec<u8> {
    Stream::from_file(MONO).to_file(Options {
        segments_per_page: 5,
        ..Options::default()
    })
}

/// Decodes a file until the error, and checks that the samples before it are those of `expected`.
#[track_caller]
fn decode_error(file: &[u8], expected: &[f32]) -> DecodeError {
    let mut decoder = match Decoder::new(SliceReader::new(file)) {
        Ok(decoder) => decoder,
        Err(error) => return error,
    };
    let (samples, error) = decode_with(&mut decoder, 500);
    assert!(samples == expected[..samples.len()]);
    let error = error.expect("the file is not valid");
    // The error is not skipped.
    for _ in 0..20 {
        let (samples, second_error) = decode_with(&mut decoder, 500);
        assert!(samples.is_empty());
        assert_eq!(second_error.unwrap().to_string(), error.to_string());
    }
    error
}

#[test]
fn other_formats() {
    for file in [&b""[..], b"OggS", b"fLaC\0\0\0\x22", &[0; 1000]] {
        let error = Decoder::new(SliceReader::new(file)).unwrap_err();
        assert!(matches!(error, DecodeError::NotVorbis));
    }
    let mut stream = Stream::from_file(MONO);
    stream.headers[0] = [&b"OpusHead"[..], &[0; 22]].concat();
    let error = Decoder::new(SliceReader::new(&stream.to_file(Options::default()))).unwrap_err();
    assert!(matches!(error, DecodeError::NotVorbis));
}

#[test]
fn incomplete_file() {
    let file = file_with_pages();
    let expected = decode(&file);
    for len in (0..file.len()).step_by(61) {
        let error = decode_error(&file[..len], &expected);
        assert!(matches!(
            error,
            DecodeError::NotVorbis | DecodeError::UnexpectedEnd { .. }
        ));
    }

    let incomplete = &file[..file.len() - 1];
    let mut decoder = Decoder::new(SliceReader::new(incomplete)).unwrap();
    assert_eq!(decoder.frames(), None);
    let (samples, error) = decode_with(&mut decoder, 1000);
    let end = Frame::new(samples.len() as u64);
    assert!(matches!(error, Some(DecodeError::UnexpectedEnd { found }) if found == end));
    // The complete part can be decoded from any position.
    let mut block = [0.0; 10];
    decoder.seek(Frame::new(5000)).unwrap();
    decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
    assert_eq!(block, expected[5000..5010]);
}

#[test]
fn damaged_page() {
    let file = file_with_pages();
    let expected = decode(&file);
    let ranges = page_ranges(&file);
    for (index, range) in ranges.iter().enumerate().skip(1) {
        for offset in [0, 10, range.len() / 2, range.len() - 1] {
            let mut damaged = file.clone();
            damaged[range.start + offset] ^= 0x10;
            decode_error(&damaged, &expected);
        }
        // A missing page, and one that is there twice.
        let missing = [&file[..range.start], &file[range.end..]].concat();
        decode_error(&missing, &expected);
        if index + 1 < ranges.len() {
            let repeated = [&file[..range.end], &file[range.start..]].concat();
            decode_error(&repeated, &expected);
        }
    }

    // The frames before the damaged page can be decoded from any position.
    let mut damaged = file.clone();
    damaged[ranges[ranges.len() / 2].start + 40] ^= 1;
    let mut decoder = Decoder::new(SliceReader::new(&damaged)).unwrap();
    assert_eq!(decoder.frames(), None);
    let (samples, _) = decode_with(&mut decoder, 500);
    assert!(samples.len() > 5000);
    for position in (0..expected.len()).step_by(500) {
        let mut block = [0.0; 10];
        decoder.seek(Frame::new(position as u64)).unwrap();
        let result = decoder.decode(InterleavedMut::mono(&mut block));
        assert_eq!(result.is_ok(), position + 10 <= samples.len());
        if result.is_ok() {
            assert_eq!(block, expected[position..][..10]);
        }
    }
}

/// The position of a page does not match its packets.
#[test]
fn wrong_position() {
    let file = file_with_pages();
    let expected = decode(&file);
    let end = |page: &[u8]| i64::from_le_bytes(page[6..14].try_into().unwrap());
    let ranges = page_ranges(&file).into_iter().enumerate();
    // The first positive position states where the stream starts.
    let ranges = ranges.skip_while(|(_, range)| end(&file[range.clone()]) <= 0);
    for (index, range) in ranges.skip(1) {
        let is_last = range.end == file.len();
        for change in [-1, 1, -600, 600, -2000] {
            let mut changed = file.clone();
            let page = &mut changed[range.clone()];
            let end = end(page);
            if end == -1 || is_last && change < 0 {
                continue; // No packet ends here, or a sample is removed.
            }
            page[6..14].copy_from_slice(&(end + change).to_le_bytes());
            update_checksum(page);
            let error = decode_error(&changed, &expected);
            let reason = "a page has the wrong position";
            assert!(
                matches!(error, DecodeError::InvalidData(found) if found == reason),
                "{index}"
            );
        }
    }
}

/// Several streams, which follow each other or alternate, also if they are not told apart.
#[test]
fn several_streams() {
    let first = file_with_pages();
    let expected = decode(&first);
    // The same stream without the flag that marks its last page.
    let mut endless = first.clone();
    let last_page = &mut endless[page_ranges(&first).pop().unwrap()];
    last_page[5] &= !4;
    update_checksum(last_page);

    let stream = Stream::from_file(MONO);
    let mut short = stream.clone();
    short.packets.truncate(20);
    let mut long = stream.clone();
    long.repeat(3);
    let other = Stream::from_file(STEREO);
    for second in [&stream, &short, &long, &other] {
        for serial in [7, 8] {
            let second = second.to_file(Options {
                serial,
                ..Options::default()
            });
            for first in [&first, &endless] {
                let file = [&first[..], &second].concat();
                // The end of the file may be missing.
                for file in [&file[..], &file[..file.len() - 1]] {
                    let error = decode_error(file, &expected);
                    assert!(
                        matches!(
                            error,
                            DecodeError::Unsupported("the file has more than one stream")
                                | DecodeError::InvalidData("a page has the wrong position")
                        ),
                        "{error}"
                    );
                }
            }
        }
    }

    let second = other.to_file(Options {
        serial: 8,
        ..Options::default()
    });
    let (first_page, second_page) = (page_ranges(&first)[0].end, page_ranges(&second)[0].end);
    let file = [
        &first[..first_page],
        &second[..second_page],
        &first[first_page..],
        &second[second_page..],
    ];
    let error = decode_error(&file.concat(), &expected);
    assert!(matches!(error, DecodeError::Unsupported(_)));
}

#[test]
fn data_after_end() {
    let file = file_with_pages();
    let expected = decode(&file);
    let file = [&file[..], b"TAG", &[0; 125]].concat();
    assert!(decode(&file) == expected);
}

/// The last page of the file is searched from the end.
#[test]
fn much_data_after_end() {
    let file = file_with_pages();
    let expected = decode(&file);
    let file = [&file[..], &vec![0; 300_000]].concat();
    let decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert_eq!(decoder.frames(), Some(Frame::new(expected.len() as u64)));
    assert!(decode(&file) == expected);
}

/// The last page ends before the page that precedes it.
#[test]
fn decreasing_position() {
    let mut file = file_with_pages();
    let expected = decode(&file);
    let last_page = page_ranges(&file).pop().unwrap();
    let page = &mut file[last_page];
    page[6..14].copy_from_slice(&(expected.len() as i64 / 2).to_le_bytes());
    update_checksum(page);
    let error = decode_error(&file, &expected);
    assert!(matches!(
        error,
        DecodeError::InvalidData("a page has the wrong position")
    ));
}

/// A page states that it starts with a part of a packet, but does not, or the opposite.
#[test]
fn wrong_continuation() {
    let file = file_with_pages();
    let expected = decode(&file);
    for range in page_ranges(&file).into_iter().skip(1) {
        let mut changed = file.clone();
        let page = &mut changed[range];
        page[5] ^= 1;
        update_checksum(page);
        let error = decode_error(&changed, &expected);
        assert!(matches!(
            error,
            DecodeError::InvalidData("a part of a packet is missing")
        ));
    }
}

/// A page of another stream, whose first page is missing.
#[test]
fn page_of_other_stream() {
    let file = file_with_pages();
    let expected = decode(&file);
    for range in page_ranges(&file).into_iter().skip(1) {
        let mut changed = file.clone();
        let page = &mut changed[range];
        page[14] ^= 1;
        update_checksum(page);
        let error = decode_error(&changed, &expected);
        assert!(matches!(error, DecodeError::Unsupported(_)));
    }
}

/// A packet ends in the page, but the page does not state its position.
#[test]
fn missing_position() {
    let file = file_with_pages();
    let expected = decode(&file);
    let mut start = 0;
    for range in page_ranges(&file) {
        let mut changed = file.clone();
        let is_last = range.end == file.len();
        let page = &mut changed[range];
        let end = i64::from_le_bytes(page[6..14].try_into().unwrap());
        if end <= 0 {
            continue; // A header, or no packet ends in the page.
        }
        page[6..14].fill(0xFF);
        update_checksum(page);
        if is_last {
            // The last samples are not confirmed.
            let error = decode_error(&changed, &expected);
            assert!(matches!(
                error,
                DecodeError::InvalidData("the last page has no position")
            ));
        } else {
            assert!(decode(&changed) == expected);
            // The following page has to match the samples of both.
            let next = page_ranges(&file).into_iter().find(|next| {
                let end_bytes = file[next.start + 6..][..8].try_into().unwrap();
                i64::from_le_bytes(end_bytes) > end && next.end < file.len()
            });
            if let Some(next) = next {
                let page = &mut changed[next];
                page[6] ^= 1;
                update_checksum(page);
                decode_error(&changed, &expected);
            }
        }
        start = start.max(end);
    }
    assert_eq!(start, expected.len() as i64);
}

/// The number of a page is followed by zero if it is the largest one.
#[test]
fn largest_page_number() {
    let mut file = file_with_pages();
    let expected = decode(&file);
    for (index, range) in page_ranges(&file).into_iter().enumerate() {
        let page = &mut file[range];
        page[18..22].copy_from_slice(&(index as u32).wrapping_sub(10).to_le_bytes());
        update_checksum(page);
    }
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    for position in (0..expected.len() - 10).step_by(700).rev() {
        let mut block = [0.0; 10];
        decoder.seek(Frame::new(position as u64)).unwrap();
        decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
        assert_eq!(block, expected[position..][..10]);
    }
}

#[test]
fn missing_comments() {
    let mut stream = Stream::from_file(MONO);
    stream.headers[1] = Vec::new();
    let error = Decoder::new(SliceReader::new(&stream.to_file(Options::default()))).unwrap_err();
    assert!(matches!(error, DecodeError::InvalidData(_)));
}
