//! Tests of files with several parts that follow each other.

use tutti_buffers::InterleavedMut;
use tutti_mp3::{DecodeError, Decoder, SliceReader};
use tutti_units::Frame;

use crate::frame::{Format, Mode};
use crate::{LOW_RATE, STEREO, VARIABLE_RATE, decode, decode_with};

/// Decodes the rest of a part, and checks its number of frames.
fn decode_part(decoder: &mut Decoder<SliceReader<'_>>) -> (Vec<f32>, Option<DecodeError>) {
    let (samples, error) = decode_with(decoder, 1000);
    let frames = samples.len() / decoder.spec().channels.channels().count();
    if matches!(error, None | Some(DecodeError::PartEnd)) {
        assert_eq!(decoder.frames(), Some(Frame::new(frames as u64)));
    }
    (samples, error)
}

/// Asserts that a file has these parts, which are the same as in their own files.
#[track_caller]
fn assert_parts(file: &[u8], parts: &[&[u8]]) {
    let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
    for (index, part) in parts.iter().enumerate() {
        let expected = Decoder::new(SliceReader::new(part)).unwrap();
        assert_eq!(decoder.spec(), expected.spec());
        assert_eq!(decoder.position(), Frame::ZERO);
        let (samples, error) = decode_part(&mut decoder);
        assert!(samples == decode(part), "part {index}");
        let is_last = index == parts.len() - 1;
        assert_eq!(matches!(error, Some(DecodeError::PartEnd)), !is_last);
        assert_eq!(error.is_none(), is_last);
        assert_eq!(decoder.next_part().unwrap(), !is_last);
    }
}

/// Returns an ID3v2 tag with a title, and an ID3v1 tag with the same one.
fn id3_tags(title: u8) -> (Vec<u8>, Vec<u8>) {
    let second = [b"ID3\x04\0\0\0\0\0\x0CTIT2\0\0\0\x02\0\0\0", &[title][..]].concat();
    let mut first = [b"TAG", &[title][..]].concat();
    first.resize(128, 0);
    (second, first)
}

/// The samples that encoders added are removed from every part.
#[test]
fn different_parts() {
    let files = [STEREO, VARIABLE_RATE, LOW_RATE, STEREO];
    assert_parts(&files.concat(), &files);
    assert!(matches!(
        tutti_mp3::decode(&files.concat()),
        Err(DecodeError::PartEnd)
    ));
    let (second_version, first_version) = id3_tags(b'a');
    let mut extended = b"TAG+".to_vec();
    extended.resize(227, 1);
    for separator in [
        vec![0; 100],
        second_version.clone(),
        first_version.clone(),
        [extended, first_version.clone()].concat(),
        [first_version, vec![0; 3], second_version, vec![0; 5]].concat(),
    ] {
        assert_parts(&[STEREO, &separator, STEREO].concat(), &[STEREO, STEREO]);
    }
}

/// The tag of an encoder shows where a part starts or ends.
#[test]
fn encoder_tag_in_one_part() {
    // The second part has no tag, but there are more frames than the first one states.
    assert_parts(
        &[STEREO, &STEREO[417..]].concat(),
        &[STEREO, &STEREO[417..]],
    );
    let first = Format::DEFAULT.random_file(3);
    assert_parts(&[&first, STEREO].concat(), &[&first, STEREO]);
    // The other data is not in the first part.
    let file = [STEREO, &STEREO[417..], b"text", STEREO].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert!(matches!(
        decode_part(&mut decoder),
        (samples, Some(DecodeError::PartEnd)) if samples == decode(STEREO)
    ));
}

