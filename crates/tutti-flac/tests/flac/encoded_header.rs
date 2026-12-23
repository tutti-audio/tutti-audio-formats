//! Tests that compare each field of an encoded header with RFC 9639.

use md5::{Digest, Md5};
use tutti_buffers::{ChannelMap, I24, Interleaved};
use tutti_flac::{Encoder, encode};

use crate::{decode, discrete, spec, test_audio, test_samples};

#[test]
fn stream_info() {
    let file = encode(&test_audio::<I24>(spec(ChannelMap::STEREO), 5000)).unwrap();
    assert_eq!(&file[..4], b"fLaC");
    assert_eq!(file[4..8], [0x80, 0, 0, 34], "last metadata block");
    assert_eq!(file[8..12], [0x10, 0, 0x10, 0], "block sizes");
    let frame_len = |at: usize| u32::from_be_bytes([0, file[at], file[at + 1], file[at + 2]]);
    let (min, max) = (frame_len(12), frame_len(15));
    assert!(0 < min && min < max);
    assert_eq!((min + max) as usize, file.len() - 42, "two frames");
    let packed = u64::from_be_bytes(file[18..26].try_into().unwrap());
    assert_eq!(packed >> 44, 48_000, "sample rate");
    assert_eq!(packed >> 41 & 0b111, 2 - 1, "channels");
    assert_eq!(packed >> 36 & 0b11111, 24 - 1, "bits per sample");
    assert_eq!(packed & ((1 << 36) - 1), 5000, "samples");
    let bytes: Vec<u8> = test_samples::<I24>(ChannelMap::STEREO.channels(), 5000)
        .iter()
        .flat_map(|sample| sample.get().to_le_bytes()[..3].to_vec())
        .collect();
    assert_eq!(file[26..42], Md5::digest(bytes)[..], "checksum");
    assert_eq!(file[42..44], [0xFF, 0xF8], "frame with a fixed block size");
}

#[test]
fn vorbis_comment() {
    let encoder = Encoder::<i16>::new(spec(discrete(2))).unwrap();
    let header = encoder.header();
    let header = header.as_bytes();
    assert_eq!(header[4], 0, "not the last metadata block");
    assert_eq!(header[42], 0x84, "the last metadata block");
    assert_eq!(
        header[43..46],
        (header.len() as u32 - 46).to_be_bytes()[1..]
    );
    assert!(header.ends_with(b"\x01\0\0\0\x25\0\0\0WAVEFORMATEXTENSIBLE_CHANNEL_MASK=0x0"));
}

/// The length and the checksum are zero, which means that they are unknown.
#[test]
fn initial_header() {
    let mut encoder = Encoder::<i16>::new(spec(ChannelMap::MONO)).unwrap();
    let initial = encoder.header();
    assert_eq!(initial.as_bytes()[12..18], [0; 6]);
    assert_eq!(initial.as_bytes()[21] & 0xF, 0);
    assert_eq!(initial.as_bytes()[22..], [0; 20]);

    let samples = test_samples::<i16>(ChannelMap::MONO.channels(), 5000);
    let mut file = initial.as_bytes().to_vec();
    encoder
        .encode(Interleaved::mono(&samples), &mut file)
        .unwrap();
    assert_eq!(encoder.header(), initial);
    encoder.finish(&mut file);
    assert_eq!(decode(&file).info.samples, None);
    assert_eq!(decode(&file).samples.len(), 5000);
}
