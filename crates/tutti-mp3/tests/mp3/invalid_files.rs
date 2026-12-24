//! Tests of files that are damaged, incomplete, or not supported.

use tutti_mp3::{DecodeError, Decoder, SliceReader};

use crate::frame::{Format, LONG, Mode, Random, SHORT, update_checksum};
use crate::{LOW_RATE, STEREO, VARIABLE_RATE, decode, decode_with};

/// Decodes a file that has an error, and returns the samples before it.
///
/// Decoding again returns the same error.
#[track_caller]
fn decode_invalid(file: &[u8]) -> (Vec<f32>, DecodeError) {
    let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
    let (samples, error) = decode_with(&mut decoder, 500);
    let error = error.expect("the file has an error");
    let position = decoder.position();
    for _ in 0..3 {
        let (rest, next_error) = decode_with(&mut decoder, 500);
        assert!(rest.is_empty());
        assert_eq!(next_error.unwrap().to_string(), error.to_string());
        assert_eq!(decoder.position(), position);
    }
    (samples, error)
}

/// Asserts that a file has an error with the message `expected`, and that `valid_count` frames of
/// `file` before it are decoded.
#[track_caller]
fn assert_invalid(file: &[u8], valid: &[f32], expected: &str) {
    let (samples, error) = decode_invalid(file);
    assert_eq!(error.to_string(), expected);
    assert!(samples == valid);
}

#[test]
fn other_formats() {
    for file in [
        &b""[..],
        b"\xFF",
        b"RIFF\0\0\0\0WAVE",
        &[0; 1000],
        &[0xFF; 1000],
    ] {
        assert!(matches!(
            Decoder::new(SliceReader::new(file)),
            Err(DecodeError::NotMp3)
        ));
    }
    // Layer II.
    let mut file = Format::DEFAULT.random_file(3);
    for frame in file.chunks_mut(Format::DEFAULT.frame_len()) {
        frame[1] = 0xFD;
    }
    assert!(matches!(
        Decoder::new(SliceReader::new(&file)),
        Err(DecodeError::Unsupported("the file is not Layer III"))
    ));
}

/// Cutting a file at any position returns the frames before it, and then an error.
#[test]
fn incomplete_files() {
    for file in [STEREO, VARIABLE_RATE, LOW_RATE] {
        let expected = decode(file);
        let mut previous_len = 0;
        for len in (500..file.len() - 1).step_by(101) {
            let (samples, error) = decode_invalid(&file[..len]);
            assert!(samples.len() >= previous_len);
            // The samples that the encoder added at the end are not removed.
            let common = samples.len().min(expected.len());
            assert!(samples[..common] == expected[..common]);
            previous_len = samples.len();
            let channel_count = if file == STEREO { 2 } else { 1 };
            let DecodeError::UnexpectedEnd { found } = error else {
                panic!("{error}");
            };
            assert_eq!(found.get() as usize * channel_count, samples.len());
            let decoder = Decoder::new(SliceReader::new(&file[..len])).unwrap();
            assert_eq!(decoder.frames(), None);
        }
        assert!(previous_len > expected.len() * 9 / 10);
    }
}

#[test]
fn incomplete_frame() {
    let format = Format::DEFAULT;
    let file = format.random_file(4);
    let expected = decode(&file);
    for len in [1, 3, 4, 40, format.frame_len() - 1] {
        let (samples, error) = decode_invalid(&file[..3 * format.frame_len() + len]);
        assert!(samples == expected[..3 * 2304]);
        assert!(matches!(error, DecodeError::UnexpectedEnd { .. }));
    }
}

