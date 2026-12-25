//! Tests of FLAC in Ogg files (RFC 9639, section 10.1).

use tutti_buffers::ChannelMap;
use tutti_flac::{CommentField, DecodeError, Decoder, EncoderOptions, SliceReader, decode};
use tutti_units::Frame;

use crate::decode_frames::{FrameFields, file, frame, write_verbatim};
use crate::parts::{FIRST, OTHERS, Part, assert_parts, decode_part, fixed_file};

/// Files that `flac` 1.5.0 created from others with the option `--ogg`.
const OGG_TAGS: &[u8] = include_bytes!("../data/ogg_tags.ogg");
const OGG_I8: &[u8] = include_bytes!("../data/ogg_i8.ogg");
const TAGS: &[u8] = include_bytes!("../data/tags.flac");
const I8: &[u8] = include_bytes!("../data/i8.flac");

const CONTINUED: u8 = 1;
const FIRST_PAGE: u8 = 2;
const LAST_PAGE: u8 = 4;

fn page(flags: u8, serial: u32, sequence: u32, segments: &[u8], data: &[u8]) -> Vec<u8> {
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    // The number of samples, which the decoder does not need.
    page.extend([0; 8]);
    page.extend(serial.to_le_bytes());
    page.extend(sequence.to_le_bytes());
    page.extend([0; 4]);
    page.push(segments.len() as u8);
    page.extend(segments);
    page.extend(data);
    update_checksum(&mut page);
    page
}

fn update_checksum(page: &mut [u8]) {
    page[22..26].fill(0);
    let checksum = page.iter().fold(0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte) << 24, |crc, _| {
            crc << 1 ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    });
    page[22..26].copy_from_slice(&checksum.to_le_bytes());
}

/// Returns the pages for a file without a container.
///
/// The packets after the first one do not have the correct sizes, which do not affect decoding.
fn to_pages(file: &[u8], serial: u32, segments_per_page: usize) -> Vec<Vec<u8>> {
    let first = [b"\x7FFLAC\x01\0\0\0", &file[..42]].concat();
    let mut pages = vec![page(FIRST_PAGE, serial, 0, &[first.len() as u8], &first)];
    let mut chunks = file[42..].chunks(255 * segments_per_page).peekable();
    let mut flags = 0;
    while let Some(chunk) = chunks.next() {
        let mut segments = vec![255; chunk.len() / 255];
        if chunks.peek().is_none() {
            flags |= LAST_PAGE;
            segments.push((chunk.len() % 255) as u8);
        }
        pages.push(page(flags, serial, pages.len() as u32, &segments, chunk));
        flags = CONTINUED;
    }
    pages
}

fn decoder(file: &[u8]) -> Decoder<SliceReader<'_>> {
    Decoder::new(SliceReader::new(file)).unwrap()
}

/// Decodes a file until an error, and returns the number of frames before it.
#[track_caller]
fn decode_invalid(file: &[u8]) -> (u64, DecodeError) {
    let mut decoder = decoder(file);
    let (_, error) = decode_part(&mut decoder);
    let (samples, again) = decode_part(&mut decoder);
    assert!(samples.is_empty());
    let error = error.expect("the file has an error");
    assert_eq!(again.unwrap().to_string(), error.to_string());
    (decoder.position().get(), error)
}

/// The samples and the metadata are those of the files without a container.
#[test]
fn files_of_flac() {
    for (ogg, expected) in [(OGG_TAGS, TAGS), (OGG_I8, I8)] {
        assert_eq!(decode(ogg).unwrap(), decode(expected).unwrap());
        let (mut ogg, mut expected) = (decoder(ogg), decoder(expected));
        assert_eq!(ogg.spec(), expected.spec());
        assert_eq!(ogg.frames(), expected.frames());
        assert_eq!(
            ogg.vorbis_comment().unwrap(),
            expected.vorbis_comment().unwrap()
        );
        assert_eq!(ogg.pictures().unwrap(), expected.pictures().unwrap());
        assert!(!ogg.next_part().unwrap());
    }
}

