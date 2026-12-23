//! Tests that compare each field of an encoded header with the WAV specification.

use tutti_buffers::{ChannelMap, I24, Sample, SoundSystem};
use tutti_wav::{WavSample, encode};

use crate::{read_u16, read_u32, spec, test_audio};

/// The bytes after the first byte of `KSDATAFORMAT_SUBTYPE_PCM` and
/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`.
const STANDARD_GUID_SUFFIX: [u8; 15] = [
    0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71,
];

#[test]
fn plain_pcm_header() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 5)).unwrap();
    assert_eq!(&file[0..4], b"RIFF");
    assert_eq!(read_u32(&file, 4), 36 + 5 * 4, "RIFF size");
    assert_eq!(&file[8..16], b"WAVEfmt ");
    assert_eq!(read_u32(&file, 16), 16, "fmt size");
    assert_eq!(read_u16(&file, 20), 1, "PCM");
    assert_eq!(read_u16(&file, 22), 2, "channels");
    assert_eq!(read_u32(&file, 24), 48_000, "rate");
    assert_eq!(read_u32(&file, 28), 48_000 * 4, "bytes per second");
    assert_eq!(read_u16(&file, 32), 4, "frame bytes");
    assert_eq!(read_u16(&file, 34), 16, "bits");
    assert_eq!(&file[36..40], b"data");
    assert_eq!(read_u32(&file, 40), 5 * 4, "data size");
    assert_eq!(file.len(), 44 + 5 * 4);
}

#[track_caller]
fn check_extensible_header<S: WavSample>(map: impl Into<ChannelMap>, mask: u32, subtype: u8) {
    let map = map.into();
    let file = encode(&test_audio::<S>(spec(map), 4)).unwrap();
    let bits = S::BITS as u16;
    assert_eq!(read_u32(&file, 16), 40, "fmt size");
    assert_eq!(read_u16(&file, 20), 0xFFFE, "WAVE_FORMAT_EXTENSIBLE");
    assert_eq!(read_u16(&file, 34), bits, "container bits");
    assert_eq!(read_u16(&file, 36), 22, "extension size");
    assert_eq!(read_u16(&file, 38), bits, "valid bits");
    assert_eq!(read_u32(&file, 40), mask, "speaker mask");
    assert_eq!(file[44], subtype, "sub-format");
    assert_eq!(file[45..60], STANDARD_GUID_SUFFIX, "sub-format");
    let data = 4 * map.channels().count() as u32 * u32::from(bits / 8);
    let mut at = 60;
    if S::IS_FLOAT {
        assert_eq!(&file[60..64], b"fact");
        assert_eq!(read_u32(&file, 64), 4, "fact size");
        assert_eq!(read_u32(&file, 68), 4, "frames");
        at = 72;
    }
    assert_eq!(&file[at..at + 4], b"data");
    assert_eq!(read_u32(&file, at + 4), data, "data size");
    assert_eq!(read_u32(&file, 4) as usize, file.len() - 8, "RIFF size");
    assert_eq!(file.len(), at + 8 + data as usize);
}

#[test]
fn extensible_header() {
    check_extensible_header::<i16>(SoundSystem::Quad, 0x33, 1);
    check_extensible_header::<I24>(SoundSystem::Surround51, 0x60F, 1);
    check_extensible_header::<i32>(ChannelMap::STEREO, 0x3, 1);
    check_extensible_header::<f32>(ChannelMap::MONO, 0x4, 3);
    check_extensible_header::<f64>(ChannelMap::STEREO, 0x3, 3);
}

/// The padding byte is included in the RIFF size but not in the size of the `data` chunk.
#[test]
fn odd_length_data_is_padded() {
    let file = encode(&test_audio::<u8>(spec(ChannelMap::MONO), 3)).unwrap();
    assert_eq!(read_u32(&file, 40), 3);
    assert_eq!(read_u32(&file, 4), 36 + 4);
    assert_eq!(file.len(), 48);
    assert_eq!(file[47], 0);
}

#[test]
fn eight_bit_samples_are_unsigned() {
    let silence =
        tutti_buffers::AudioBuf::from_mono(tutti_units::SampleRate::HZ_48000, &[u8::SILENCE; 2]);
    assert_eq!(encode(&silence).unwrap()[44..], [0x80, 0x80]);
}