/// The samples that an encoder added at the end of the first part are removed.
#[test]
fn files_with_several_parts() {
    let expected = decode(STEREO);
    let message = "the file is not supported: the file has more than one part";
    let lyrics = b"LYRICSBEGININD0000210000021LYRICS200".to_vec();
    let mut id3v1 = b"TAG".to_vec();
    id3v1.resize(128, 0);
    for separator in [vec![], vec![0; 100]] {
        assert_invalid(&[STEREO, &separator, STEREO].concat(), &expected, message);
    }
    // The second part has no tag, but there are more frames than the first one states.
    assert_invalid(&[STEREO, &STEREO[417..]].concat(), &expected, message);
    // Tags that are only allowed at the end of a file, and one whose size is wrong.
    let message = "the file is invalid: there is no frame after another one";
    for separator in [
        [lyrics, id3v1].concat(),
        b"ID3\x04\0\0\x7F\x7F\x7F\x7F".to_vec(),
    ] {
        assert_invalid(&[STEREO, &separator, STEREO].concat(), &expected, message);
    }
    // The first part has no tag.
    let first = Format::DEFAULT.random_file(3);
    assert_invalid(
        &[&first, STEREO].concat(),
        &decode(&first),
        "the file is not supported: the file has more than one part",
    );
}

/// Tags with a wrong size do not contain the audio before them.
#[test]
fn tags_with_wrong_size() {
    let audio = Format::DEFAULT.random_file(6);
    let expected = decode(&audio);
    let mut ape = b"APETAGEX".to_vec();
    for number in [2000_u32, 1000, 0, 0x8000_0000, 0, 0] {
        ape.extend(number.to_le_bytes());
    }
    let id3v2 = b"3DI\x04\0\x10\0\0\x07\0".to_vec();
    for tag in [b"001000LYRICS200".to_vec(), ape, id3v2] {
        assert_invalid(
            &[&audio[..], &tag].concat(),
            &expected,
            "the file is invalid: there is no frame after another one",
        );
    }
}

/// An empty tag is invalid, because the size of an APE tag contains its footer.
#[test]
fn empty_tag() {
    let expected = decode(STEREO);
    let tag = [&b"APETAGEX"[..], &[0; 24]].concat();
    assert!(matches!(
        Decoder::new(SliceReader::new(&tag)),
        Err(DecodeError::NotMp3)
    ));
    assert!(decode(&[&tag, STEREO].concat()) == expected);
    for end in [&[][..], STEREO] {
        assert_invalid(
            &[STEREO, &tag, end].concat(),
            &expected,
            "the file is invalid: there is no frame after another one",
        );
    }
}

/// An invalid frame before the first sample that is returned.
#[test]
fn invalid_frame_in_start_padding() {
    let mut file = VARIABLE_RATE.to_vec();
    let tag = file.windows(4).position(|name| name == b"Xing").unwrap();
    // The number of samples to remove at the start is the largest one.
    let paddings = &mut file[tag + 120 + 21..];
    paddings[0] = 0xFF;
    paddings[1] |= 0xF0;
    let first = (tag + 100..)
        .find(|&start| file[start..][..2] == [0xFF, 0xF3])
        .unwrap();
    // The size of the data and the number of pairs.
    set_bits(&mut file[first + 4..], 9, 21, u32::MAX);
    let (samples, error) = decode_invalid(&file);
    assert!(samples.is_empty());
    assert!(matches!(error, DecodeError::InvalidData(_)));
}

