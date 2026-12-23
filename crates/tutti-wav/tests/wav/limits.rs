//! What the 32-bit sizes and the fields of a header bound.

use tutti_buffers::{ChannelCount, ChannelMap, I24, Interleaved, InterleavedMut, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};
use tutti_wav::{DecodeError, EncodeError, Encoder, Header, SpecError, encode};

use crate::{audio, discrete, spec, u32_at};

/// Mono 16-bit: the RIFF size is 36 bytes of header, the samples and a byte of padding at most,
/// so `(2^32 - 1 - 37) / 2` frames.
const MONO_16_MAX: u64 = 2_147_483_629;

#[test]
fn a_file_ends_where_its_sizes_do() {
    let at = |frame| Encoder::<i16>::resume(spec(ChannelMap::MONO), Frame::new(frame));
    let too_long = EncodeError::TooLong {
        max: Frame::new(MONO_16_MAX),
    };
    assert_eq!(at(MONO_16_MAX + 1).unwrap_err(), too_long);
    assert_eq!(at(u64::MAX).unwrap_err(), too_long);

    let mut encoder = at(MONO_16_MAX - 2).unwrap();
    let mut out = Vec::new();
    assert_eq!(encoder.remaining(), Samples::new(2));
    let three = encoder.encode(Interleaved::mono(&[1, 2, 3]), &mut out);
    assert_eq!(three, Err(too_long));
    assert!(out.is_empty(), "a refused block leaves no bytes");
    assert_eq!(encoder.position(), Frame::new(MONO_16_MAX - 2));

    encoder
        .encode(Interleaved::mono(&[1, 2]), &mut out)
        .unwrap();
    assert_eq!(encoder.remaining(), Samples::ZERO);
    let header = encoder.finish(&mut out);
    assert_eq!(u32_at(header.as_slice(), 40), 4_294_967_258, "data size");
    assert_eq!(u32_at(header.as_slice(), 4), 4_294_967_294, "RIFF size");
}

/// One more 8-bit frame would fit its own size, but its byte of padding would pass the RIFF size.
#[test]
fn the_padding_counts_toward_the_limit() {
    const MONO_8_MAX: u64 = 4_294_967_258; // 2^32 - 1 - 36 - 1
    let at = |frame| Encoder::<u8>::resume(spec(ChannelMap::MONO), Frame::new(frame));
    assert!(at(MONO_8_MAX).is_ok());
    assert_eq!(
        at(MONO_8_MAX + 1).unwrap_err(),
        EncodeError::TooLong {
            max: Frame::new(MONO_8_MAX)
        }
    );
}

/// A header made for the frames a file holds is the one the file would have had.
#[test]
fn resuming_describes_the_frames_already_written() {
    let file = encode(&audio::<I24>(spec(ChannelMap::STEREO), 10)).unwrap();
    let resumed = Encoder::<I24>::resume(spec(ChannelMap::STEREO), Frame::new(10)).unwrap();
    assert_eq!(resumed.header().as_slice(), &file[..68]);
}

/// While recording, the header describes what has been encoded so far.
#[test]
fn a_header_taken_midway_reads_up_to_there() {
    let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
    let mut file = encoder.header().as_slice().to_vec();
    assert_eq!(Header::parse(&file).unwrap().frames(), Frame::ZERO);
    encoder
        .encode(Interleaved::mono(&[1, 2, 3]), &mut file)
        .unwrap();
    let header = encoder.header();
    file[..44].copy_from_slice(header.as_slice());
    assert_eq!(u32_at(&file, 4) as usize, file.len() - 8);
    assert_eq!(Header::parse(&file).unwrap().frames(), Frame::new(3));
}

#[test]
fn a_rate_that_is_not_whole_hertz_is_refused() {
    for hz in [0.4, 47_952.047, 4_294_967_296.0] {
        let rate = SampleRate::new(hz).unwrap();
        assert_eq!(
            Encoder::<i16>::new(SignalSpec::new(ChannelMap::MONO, rate)).err(),
            Some(SpecError::SampleRate(rate))
        );
    }
}

/// The bytes of a second are a 32-bit field, and always the product of the rate and a frame's.
#[test]
fn a_second_fits_its_field() {
    let at = |hz| SignalSpec::new(ChannelMap::MONO, SampleRate::from_hz(hz).unwrap());
    let header = Encoder::<i16>::new(at(0x7FFF_FFFF)).unwrap().header();
    assert_eq!(u32_at(header.as_slice(), 28), 0xFFFF_FFFE);
    assert_eq!(
        Encoder::<i16>::new(at(0x8000_0000)).err(),
        Some(SpecError::ByteRate)
    );
}

/// The bytes of a frame are a 16-bit field: 32767 channels of 16 bits.
#[test]
fn a_frame_fits_its_field() {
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
fn a_block_of_another_shape_is_refused() {
    let mut encoder = Encoder::<i16>::new(spec(ChannelMap::STEREO)).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        encoder.encode(Interleaved::mono(&[1, 2]), &mut out),
        Err(EncodeError::Width {
            expected: ChannelCount::STEREO,
            found: ChannelCount::MONO
        })
    );
    assert_eq!(encoder.position(), Frame::ZERO);

    let file = encode(&audio::<i16>(spec(ChannelMap::STEREO), 2)).unwrap();
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    let mut block = [7i16; 2];
    assert_eq!(
        decoder.decode(&file[44..48], InterleavedMut::mono(&mut block)),
        Err(DecodeError::Width {
            expected: ChannelCount::STEREO,
            found: ChannelCount::MONO
        })
    );
    let stereo = InterleavedMut::new(&mut block, ChannelCount::STEREO).unwrap();
    assert_eq!(
        decoder.decode(&file[44..47], stereo),
        Err(DecodeError::Length {
            expected: 4,
            found: 3
        })
    );
    assert_eq!(block, [7, 7], "a refused read writes nothing");
}
