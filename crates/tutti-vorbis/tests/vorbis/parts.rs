//! Tests of files with several streams that follow each other.

use tutti_buffers::InterleavedMut;
use tutti_units::Frame;
use tutti_vorbis::{DecodeError, Decoder, SliceReader};

use crate::ogg::{Options, Stream, page_ranges, update_checksum};
use crate::{COMMENTS, MONO, STEREO, decode, decode_with};

/// Decodes the rest of a part, and checks its number of frames.
fn decode_part(decoder: &mut Decoder<SliceReader<'_>>) -> (Vec<f32>, Option<DecodeError>) {
    let (samples, error) = decode_with(decoder, 1000);
    let frames = samples.len() / decoder.spec().channels.channels().count();
    if matches!(error, None | Some(DecodeError::PartEnd)) {
        assert_eq!(decoder.frames(), Some(Frame::new(frames as u64)));
    }
    (samples, error)
}

/// Every part has its own format, position and comments, also if the streams have the same number.
#[test]
fn different_parts() {
    let files = [MONO, STEREO, COMMENTS, MONO];
    let file = files.concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    for (index, part) in files.iter().enumerate() {
        let mut expected = Decoder::new(SliceReader::new(part)).unwrap();
        assert_eq!(decoder.spec(), expected.spec());
        assert_eq!(decoder.position(), Frame::ZERO);
        assert_eq!(
            decoder.comment_header().unwrap(),
            expected.comment_header().unwrap()
        );
        let (samples, error) = decode_part(&mut decoder);
        assert!(samples == decode(part));
        let is_last = index == files.len() - 1;
        assert_eq!(matches!(error, Some(DecodeError::PartEnd)), !is_last);
        assert_eq!(error.is_none(), is_last);
        assert_eq!(decoder.next_part().unwrap(), !is_last);
    }
    assert!(matches!(
        tutti_vorbis::decode(&file),
        Err(DecodeError::PartEnd)
    ));
}

/// Seeking and another decoder stay in the part.
#[test]
fn seek_in_part() {
    let file = [MONO, STEREO, MONO].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    // The part does not need to be decoded, and the rest of a decoded packet is not used.
    let mut block = [0.0; 5];
    decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
    assert!(decoder.next_part().unwrap());
    let expected = decode(STEREO);
    let mut other = decoder.with_reader(SliceReader::new(&file)).unwrap();
    assert!(decode_part(&mut other).0 == expected);
    assert!(decode_part(&mut decoder).0 == expected);
    for position in [5000, 0, 1] {
        decoder.seek(Frame::new(position)).unwrap();
        let (samples, error) = decode_with(&mut decoder, 700);
        assert!(samples == expected[2 * position as usize..]);
        assert!(matches!(error, Some(DecodeError::PartEnd)));
    }
    decoder.seek(Frame::new(1 << 40)).unwrap();
    let mut block = [0.0; 2];
    let result = decoder
        .decode(InterleavedMut::new(&mut block, decoder.spec().channels.channels()).unwrap());
    assert!(matches!(result, Err(DecodeError::PartEnd)));
}

/// The first part is damaged, or its last pages are missing. The next one can still be decoded.
#[test]
fn incomplete_part() {
    let first = Stream::from_file(MONO).to_file(Options {
        segments_per_page: 5,
        ..Options::default()
    });
    let expected = decode(&first);
    let pages = page_ranges(&first);
    let (last, middle) = (
        pages[pages.len() - 1].clone(),
        pages[pages.len() / 2].clone(),
    );

    let mut damaged = first.clone();
    damaged[middle.end - 1] ^= 1;
    let mut endless = first.clone();
    endless[last.start + 5] &= !4;
    update_checksum(&mut endless[last.clone()]);
    for (part, is_damaged) in [
        (&first[..last.start], false),
        (&endless, false),
        (&damaged, true),
    ] {
        let file = [part, STEREO].concat();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        assert_eq!(decoder.frames(), None);
        let (samples, error) = decode_part(&mut decoder);
        assert!(!samples.is_empty() && expected.starts_with(&samples));
        match error.unwrap() {
            DecodeError::UnexpectedEnd { found } if !is_damaged => {
                assert_eq!(found, Frame::new(samples.len() as u64));
            }
            DecodeError::InvalidData(_) if is_damaged => {}
            error => panic!("{error}"),
        }
        assert!(decoder.next_part().unwrap());
        assert!(decode_part(&mut decoder).0 == decode(STEREO));
        assert!(!decoder.next_part().unwrap());

        // The next stream has the same number.
        let file = [part, &first].concat();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        let (_, error) = decode_part(&mut decoder);
        assert_eq!(
            matches!(error, Some(DecodeError::UnexpectedEnd { .. })),
            !is_damaged
        );
        assert!(decoder.next_part().unwrap());
        assert!(decode_part(&mut decoder).0 == expected);
    }
}

