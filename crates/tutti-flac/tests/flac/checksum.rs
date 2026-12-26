//! Tests of the checksum of all samples (RFC 9639, section 8.2).

use md5::{Digest, Md5};
use tutti_buffers::{AudioBuf, ChannelCount, ChannelMap, I24, Interleaved, Origin, PlanesBuf};
use tutti_flac::{DecodeError, Decoder, FlacSample, SliceReader, encode};
use tutti_units::Frame;

use crate::decode_blocks::decode_block;
use crate::parts::{FIRST, OTHERS, decode_part, fixed_file};
use crate::{discrete, interleave, spec, test_audio};

/// The position of the checksum in a file.
const CHECKSUM: core::ops::Range<usize> = 26..42;

fn decoder(file: &[u8]) -> Decoder<SliceReader<'_>> {
    Decoder::new(SliceReader::new(file)).unwrap()
}

/// The files were created with `flac`.
#[test]
fn files_of_flac() {
    let files: [&[u8]; 7] = [
        include_bytes!("../data/i8.flac"),
        include_bytes!("../data/i12.flac"),
        include_bytes!("../data/i16.flac"),
        include_bytes!("../data/i24.flac"),
        include_bytes!("../data/i32.flac"),
        include_bytes!("../data/ogg_i8.ogg"),
        include_bytes!("../data/cue_sheet.flac"),
    ];
    for file in files {
        decoder(file).verify_checksum().unwrap();
    }
}

fn check_encoded<S: FlacSample>() {
    for channels in [ChannelMap::MONO, discrete(3)] {
        for frames in [0, 1, 4096, 10_000] {
            let file = encode(&test_audio::<S>(spec(channels), frames)).unwrap();
            decoder(&file).verify_checksum().unwrap();
        }
    }
}

#[test]
fn encoded_files() {
    check_encoded::<i8>();
    check_encoded::<i16>();
    check_encoded::<I24>();
    check_encoded::<i32>();
}

#[test]
fn wrong_checksum() {
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 5000);
    let valid = encode(&audio).unwrap();
    for index in CHECKSUM {
        let mut file = valid.clone();
        file[index] ^= 1;
        let mut decoder = decoder(&file);
        let error = decoder.verify_checksum().unwrap_err();
        assert!(matches!(error, DecodeError::ChecksumMismatch));
        // The samples can still be decoded.
        assert_eq!(
            decode_block::<i16>(&mut decoder, 5000).unwrap(),
            interleave(&audio)
        );
    }
    let mut file = valid;
    file[CHECKSUM].fill(0);
    let error = decoder(&file).verify_checksum().unwrap_err();
    assert!(matches!(error, DecodeError::MissingChecksum));
}

/// Returns stereo audio in which every sample is different, so that no other frame has the same
/// ones.
fn different_samples() -> (Vec<i16>, AudioBuf<i16>) {
    let samples: Vec<i16> = (-10_000..10_000).collect();
    let block = Interleaved::new(&samples, ChannelCount::STEREO).unwrap();
    let planes = PlanesBuf::from_interleaved(block);
    let audio = AudioBuf::from_parts(planes, spec(ChannelMap::STEREO), Origin::Stated).unwrap();
    (samples, audio)
}

/// Decoding continues with the next samples, also if seeking would find those of an appended file,
/// or if a later frame is damaged or missing.
#[test]
fn decode_after_verifying_an_unusual_file() {
    let (samples, audio) = different_samples();
    let file = encode(&audio).unwrap();
    let silence = test_audio::<i16>(spec(ChannelMap::STEREO), 60_000);
    let appended = [&file[..], &encode(&silence).unwrap()].concat();
    let mut damaged = file.clone();
    *damaged.last_mut().unwrap() ^= 1;
    let incomplete = file[..file.len() - 1].to_vec();
    for (file, is_valid) in [(appended, true), (damaged, false), (incomplete, false)] {
        for start in [0, 10, 4096, 5000] {
            let mut decoder = decoder(&file);
            decode_block::<i16>(&mut decoder, start).unwrap();
            assert_eq!(decoder.verify_checksum().is_ok(), is_valid);
            assert_eq!(decoder.position(), Frame::new(start as u64));
            assert_eq!(
                decode_block::<i16>(&mut decoder, 3000).unwrap(),
                samples[start * 2..][..6000]
            );
        }
    }
}

/// The position stays the same in and between frames, and at the end.
#[test]
fn position() {
    let (samples, audio) = different_samples();
    let file = encode(&audio).unwrap();
    for start in [0, 1, 4096, 5000, 10_000, 10_001] {
        let mut decoder = decoder(&file);
        decoder.seek(Frame::new(start as u64)).unwrap();
        for index in 0..3 {
            decoder.verify_checksum().unwrap();
            let start = if start < 10_000 {
                start + index * 10
            } else {
                start
            };
            assert_eq!(decoder.position(), Frame::new(start as u64));
            let expected = samples.get(start * 2..).unwrap_or_default();
            let expected = &expected[..expected.len().min(20)];
            assert_eq!(decode_block::<i16>(&mut decoder, 10).unwrap(), expected);
        }
    }
}

/// Data after the last frame, such as a tag, is not a part of the samples.
#[test]
fn data_after_the_last_frame() {
    let mut file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 100)).unwrap();
    file.extend_from_slice(&[b'T'; 128]);
    decoder(&file).verify_checksum().unwrap();
}

#[test]
fn damaged_files() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 10_000)).unwrap();
    let mut damaged = file.clone();
    let middle = file.len() / 2;
    damaged[middle] ^= 1;
    let error = decoder(&damaged).verify_checksum().unwrap_err();
    assert!(matches!(error, DecodeError::InvalidData(_)), "{error}");
    let error = decoder(&file[..file.len() - 1])
        .verify_checksum()
        .unwrap_err();
    let DecodeError::UnexpectedEnd { expected, found } = error else {
        panic!("{error}");
    };
    assert_eq!((expected.get(), found.get()), (10_000, 8192));
}

/// The checksum includes the samples of all parts, with the sample size of each part.
#[test]
fn several_parts() {
    let parts = [[FIRST].as_slice(), &OTHERS].concat();
    let mut file = fixed_file(&parts);
    let mut checksum = Md5::new();
    for part in &parts {
        let bytes_per_sample = part.bits_per_sample.1.div_ceil(8) as usize;
        for sample in part.expected() {
            checksum.update(&sample.to_le_bytes()[4 - bytes_per_sample..]);
        }
    }
    file[CHECKSUM].copy_from_slice(&checksum.finalize());
    let mut decoder = decoder(&file);
    for index in 0..parts.len() {
        decoder.verify_checksum().unwrap();
        assert_eq!(decoder.position(), Frame::ZERO);
        let mut other = decoder.with_reader(SliceReader::new(&file)).unwrap();
        other.verify_checksum().unwrap();
        let (samples, _) = decode_part(&mut decoder);
        assert_eq!(samples, parts[index].expected());
        let position = decoder.position();
        decoder.verify_checksum().unwrap();
        assert_eq!(decoder.position(), position);
        assert_eq!(decoder.next_part().unwrap(), index + 1 < parts.len());
    }
    // The positions in errors count from the start of the file.
    let mut decoder = self::decoder(&file[..file.len() - 1]);
    decode_part(&mut decoder);
    assert!(decoder.next_part().unwrap());
    let error = decoder.verify_checksum().unwrap_err();
    let DecodeError::UnexpectedEnd { expected, found } = error else {
        panic!("{error}");
    };
    assert_eq!((expected.get(), found.get()), (176, 160));
    assert_eq!(decode_part(&mut decoder).0, parts[1].expected());
}
