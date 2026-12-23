//! Tests that compare each field of an encoded header with the AIFF specification.

use tutti_aiff::{Encoder, encode};
use tutti_buffers::{ChannelMap, I24, SignalSpec, SoundSystem};
use tutti_units::SampleRate;

use crate::{read_u16, read_u32, spec, test_audio};

/// The sample rate of the specification's example file: 44100 Hz.
const RATE_44100: [u8; 10] = [0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0];

#[test]
fn integer_header() {
    let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_44100);
    let file = encode(&test_audio::<i16>(spec, 5)).unwrap();
    assert_eq!(&file[0..4], b"FORM");
    assert_eq!(read_u32(&file, 4) as usize, file.len() - 8, "FORM size");
    assert_eq!(&file[8..16], b"AIFFCOMM");
    assert_eq!(read_u32(&file, 16), 18, "COMM size");
    assert_eq!(read_u16(&file, 20), 2, "channels");
    assert_eq!(read_u32(&file, 22), 5, "frames");
    assert_eq!(read_u16(&file, 26), 16, "bits per sample");
    assert_eq!(file[28..38], RATE_44100, "sample rate");
    assert_eq!(&file[38..42], b"SSND");
    assert_eq!(read_u32(&file, 42), 8 + 5 * 4, "SSND size");
    assert_eq!(read_u32(&file, 46), 0, "offset");
    assert_eq!(read_u32(&file, 50), 0, "block size");
    assert_eq!(file.len(), 54 + 5 * 4);
}

#[test]
fn float_header() {
    let file = encode(&test_audio::<f32>(spec(ChannelMap::MONO), 5)).unwrap();
    assert_eq!(read_u32(&file, 4) as usize, file.len() - 8, "FORM size");
    assert_eq!(&file[8..16], b"AIFCFVER");
    assert_eq!(read_u32(&file, 16), 4, "FVER size");
    assert_eq!(read_u32(&file, 20), 2_726_318_400, "AIFF-C version");
    assert_eq!(&file[24..28], b"COMM");
    assert_eq!(read_u32(&file, 28), 44, "COMM size");
    assert_eq!(read_u16(&file, 38), 32, "bits per sample");
    assert_eq!(&file[50..76], b"fl32\x1532-bit floating point");
    assert_eq!(&file[76..80], b"SSND");
}

/// The padding byte is included in the size of the file but not in the size of the `SSND` chunk.
#[test]
fn odd_length_data_is_padded() {
    let file = encode(&test_audio::<i8>(spec(ChannelMap::MONO), 3)).unwrap();
    assert_eq!(read_u32(&file, 42), 8 + 3);
    assert_eq!(read_u32(&file, 4) as usize, file.len() - 8);
    assert_eq!(file.len(), 54 + 4);
    assert_eq!(file[57], 0);
}

/// The labels of Apple's `CAFChannelLabel` enumeration, in the order of the channels.
#[test]
fn channel_layout_chunk() {
    let encoder = Encoder::<I24>::new(spec(SoundSystem::Surround71)).unwrap();
    let header = encoder.header();
    let header = header.as_bytes();
    assert_eq!(&header[38..42], b"CHAN");
    assert_eq!(read_u32(header, 42), 12 + 8 * 20, "CHAN size");
    assert_eq!(read_u32(header, 46), 0, "layout tag");
    assert_eq!(read_u32(header, 50), 0, "speaker mask");
    assert_eq!(read_u32(header, 54), 8, "channel descriptions");
    let labels: Vec<u32> = (0..8).map(|i| read_u32(header, 58 + i * 20)).collect();
    assert_eq!(labels, [1, 2, 3, 4, 10, 11, 5, 6]);
}