/// A file can be divided into pages of any size, also ones that are smaller than a header.
#[test]
fn page_sizes() {
    let expected = decode(I8).unwrap();
    for segments_per_page in [1, 2, 7, 254] {
        let file = to_pages(I8, 1, segments_per_page).concat();
        assert_eq!(decode(&file).unwrap(), expected);
    }
    // An empty page is in no section of the stream.
    let mut pages = to_pages(I8, 1, 255);
    let last = pages.pop().unwrap();
    let contents = &last[27 + usize::from(last[26])..];
    let (segments, rest) = (vec![255; contents.len() / 255], contents.len() % 255);
    let split = contents.len() - rest;
    pages.push(page(0, 1, 1, &segments, &contents[..split]));
    pages.push(page(CONTINUED, 1, 2, &[], &[]));
    pages.push(page(LAST_PAGE, 1, 3, &[rest as u8], &contents[split..]));
    let error = decode_invalid(&pages.concat()).1;
    assert_eq!(
        error.to_string(),
        "the file is invalid: a part of an Ogg packet is missing"
    );
    pages[3] = page(
        CONTINUED | LAST_PAGE,
        1,
        3,
        &[rest as u8],
        &contents[split..],
    );
    assert_eq!(decode(&pages.concat()).unwrap(), expected);
}

#[test]
fn seek() {
    let file = to_pages(I8, 1, 3).concat();
    let (mut ogg, mut expected) = (decoder(&file), decoder(I8));
    for position in [4999, 0, 2500, 1, 4096, 6000] {
        let mut other = ogg.with_reader(SliceReader::new(&file)).unwrap();
        for decoder in [&mut ogg, &mut other, &mut expected] {
            decoder.seek(Frame::new(position)).unwrap();
        }
        let samples = decode_part(&mut expected).0;
        assert!(decode_part(&mut ogg).0 == samples);
        assert!(decode_part(&mut other).0 == samples);
    }
}

/// Streams that follow each other, also with the same number, and with a change of the format in one
/// of them.
#[test]
fn several_parts() {
    let parts = [FIRST, OTHERS[0], OTHERS[2]];
    let first = to_pages(&fixed_file(&parts[..2]), 1, 1).concat();
    let mono = to_pages(&fixed_file(&[FIRST]), 1, 1).concat();
    let unknown_length = to_pages(&with_unknown_length(&fixed_file(&[FIRST])), 2, 1).concat();
    let file = [&first[..], &mono, b"other data", &unknown_length, &mono].concat();
    let mut decoder = decoder(&file);
    assert_eq!(decoder.frames(), Some(Frame::new(64)));
    for (index, part) in [FIRST, OTHERS[0], FIRST, FIRST, FIRST]
        .into_iter()
        .enumerate()
    {
        let mut other = decoder.with_reader(SliceReader::new(&file)).unwrap();
        for decoder in [&mut decoder, &mut other] {
            assert_eq!(decoder.position(), Frame::ZERO);
            let (samples, error) = decode_part(decoder);
            assert!(samples == part.expected());
            assert_eq!(matches!(error, Some(DecodeError::PartEnd)), index < 4);
            assert_eq!(error.is_none(), index == 4);
        }
        decoder.seek(Frame::new(3)).unwrap();
        assert_eq!(decoder.next_part().unwrap(), index < 4);
    }
    assert_eq!(decoder.position(), Frame::new(3));
}

