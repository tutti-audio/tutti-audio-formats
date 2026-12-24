//! Tests for the limits of the format and for mismatched blocks.

use tutti_buffers::{ChannelCount, ChannelMap, I24, Interleaved, InterleavedMut, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};
use tutti_wav::{DecodeError, EncodeError, Encoder, Header, SpecError, decode, encode};

use crate::{discrete, read_u32, spec, test_audio, test_samples};

/// The maximum number of frames in a mono 16-bit file.
///
/// The RIFF size includes 36 bytes of header and up to one padding byte, which leaves
/// `(2^32 - 1 - 37) / 2` frames.
const MONO_16_MAX: u64 = 2_147_483_629;

#[test]
fn max_frames() {
    let at = |frame| Encoder::<i16>::resume(spec(ChannelMap::MONO), Frame::new(frame));
    let too_long = EncodeError::TooLong {
        max_frames: Frame::new(MONO_16_MAX),
    };
    assert_eq!(at(MONO_16_MAX + 1).unwrap_err(), too_long);
    assert_eq!(at(u64::MAX).unwrap_err(), too_long);

    let mut encoder = at(MONO_16_MAX - 2).unwrap();
    let mut buf = Vec::new();
    assert_eq!(encoder.remaining_frames(), Samples::new(2));
    let three = encoder.encode(Interleaved::mono(&[1, 2, 3]), &mut buf);
    assert_eq!(three, Err(too_long));
    assert!(buf.is_empty(), "no bytes are written on error");
    assert_eq!(encoder.position(), Frame::new(MONO_16_MAX - 2));

    encoder
        .encode(Interleaved::mono(&[1, 2]), &mut buf)
        .unwrap();
    assert_eq!(encoder.remaining_frames(), Samples::ZERO);
    let header = encoder.finish(&mut buf);
    assert_eq!(read_u32(header.as_bytes(), 40), 4_294_967_258, "data size");
    assert_eq!(read_u32(header.as_bytes(), 4), 4_294_967_294, "RIFF size");
}

/// The padding byte of a finished file must be overwritten.
#[test]
fn resume_after_padding() {
    let mut file = encode(&test_audio::<u8>(spec(ChannelMap::MONO), 3)).unwrap();
    let mut encoder = Encoder::<u8>::resume(spec(ChannelMap::MONO), Frame::new(3)).unwrap();
    file.truncate(encoder.header().as_bytes().len() + 3);
    encoder.encode(Interleaved::mono(&[40]), &mut file).unwrap();
    let header = encoder.finish(&mut file);
    file[..44].copy_from_slice(header.as_bytes());

    let audio = decode(&file).unwrap().into_audio_buf::<u8>();
    let samples = audio.as_planes().plane(0).to_vec();
    assert_eq!(samples[..3], test_samples::<u8>(ChannelCount::MONO, 3));
    assert_eq!(samples[3..], [40]);
}

/// Another 8-bit frame would fit, but its padding byte would not.
#[test]
fn max_frames_with_padding() {
    const MONO_8_MAX: u64 = 4_294_967_258; // 2^32 - 1 - 36 - 1
    let at = |frame| Encoder::<u8>::resume(spec(ChannelMap::MONO), Frame::new(frame));
    assert!(at(MONO_8_MAX).is_ok());
    assert_eq!(
        at(MONO_8_MAX + 1).unwrap_err(),
        EncodeError::TooLong {
            max_frames: Frame::new(MONO_8_MAX)
        }
    );
}

#[test]
fn resume_returns_same_header() {
    let file = encode(&test_audio::<I24>(spec(ChannelMap::STEREO), 10)).unwrap();
    let resumed = Encoder::<I24>::resume(spec(ChannelMap::STEREO), Frame::new(10)).unwrap();
    assert_eq!(resumed.header().as_bytes(), &file[..68]);
}

#[test]
fn header_while_encoding() {
    let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    assert_eq!(Header::parse(&file).unwrap().frames(), Frame::ZERO);
    encoder
        .encode(Interleaved::mono(&[1, 2, 3]), &mut file)
        .unwrap();
    let header = encoder.header();
    file[..44].copy_from_slice(header.as_bytes());
    assert_eq!(read_u32(&file, 4) as usize, file.len() - 8);
    assert_eq!(Header::parse(&file).unwrap().frames(), Frame::new(3));
}

#[test]
fn invalid_sample_rates() {
    for hz in [0.4, 47_952.047, 4_294_967_296.0] {
        let rate = SampleRate::new(hz).unwrap();
        assert_eq!(
            Encoder::<i16>::new(SignalSpec::new(ChannelMap::MONO, rate)).err(),
            Some(SpecError::InvalidSampleRate(rate))
        );
    }
}

/// The number of bytes per second is stored as a `u32`.
#[test]
fn max_byte_rate() {
    let at = |hz| SignalSpec::new(ChannelMap::MONO, SampleRate::from_hz(hz).unwrap());
    let header = Encoder::<i16>::new(at(0x7FFF_FFFF)).unwrap().header();
    assert_eq!(read_u32(header.as_bytes(), 28), 0xFFFF_FFFE);
    assert_eq!(
        Encoder::<i16>::new(at(0x8000_0000)).err(),
        Some(SpecError::ByteRateTooHigh)
    );
}

/// The number of bytes per frame is stored as a `u16`.
#[test]
fn max_channels() {
    assert!(Encoder::<i16>::new(spec(discrete(32_767))).is_ok());
    assert_eq!(
        Encoder::<i16>::new(spec(discrete(32_768))).err(),
        Some(SpecError::TooManyChannels(ChannelCount::from(32_768)))
    );
    assert_eq!(
        Encoder::<i16>::new(spec(ChannelMap::EMPTY)).err(),
        Some(SpecError::NoChannels)
    );
}

#[test]
fn block_shape_mismatch() {
    let mut encoder = Encoder::<i16>::new(spec(ChannelMap::STEREO)).unwrap();
    let mut buf = Vec::new();
    assert_eq!(
        encoder.encode(Interleaved::mono(&[1, 2]), &mut buf),
        Err(EncodeError::ChannelCountMismatch {
            expected: ChannelCount::STEREO,
            found: ChannelCount::MONO
        })
    );
    assert_eq!(encoder.position(), Frame::ZERO);

    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 2)).unwrap();
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    let mut block = [7i16; 2];
    assert_eq!(
        decoder.decode(Frame::ZERO, &file[44..48], InterleavedMut::mono(&mut block)),
        Err(DecodeError::ChannelCountMismatch {
            expected: ChannelCount::STEREO,
            found: ChannelCount::MONO
        })
    );
    let stereo = InterleavedMut::new(&mut block, ChannelCount::STEREO).unwrap();
    assert_eq!(
        decoder.decode(Frame::ZERO, &file[44..47], stereo),
        Err(DecodeError::LengthMismatch {
            expected: 4,
            found: 3
        })
    );
    assert_eq!(block, [7, 7], "the block is unchanged on error");
}