/// Each part has the ID3v2 tag before it and the ID3v1 tag after it.
#[test]
fn tags_of_parts() {
    let [a, b, c] = b"abc".map(id3_tags);
    let check = |file: &[u8], expected: &[(Option<&str>, Option<&[u8]>)]| {
        let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
        for (index, (second, first)) in expected.iter().enumerate() {
            let tag = decoder.id3v2_tag().unwrap();
            assert_eq!(tag.as_ref().and_then(|tag| tag.text(*b"TIT2")), *second);
            let tag = decoder.id3v1_tag().unwrap();
            assert_eq!(tag.as_ref().map(|tag| &tag.title[..]), *first);
            assert_eq!(decoder.next_part().unwrap(), index < expected.len() - 1);
        }
    };
    let file = [
        &a.0[..],
        STEREO,
        &a.1,
        &b.0,
        STEREO,
        &b.1,
        &c.0,
        STEREO,
        &c.1,
    ];
    let expected = [
        (Some("a"), Some(&b"a"[..])),
        (Some("b"), Some(b"b")),
        (Some("c"), Some(b"c")),
    ];
    check(&file.concat(), &expected);
    // The parts without tags do not have those of the others.
    let file = [STEREO, STEREO, &a.1, &b.0, STEREO, STEREO, &c.1];
    let expected = [
        (None, None),
        (None, Some(&b"a"[..])),
        (Some("b"), None),
        (None, Some(b"c")),
    ];
    check(&file.concat(), &expected);
    let file = [STEREO, &b.0, &a.1, STEREO];
    check(&file.concat(), &[(None, Some(b"a")), (Some("b"), None)]);
    // A tag with a footer belongs to the audio before it.
    let mut appended = c.0.clone();
    appended[5] = 0x10;
    let mut footer = appended[..10].to_vec();
    footer[..3].copy_from_slice(b"3DI");
    appended.extend(footer);
    let file = [STEREO, &appended, &b.0, STEREO];
    check(&file.concat(), &[(Some("c"), None), (Some("b"), None)]);
    let file = [&a.0[..], STEREO, &appended, STEREO];
    check(&file.concat(), &[(Some("a"), None), (None, None)]);
    let file = [STEREO, &STEREO[417..], &appended, STEREO];
    check(
        &file.concat(),
        &[(None, None), (Some("c"), None), (None, None)],
    );
    // After invalid data, the audio can be that of another file.
    let file = [STEREO, b"text", STEREO, &c.1];
    check(&file.concat(), &[(None, None), (None, Some(b"c"))]);
    let file = [STEREO, &a.1, b"text", STEREO, &c.1];
    check(&file.concat(), &[(None, Some(b"a")), (None, Some(b"c"))]);
    // Only the number of frames shows where the first part ends.
    let file = [STEREO, &STEREO[417..], &a.1, STEREO];
    check(
        &file.concat(),
        &[(None, None), (None, Some(b"a")), (None, None)],
    );
}

/// Seeking and another decoder stay in the part.
#[test]
fn seek_in_part() {
    let file = [LOW_RATE, STEREO, LOW_RATE].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    decoder.seek(Frame::new(3000)).unwrap();
    decode_with(&mut decoder, 700);
    // The part does not need to be decoded, and the rest of a decoded frame is not used.
    decoder.seek(Frame::new(1000)).unwrap();
    let mut block = [0.0; 5];
    decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
    assert!(decoder.next_part().unwrap());
    let expected = decode(STEREO);
    let mut other = decoder.with_reader(SliceReader::new(&file)).unwrap();
    assert!(decode_part(&mut other).0 == expected);
    for position in [5000, 0, 1] {
        decoder.seek(Frame::new(position)).unwrap();
        let (samples, error) = decode_with(&mut decoder, 700);
        assert!(samples == expected[2 * position as usize..]);
        assert!(matches!(error, Some(DecodeError::PartEnd)));
    }
    // The next part also starts without a rest.
    decoder.seek(Frame::new(1000)).unwrap();
    let mut block = [0.0; 10];
    let channels = decoder.spec().channels.channels();
    decoder
        .decode(InterleavedMut::new(&mut block, channels).unwrap())
        .unwrap();
    let mut last = decoder.with_reader(SliceReader::new(&file)).unwrap();
    last.seek(Frame::new(1000)).unwrap();
    last.decode(InterleavedMut::new(&mut block, channels).unwrap())
        .unwrap();
    assert!(last.next_part().unwrap());
    assert!(decode_part(&mut last).0 == decode(LOW_RATE));

    decoder.seek(Frame::new(1 << 40)).unwrap();
    let mut block = [0.0; 2];
    let block = InterleavedMut::new(&mut block, decoder.spec().channels.channels()).unwrap();
    assert!(matches!(decoder.decode(block), Err(DecodeError::PartEnd)));
}

/// The end of the first part is missing, or other data follows it. The next one can still be
/// decoded.
#[test]
fn incomplete_part() {
    let expected = decode(STEREO);
    let lyrics = b"LYRICSBEGININD0000210000021LYRICS200".to_vec();
    let wrong_size = b"ID3\x04\0\0\x7F\x7F\x7F\x7F".to_vec();
    for separator in [lyrics, wrong_size, b"text".to_vec()] {
        let file = [STEREO, &separator, LOW_RATE].concat();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        let (samples, error) = decode_part(&mut decoder);
        assert!(samples == expected);
        assert_eq!(
            error.unwrap().to_string(),
            "the file is invalid: there is no frame after another one"
        );
        assert!(decoder.next_part().unwrap());
        assert!(decode_part(&mut decoder).0 == decode(LOW_RATE));
        assert!(!decoder.next_part().unwrap());
    }

    // The first part ends after 5 frames, or within the sixth one.
    let frame_len = Format::DEFAULT.frame_len();
    let first = Format::DEFAULT.random_file(6);
    for missing in [1, frame_len / 2, frame_len - 1] {
        let file = [&first[..first.len() - missing], LOW_RATE].concat();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        let (samples, error) = decode_part(&mut decoder);
        assert!(samples[..5 * 2304] == decode(&first)[..5 * 2304]);
        assert!(matches!(error, Some(DecodeError::InvalidData(_))));
        assert!(decoder.next_part().unwrap());
        assert!(decode_part(&mut decoder).0 == decode(LOW_RATE));
    }
}

