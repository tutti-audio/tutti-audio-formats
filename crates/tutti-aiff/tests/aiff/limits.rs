//! Tests for the limits of the format and for mismatched blocks.

use tutti_aiff::{DecodeError, EncodeError, Encoder, Header, SpecError, decode, encode};
use tutti_buffers::{ChannelCount, ChannelMap, I24, Interleaved, InterleavedMut, SampleFormat};
use tutti_units::{Frame, Samples};

use crate::{discrete, read_u32, spec, test_audio, test_samples};

/// The maximum number of frames in a mono 16-bit file.
///
/// The size of the file includes 46 bytes of header and up to one padding byte, which leaves
/// `(2^31 - 1 - 47) / 2` frames.
const MONO_16_MAX: u64 = 1_073_741_800;

#[test]
fn max_frames() {
    let resume = |position| Encoder::<i16>::resume(spec(ChannelMap::MONO), Frame::new(position));
    let too_long = EncodeError::TooLong {
        max_frames: Frame::new(MONO_16_MAX),
    };
    assert_eq!(resume(MONO_16_MAX + 1).unwrap_err(), too_long);
    assert_eq!(resume(u64::MAX).unwrap_err(), too_long);

    let mut encoder = resume(MONO_16_MAX - 2).unwrap();
    let mut buf = Vec::new();
    assert_eq!(encoder.remaining_frames(), Samples::new(2));
    let result = encoder.encode(Interleaved::mono(&[1, 2, 3]), &mut buf);
    assert_eq!(result, Err(too_long));
    assert!(buf.is_empty(), "no bytes are written on error");
    encoder
        .encode(Interleaved::mono(&[1, 2]), &mut buf)
        .unwrap();
    let header = encoder.finish(&mut buf);
    assert_eq!(read_u32(header.as_bytes(), 4), 2_147_483_646, "FORM size");
}

/// Another 8-bit frame would fit, but not its padding byte.
#[test]
fn max_frames_leaves_room_for_padding() {
    let max_frames = Frame::new(2_147_483_600);
    let resume = |position| Encoder::<i8>::resume(spec(ChannelMap::MONO), position);
    assert!(resume(max_frames).is_ok());
    assert_eq!(
        resume(Frame::new(max_frames.get() + 1)).unwrap_err(),
        EncodeError::TooLong { max_frames }
    );
}

/// The padding byte of a finished file must be overwritten.
#[test]
fn resume_after_padding() {
    let mut file = encode(&test_audio::<i8>(spec(ChannelMap::MONO), 3)).unwrap();
    let mut encoder = Encoder::<i8>::resume(spec(ChannelMap::MONO), Frame::new(3)).unwrap();
    file.truncate(encoder.header().as_bytes().len() + 3);
    encoder.encode(Interleaved::mono(&[40]), &mut file).unwrap();
    let header = encoder.finish(&mut file);
    file[..54].copy_from_slice(header.as_bytes());

    let audio = decode(&file).unwrap().into_audio_buf::<i8>();
    let samples = audio.as_planes().plane(0).to_vec();
    assert_eq!(samples[..3], test_samples::<i8>(ChannelCount::MONO, 3));
    assert_eq!(samples[3..], [40]);
}

#[test]
fn resume_returns_same_header() {
    let file = encode(&test_audio::<I24>(spec(ChannelMap::STEREO), 10)).unwrap();
    let encoder = Encoder::<I24>::resume(spec(ChannelMap::STEREO), Frame::new(10)).unwrap();
    assert_eq!(encoder.header().as_bytes(), &file[..54]);
}

#[test]
fn header_while_encoding() {
    let mut encoder = Encoder::<i8>::new(spec(ChannelMap::MONO)).unwrap();
    let mut file = Vec::from(encoder.header());
    assert_eq!(Header::parse(&file).unwrap().frames(), Frame::ZERO);
    encoder
        .encode(Interleaved::mono(&[1, 2, 3]), &mut file)
        .unwrap();
    file[..54].copy_from_slice(encoder.header().as_bytes());
    assert_eq!(Header::parse(&file).unwrap().frames(), Frame::new(3));
}

/// The number of channels is stored as an `i16`.
#[test]
fn max_channels() {
    assert!(Encoder::<i16>::new(spec(discrete(0x7FFF))).is_ok());
    assert_eq!(
        Encoder::<i16>::new(spec(discrete(0x8000))).err(),
        Some(SpecError::TooManyChannels(ChannelCount::from(0x8000)))
    );
    assert_eq!(
        Encoder::<i16>::new(spec(ChannelMap::EMPTY)).err(),
        Some(SpecError::NoChannels)
    );
}

#[test]
fn block_shape_mismatch() {
    let mismatch = (ChannelCount::STEREO, ChannelCount::MONO);
    let mut encoder = Encoder::<i16>::new(spec(ChannelMap::STEREO)).unwrap();
    assert_eq!(
        encoder.encode(Interleaved::mono(&[1, 2]), &mut Vec::new()),
        Err(EncodeError::ChannelCountMismatch {
            expected: mismatch.0,
            found: mismatch.1
        })
    );

    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 2)).unwrap();
    let header = Header::parse(&file).unwrap();
    assert_eq!(
        header.decoder::<f32>().err(),
        Some(DecodeError::SampleFormatMismatch {
            expected: SampleFormat::F32,
            found: SampleFormat::I16
        })
    );
    let decoder = header.decoder::<i16>().unwrap();
    let mut block = [7i16; 2];
    assert_eq!(
        decoder.decode(Frame::ZERO, &file[54..58], InterleavedMut::mono(&mut block)),
        Err(DecodeError::ChannelCountMismatch {
            expected: mismatch.0,
            found: mismatch.1
        })
    );
    let stereo = InterleavedMut::new(&mut block, ChannelCount::STEREO).unwrap();
    assert_eq!(
        decoder.decode(Frame::ZERO, &file[54..57], stereo),
        Err(DecodeError::LengthMismatch {
            expected: 4,
            found: 3
        })
    );
    assert_eq!(block, [7, 7], "the block is unchanged on error");
}