#[test]
fn format_changes() {
    let format = Format::DEFAULT;
    let first = format.random_file(2);
    let expected = decode(&first);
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
        let file = [first.clone(), changed.random_file(2)].concat();
        assert_invalid(
            &file,
            &expected,
            "the file is not supported: the sample rate, the channel count or the version changes",
        );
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

#[test]
fn data_between_frames() {
    let format = Format::DEFAULT;
    let first = format.random_file(2);
    let expected = decode(&first);
    let single = format.random_file(1);
    assert_invalid(
        &[&single, &b"other data"[..]].concat(),
        &decode(&single),
        "the file is invalid: there is no frame after another one",
    );
    let file = [&first, &b"text"[..], &first].concat();
    assert_invalid(
        &file,
        &expected,
        "the file is invalid: there is no frame after another one",
    );
}

/// A change of any bit that the checksum covers is found.
#[test]
fn wrong_checksums() {
    let format = Format {
        has_checksum: true,
        ..Format::DEFAULT
    };
    let file = format.random_file(3);
    let frame_len = format.frame_len();
    let expected = decode(&file);
    for bit in 0..(2 + format.side_info_len()) * 8 {
        let mut file = file.clone();
        file[frame_len + 4 + bit / 8] ^= 1 << (bit % 8);
        assert_invalid(
            &file,
            &expected[..2304],
            "the file is invalid: a frame has the wrong checksum",
        );
    }
}

/// Changes the configuration of the second of three frames.
///
/// The checksum is updated, so that only the change is invalid.
#[track_caller]
fn assert_configuration_is_invalid(format: Format, expected: &str, change: impl Fn(&mut [u8])) {
    let format = Format {
        has_checksum: true,
        ..format
    };
    let mut file = format.random_file(3);
    let valid = decode(&file[..format.frame_len()]);
    let frame = &mut file[format.frame_len()..][..format.frame_len()];
    change(&mut frame[6..]);
    update_checksum(frame, format.side_info_len());
    assert_invalid(&file, &valid, expected);
}

fn set_bits(bytes: &mut [u8], start: usize, len: usize, value: u32) {
    for index in 0..len {
        let bit = start + index;
        let mask = 0x80 >> (bit % 8);
        if value >> (len - 1 - index) & 1 == 1 {
            bytes[bit / 8] |= mask;
        } else {
            bytes[bit / 8] &= !mask;
        }
    }
}

#[test]
fn invalid_configurations() {
    let format = Format {
        mode: Mode::Mono,
        ..Format::DEFAULT
    };
    // The first granule starts after the position of the data, the private bits and the reuse of
    // scale factors.
    let start = 9 + 5 + 4;
    assert_configuration_is_invalid(
        format,
        "the file is invalid: a granule has too many values",
        |bytes| set_bits(bytes, start + 12, 9, 289),
    );
    assert_configuration_is_invalid(
        format,
        "the file is invalid: a granule has an invalid block type",
        |bytes| set_bits(bytes, start + 33, 3, 0b100),
    );
    let format = Format {
        bit_rate: 1,
        ..format
    };
    assert_configuration_is_invalid(
        format,
        "the file is invalid: a granule is incomplete",
        |bytes| set_bits(bytes, start, 12, 4095),
    );
}

/// The bands of these blocks are not defined.
#[test]
fn mixed_blocks_at_8_khz() {
    let format = Format {
        version: 3,
        rate: 2,
        mode: Mode::Mono,
        block_types: &[SHORT],
        ..Format::DEFAULT
    };
    assert_configuration_is_invalid(
        format,
        "the file is invalid: a granule has a mixed block at 8 kHz",
        // The flag follows the start of the data, a private bit, 38 other bits, and the type.
        |bytes| set_bits(bytes, 8 + 1 + 38 + 1 + 2, 1, 1),
    );
}

/// Files with random changes return an error or samples, but do not panic.
#[test]
fn random_changes() {
    let mut random = Random(7);
    let mixed = Format {
        mode: Mode::MidSideAndIntensity,
        block_types: &[LONG, SHORT],
        has_mixed_blocks: true,
        ..Format::DEFAULT
    };
    let files = [STEREO.to_vec(), LOW_RATE.to_vec(), mixed.random_file(4)];
    for round in 0..600 {
        let mut file = files[round % files.len()].clone();
        for _ in 0..=random.below(6) {
            let index = random.below(file.len() as u32) as usize;
            file[index] = random.below(256) as u8;
        }
        let Ok(mut decoder) = Decoder::new(SliceReader::new(&file)) else {
            continue;
        };
        let frames = decoder.frames();
        let (_, error) = decode_with(&mut decoder, 1000);
        match error {
            None => assert_eq!(Some(decoder.position()), frames),
            Some(error) => {
                let (rest, next_error) = decode_with(&mut decoder, 1000);
                assert!(rest.is_empty());
                assert_eq!(next_error.unwrap().to_string(), error.to_string());
            }
        }
    }
}