/// Each stream has its own checksum, and its first frame can have another position.
#[test]
fn verify_checksum_of_streams() {
    let first = crate::test_audio::<i16>(crate::spec(ChannelMap::MONO), 100);
    let second = crate::test_audio::<i16>(crate::spec(ChannelMap::STEREO), 5000);
    let mut options = EncoderOptions::new();
    options
        .comment_fields(&[CommentField::new("TITLE", "Second")])
        .unwrap();
    let mut file = to_pages(&tutti_flac::encode(&first).unwrap(), 1, 1).concat();
    file.extend(to_pages(&options.encode(&second).unwrap(), 2, 1).concat());
    let mut decoder = decoder(&file);
    decoder.verify_checksum().unwrap();
    assert!(decoder.next_part().unwrap());
    decoder.verify_checksum().unwrap();
    let mut other = decoder.with_reader(SliceReader::new(&file)).unwrap();
    other.verify_checksum().unwrap();
    assert!(!decoder.next_part().unwrap());
}

/// Returns a file whose metadata does not state the number of frames.
fn with_unknown_length(file: &[u8]) -> Vec<u8> {
    let mut file = file.to_vec();
    file[21] &= 0xF0;
    file[22..26].fill(0);
    file
}

/// The start of a live stream is missing, so the first frame has a higher number.
#[test]
fn live_stream() {
    let frames: Vec<Vec<u8>> = (100..103)
        .map(|number| {
            let fields = FrameFields {
                is_variable: false,
                number,
                block_size: 16,
                channels: 0,
            };
            frame(fields, |bits| write_verbatim(bits, &[number.into(); 16], 8))
        })
        .collect();
    let file = file([16; 2], 1, 8, 0, &frames);
    // Without a container, frames are missing.
    let (frames, error) = decode_invalid(&file);
    assert_eq!(frames, 0);
    let message = "the file is invalid: a frame has the wrong position";
    assert_eq!(error.to_string(), message);
    let ogg = to_pages(&file, 1, 1).concat();
    let expected: Vec<i32> = (100..103).flat_map(|value| [value << 24; 16]).collect();
    let mut decoder = decoder(&ogg);
    assert_eq!(decoder.position(), Frame::ZERO);
    let (samples, error) = decode_part(&mut decoder);
    assert!(samples == expected && error.is_none());
    assert_eq!(decoder.position(), Frame::new(48));
    decoder.seek(Frame::new(20)).unwrap();
    assert!(decode_part(&mut decoder).0 == expected[20..]);
}

/// The frames before the damage are decoded, and so is the next stream.
#[test]
fn damaged_streams() {
    let next = to_pages(&fixed_file(&[FIRST]), 9, 1).concat();
    let first = fixed_file(&[Part {
        block_sizes: &[16; 100],
        ..FIRST
    }]);
    for file in [with_unknown_length(&first), first] {
        let is_unknown = decoder(&file).frames().is_none();
        let pages = to_pages(&file, 1, 1);
        let count = pages.len();
        assert!(count > 5);
        let mut damaged = pages.clone();
        damaged[3][100] ^= 1;
        let mut wrong_version = pages.clone();
        wrong_version[3][4] = 1;
        update_checksum(&mut wrong_version[3]);
        let missing = [&pages[..3], &pages[4..]].concat();
        let mut cut = pages.concat();
        cut.truncate(cut.len() - pages[count - 1].len() / 2);
        let without_end = pages[..count - 1].concat();
        for (stream, reason) in [
            (
                damaged.concat(),
                "the checksum of an Ogg page does not match",
            ),
            (wrong_version.concat(), "an Ogg page has an unknown version"),
            (missing.concat(), "an Ogg page is missing"),
        ] {
            for file in [&stream[..], &[&stream[..], &next].concat()] {
                let (frames, error) = decode_invalid(file);
                assert!(frames > 0 && frames < 1600);
                assert!(matches!(error, DecodeError::InvalidData(found) if found == reason));
            }
            check_next_stream(&[&stream[..], &next].concat());
        }
        for file in [&cut, &without_end, &[&without_end[..], &next].concat()] {
            let (frames, error) = decode_invalid(file);
            assert!(frames > 0 && frames < 1600);
            match error {
                DecodeError::UnexpectedEnd { expected, found } if !is_unknown => {
                    assert_eq!((expected.get(), found.get()), (1600, frames));
                }
                DecodeError::InvalidData("the last Ogg page is missing") if is_unknown => {}
                error => panic!("{error}"),
            }
        }
        check_next_stream(&[&without_end[..], &next].concat());
        // The next stream can have the same number.
        let same_number = to_pages(&fixed_file(&[FIRST]), 1, 1).concat();
        let file = [&without_end[..], &same_number].concat();
        let error = decode_invalid(&file).1;
        assert!(
            !error.to_string().contains("an Ogg page is missing"),
            "{error}"
        );
        check_next_stream(&file);
    }
}