/// Streams that cannot be opened are between two parts. The decoder stays in its part, and the next
/// call skips them.
#[test]
fn parts_that_cannot_be_opened() {
    let mut other = Stream::from_file(MONO);
    other.headers[0][1] ^= 1;
    let other = other.to_file(Options::default());
    let only_first_page = &MONO[page_ranges(MONO)[0].clone()];
    for (invalid, is_other_format) in [(&other[..], true), (only_first_page, false)] {
        let file = [STEREO, invalid, MONO].concat();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        decoder.seek(Frame::new(3000)).unwrap();
        let error = decoder.next_part().unwrap_err();
        assert_eq!(matches!(error, DecodeError::NotVorbis), is_other_format);
        assert_eq!(decoder.position(), Frame::new(3000));
        let (samples, error) = decode_with(&mut decoder, 1000);
        assert!(samples == decode(STEREO)[2 * 3000..]);
        assert!(matches!(error, Some(DecodeError::PartEnd)));
        assert!(decoder.next_part().unwrap());
        assert!(decode_part(&mut decoder).0 == decode(MONO));

        // There is no part after it.
        let file = [STEREO, invalid].concat();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        assert!(decoder.next_part().is_err());
        assert!(!decoder.next_part().unwrap());
        assert!(decode_part(&mut decoder).0 == decode(STEREO));
        // Another decoder also returns the error.
        let mut other = decoder.with_reader(SliceReader::new(&file)).unwrap();
        assert!(matches!(
            decode_part(&mut other).1,
            Some(DecodeError::PartEnd)
        ));
        assert!(other.next_part().is_err());
    }
}

/// The first page of the second stream is missing or damaged. Its audio is not left out without an
/// error, and the third stream can still be decoded.
#[test]
fn missing_first_page() {
    let pages = page_ranges(STEREO);
    let missing = STEREO[pages[1].start..].to_vec();
    let mut other_name = STEREO.to_vec();
    other_name[0] ^= 1;
    let mut damaged = STEREO.to_vec();
    damaged[pages[0].end - 1] ^= 1;
    for (second, is_damaged) in [(missing, false), (other_name, false), (damaged, true)] {
        for last in [&[][..], MONO] {
            let file = [MONO, &second, last].concat();
            let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
            let (samples, error) = decode_part(&mut decoder);
            assert!(samples == decode(MONO));
            match error.unwrap() {
                DecodeError::Unsupported(_) if !is_damaged => {}
                DecodeError::InvalidData(_) if is_damaged => {}
                error => panic!("{error}"),
            }
            assert_eq!(decoder.next_part().unwrap(), !last.is_empty());
            if !last.is_empty() {
                assert!(decode_part(&mut decoder).0 == decode(MONO));
            }
        }
    }
}

/// The end of the first stream and the start of the second one are missing.
#[test]
fn missing_pages_between_parts() {
    let first = Stream::from_file(MONO).to_file(Options {
        segments_per_page: 5,
        ..Options::default()
    });
    let first = &first[..page_ranges(&first).last().unwrap().start];
    let second = &STEREO[page_ranges(STEREO)[1].start..];
    let file = [first, second, COMMENTS].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let (samples, error) = decode_part(&mut decoder);
    assert!(!samples.is_empty());
    assert!(matches!(error, Some(DecodeError::Unsupported(_))));
    assert!(decoder.next_part().unwrap());
    assert!(decode_part(&mut decoder).0 == decode(COMMENTS));
}

/// A damaged page looks like the start of a stream. It does not hide the next one.
#[test]
fn damaged_page_with_start_flag() {
    let stream = Stream::from_file(MONO).to_file(Options {
        segments_per_page: 5,
        ..Options::default()
    });
    let pages = page_ranges(&stream);
    let mut damaged = stream.clone();
    damaged[pages[pages.len() / 2].start + 5] |= 2;
    let file = [&damaged[..], STEREO].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let (_, error) = decode_part(&mut decoder);
    assert!(matches!(error, Some(DecodeError::InvalidData(_))));
    assert!(decoder.next_part().unwrap());
    assert!(decode_part(&mut decoder).0 == decode(STEREO));
}

/// Other data between the parts is ignored, as after the last one.
#[test]
fn data_between_parts() {
    let file = [MONO, b"TAG", &[0; 125], STEREO].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert!(decode_part(&mut decoder).0 == decode(MONO));
    assert!(decoder.next_part().unwrap());
    assert!(decode_part(&mut decoder).0 == decode(STEREO));
}