/// Headers of other formats that do not start a part. No audio is left out without an error.
#[test]
fn damaged_headers() {
    let format = Format::DEFAULT;
    let frame_len = format.frame_len();
    let file = format.random_file(8);
    // The sample rate of the fourth frame.
    let mut damaged = file.clone();
    damaged[3 * frame_len + 2] ^= 4;
    // The header of a mono frame, before other data.
    let separator = [&[0xFF, 0xFB, 0x94, 0xC4][..], &[0x55; 3000]].concat();
    let split = [&file[..3 * frame_len], &separator, &file[3 * frame_len..]].concat();
    for (file, last_len) in [(damaged, 4), (split, 5)] {
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        let (samples, error) = decode_part(&mut decoder);
        assert_eq!(samples.len(), 3 * 2304);
        assert_eq!(
            error.unwrap().to_string(),
            "the file is invalid: there is no frame after another one"
        );
        assert!(decoder.next_part().unwrap());
        assert_eq!(decoder.frames(), Some(Frame::new(last_len * 1152)));
    }
    // The first frame of the second part is incomplete.
    let other = Format { rate: 1, ..format }.random_file(1);
    let file = [&file[..], &other[..100]].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let (samples, error) = decode_part(&mut decoder);
    assert_eq!(samples.len(), 8 * 2304);
    assert!(matches!(error, Some(DecodeError::UnexpectedEnd { .. })));
    assert!(!decoder.next_part().unwrap());
}

/// After invalid data, there is only the start of a frame.
#[test]
fn incomplete_frame_after_invalid_data() {
    let format = Format::DEFAULT;
    let file = format.random_file(2);
    let other = Format { rate: 1, ..format }.random_file(1);
    let file = [&file[..], b"text", &other[..100]].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let error = decode_part(&mut decoder).1;
    assert!(matches!(error, Some(DecodeError::InvalidData(_))));
    assert!(!decoder.next_part().unwrap());
}

/// The format changes with every frame.
#[test]
fn parts_with_one_frame() {
    let format = Format::DEFAULT;
    let first = format.random_file(1);
    let second = Format { rate: 1, ..format }.random_file(1);
    let parts = [&first[..], &second, &first, &second];
    assert_parts(&parts.concat(), &parts);
    // The second file is not found from the end of the first one, but from the number of its frames.
    let file = [STEREO, &STEREO[417..834], &[1; 500], STEREO].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert!(decoder.next_part().unwrap());
    let (samples, error) = decode_part(&mut decoder);
    assert_eq!(samples.len(), 2304);
    assert!(matches!(error, Some(DecodeError::InvalidData(_))));
    // There is padding between the tag and the frame, and after it.
    let (tag, _) = id3_tags(b'a');
    let padding = [0; 5];
    let frame = Format::DEFAULT.random_file(1);
    assert_parts(
        &[STEREO, &tag, &padding, &frame, &padding].concat(),
        &[STEREO, &frame],
    );
}

/// Another layer follows. The decoder stays in its part.
#[test]
fn part_with_another_layer() {
    let mut other = Format::DEFAULT.random_file(3);
    for frame in other.chunks_mut(Format::DEFAULT.frame_len()) {
        frame[1] = 0xFD;
    }
    let file = [STEREO, &other].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    decoder.seek(Frame::new(3000)).unwrap();
    for _ in 0..2 {
        assert!(!decoder.next_part().unwrap());
        assert_eq!(decoder.position(), Frame::new(3000));
    }
    let (samples, error) = decode_with(&mut decoder, 700);
    assert!(samples == decode(STEREO)[6000..]);
    assert!(error.is_some());
}

#[test]
fn format_changes() {
    let format = Format::DEFAULT;
    let first = format.random_file(2);
    for changed in [
        Format { rate: 1, ..format },
        Format {
            version: 2,
            ..format
        },
        Format {
            mode: Mode::Mono,
            ..format
        },
    ] {
        let second = changed.random_file(2);
        assert_parts(&[&first[..], &second].concat(), &[&first, &second]);
    }
    // Other properties can change.
    for changed in [
        Format {
            bit_rate: 9,
            ..format
        },
        Format {
            mode: Mode::MidSide,
            ..format
        },
        Format {
            has_checksum: true,
            ..format
        },
    ] {
        let file = [first.clone(), changed.random_file(2)].concat();
        assert_eq!(decode(&file).len(), 4 * 2304);
    }
}