/// The last page is missing, and the one before it ends with a complete frame.
#[test]
fn missing_end_after_a_frame() {
    let file = with_unknown_length(&fixed_file(&[FIRST]));
    let mut pages = to_pages(&file, 1, 1);
    let last = pages.last_mut().unwrap();
    last[5] &= !LAST_PAGE;
    update_checksum(last);
    let (frames, error) = decode_invalid(&pages.concat());
    assert_eq!(frames, 32);
    let message = "the file is invalid: the last Ogg page is missing";
    assert_eq!(error.to_string(), message);
}

/// The stream ends within the metadata, but the file does not.
#[test]
fn incomplete_metadata() {
    // The last block is padding with 8 KiB.
    let pages = to_pages(I8, 1, 1);
    let next = to_pages(I8, 2, 255).concat();
    let file = [&pages[..2].concat()[..], &next].concat();
    let error = Decoder::new(SliceReader::new(&file)).map(drop).unwrap_err();
    let message = "the file is invalid: the metadata is incomplete";
    assert_eq!(error.to_string(), message);
}

/// The sizes of the blocks are different in each stream.
#[test]
fn seek_in_next_stream() {
    let small_blocks = fixed_file(&[Part {
        block_sizes: &[16; 100],
        ..FIRST
    }]);
    for [first, second] in [[I8, &small_blocks], [&small_blocks, I8]] {
        let file = [
            to_pages(first, 1, 1).concat(),
            to_pages(second, 2, 1).concat(),
        ]
        .concat();
        let (mut ogg, mut expected) = (decoder(&file), decoder(second));
        assert!(ogg.next_part().unwrap());
        for position in [1500, 17, 0, 900, 40] {
            ogg.seek(Frame::new(position)).unwrap();
            expected.seek(Frame::new(position)).unwrap();
            assert!(decode_part(&mut ogg).0 == decode_part(&mut expected).0);
        }
    }
}

/// Asserts that the second stream can be decoded.
#[track_caller]
fn check_next_stream(file: &[u8]) {
    let mut decoder = decoder(file);
    assert!(decoder.next_part().unwrap());
    assert_parts(&mut decoder, &[FIRST]);
}

/// Pages of several streams alternate. No audio is left out without an error.
#[test]
fn alternating_streams() {
    let message = "the file is not supported: the file has several streams at the same time";
    let [first, second] = [1, 2].map(|serial| {
        to_pages(
            &fixed_file(&[Part {
                block_sizes: &[16; 100],
                ..FIRST
            }]),
            serial,
            1,
        )
    });
    for file in [
        // The first pages of all streams are before the others (RFC 3533, section 4).
        [
            &first[0][..],
            &second[0],
            &first[1..].concat(),
            &second[1..].concat(),
        ]
        .concat(),
        [&first.concat()[..], &second[1..].concat()].concat(),
        // The number of the page in between is the one that the first stream continues with.
        [&first[..2].concat()[..], &second[2], &first[2..].concat()].concat(),
    ] {
        let mut decoder = decoder(&file);
        let error = decode_part(&mut decoder).1.unwrap();
        assert_eq!(error.to_string(), message);
        // The first page of the second stream can be found, but not all of its other pages.
        if decoder.next_part().is_ok_and(|has_next_part| has_next_part) {
            assert!(decode_part(&mut decoder).1.is_some());
        }
        assert!(!decoder.next_part().unwrap());
    }
}

/// The end of the first stream and the start of the second one are missing.
#[test]
fn missing_pages_between_streams() {
    let file = fixed_file(&[Part {
        block_sizes: &[16; 100],
        ..FIRST
    }]);
    let [first, second] = [1, 2].map(|serial| to_pages(&file, serial, 1));
    let last = to_pages(&fixed_file(&[FIRST]), 3, 1).concat();
    let first = &first[..first.len() - 2];
    let file = [&first.concat()[..], &second[1..].concat(), &last].concat();
    let (frames, error) = decode_invalid(&file);
    assert!(frames > 0);
    assert!(matches!(error, DecodeError::Unsupported(_)));
    check_next_stream(&file);
}

/// The pages of the metadata alternate with those of another stream, as in the files of FFmpeg, or are
/// damaged.
#[test]
fn invalid_pages_of_metadata() {
    let [first, second] = [1, 2].map(|serial| to_pages(I8, serial, 1));
    let alternating = [
        &first[0][..],
        &second[0],
        &first[1..].concat(),
        &second[1..].concat(),
    ]
    .concat();
    let mut damaged = first.clone();
    *damaged[1].last_mut().unwrap() ^= 1;
    let missing = [&first[..1], &first[2..]].concat();
    for (file, message) in [
        (
            alternating,
            "the file is not supported: the file has several streams at the same time",
        ),
        (
            damaged.concat(),
            "the file is invalid: the checksum of an Ogg page does not match",
        ),
        (
            missing.concat(),
            "the file is invalid: an Ogg page is missing",
        ),
    ] {
        let error = Decoder::new(SliceReader::new(&file)).map(drop).unwrap_err();
        assert_eq!(error.to_string(), message);
    }
}

/// The error is that of the metadata, not the one of a page after it.
#[test]
fn invalid_metadata_before_a_damaged_page() {
    let mut file = fixed_file(&[FIRST]);
    // The 20 bits of the sample rate.
    file[18..20].fill(0);
    file[20] &= 0x0F;
    let mut pages = to_pages(&file, 1, 1);
    *pages.last_mut().unwrap().last_mut().unwrap() ^= 1;
    let file = pages.concat();
    let error = Decoder::new(SliceReader::new(&file)).map(drop).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the file is invalid: the sample rate is zero"
    );
}

/// The frames of another file are in the same stream, as after joining files with FFmpeg.
#[test]
fn more_frames_than_stated() {
    const METADATA_LEN: usize = 42;
    let first = fixed_file(&[FIRST]);
    let file = [&first[..], &first[METADATA_LEN..]].concat();
    let next = to_pages(&first, 2, 1).concat();
    for next in [&[][..], &next] {
        let file = [&to_pages(&file, 1, 1).concat()[..], next].concat();
        let mut decoder = decoder(&file);
        for _ in 0..2 {
            let (samples, error) = decode_part(&mut decoder);
            assert!(samples == decode_part(&mut Decoder::new(SliceReader::new(&first)).unwrap()).0);
            let message =
                "the file is invalid: the Ogg stream has more frames than its metadata states";
            assert_eq!(error.unwrap().to_string(), message);
            decoder.seek(Frame::ZERO).unwrap();
        }
        assert_eq!(decoder.next_part().unwrap(), !next.is_empty());
    }

    // The end of a shorter stream before it does not matter.
    let long = to_pages(I8, 2, 255).concat();
    let file = [&to_pages(&first, 1, 1).concat()[..], &long].concat();
    let mut decoder = decoder(&file);
    decode_part(&mut decoder);
    assert!(decoder.next_part().unwrap());
    decoder.seek(Frame::new(u64::MAX)).unwrap();
    assert!(matches!(decode_part(&mut decoder), (samples, None) if samples.is_empty()));
}

/// Streams that cannot be opened are after the first one. The decoder stays in its part, and the
/// next call skips them.
#[test]
fn next_stream_that_cannot_be_opened() {
    let other = page(FIRST_PAGE | LAST_PAGE, 5, 0, &[8], b"\x01vorbis\0");
    let without_metadata = page(
        FIRST_PAGE | LAST_PAGE,
        5,
        0,
        &[13],
        b"\x7FFLAC\x01\0\0\0fLaC",
    );
    let next = to_pages(&fixed_file(&[FIRST]), 6, 1).concat();
    for other in [other, without_metadata] {
        for next in [&[][..], &next] {
            let file = [OGG_I8, &other, next].concat();
            let mut decoder = decoder(&file);
            decoder.seek(Frame::new(3000)).unwrap();
            assert!(decoder.next_part().is_err());
            assert_eq!(decoder.position(), Frame::new(3000));
            let mut expected = Decoder::new(SliceReader::new(I8)).unwrap();
            expected.seek(Frame::new(3000)).unwrap();
            assert!(decode_part(&mut decoder).0 == decode_part(&mut expected).0);
            assert_eq!(decoder.next_part().unwrap(), !next.is_empty());
            if !next.is_empty() {
                assert_parts(&mut decoder, &[FIRST]);
            }
        }
    }
}

/// The first page of the second stream is missing or damaged. Its audio is not left out without an
/// error, and the third stream can still be decoded.
#[test]
fn missing_first_page() {
    let file = fixed_file(&[Part {
        block_sizes: &[16; 100],
        ..FIRST
    }]);
    let [first, second] = [1, 2].map(|serial| to_pages(&file, serial, 1));
    let last = to_pages(&fixed_file(&[FIRST]), 3, 1).concat();
    let mut damaged = second.clone();
    damaged[0][30] ^= 1;
    // A damaged page looks like the start of a stream.
    let mut wrong_flag = second.clone();
    wrong_flag[3][5] |= FIRST_PAGE;
    for (second, message) in [
        (&second[1..], "several streams"),
        (&damaged, "the checksum of an Ogg page does not match"),
        (&wrong_flag[1..], "several streams"),
        (
            &wrong_flag[3..],
            "the checksum of an Ogg page does not match",
        ),
    ] {
        for last in [&[][..], &last] {
            let file = [&first.concat()[..], &second.concat(), last].concat();
            let mut decoder = decoder(&file);
            let (samples, error) = decode_part(&mut decoder);
            assert_eq!(samples.len(), 1600);
            let error = error.unwrap().to_string();
            assert!(error.contains(message), "{error}");
            assert_eq!(decoder.next_part().unwrap(), !last.is_empty());
            if !last.is_empty() {
                assert_parts(&mut decoder, &[FIRST]);
            }
        }
    }
}

#[test]
fn invalid_first_pages() {
    let pages = to_pages(I8, 1, 255);
    let open = |file: &[u8]| {
        Decoder::new(SliceReader::new(file))
            .map(drop)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        open(&page(FIRST_PAGE, 1, 0, &[7], b"\x01vorbis")),
        "not a FLAC file"
    );
    let mut other_version = pages[0].clone();
    other_version[28 + 5] = 2;
    update_checksum(&mut other_version);
    let message = "the file is not supported: the version of FLAC in Ogg";
    assert_eq!(open(&other_version), message);
    let short = page(FIRST_PAGE, 1, 0, &[8], b"\x7FFLAC\x01\0\0");
    let message = "the file is invalid: the first Ogg packet is incomplete";
    assert_eq!(open(&short), message);
    for len in 4..pages[0].len() {
        let message = "the file is invalid: the first Ogg page is incomplete";
        assert_eq!(open(&pages[0][..len]), message, "{len} bytes");
    }
    let message = "the file is invalid: the first Ogg page is missing";
    let mut middle = pages[0].clone();
    middle[5] = 0;
    update_checksum(&mut middle);
    assert_eq!(open(&middle), message);
}
