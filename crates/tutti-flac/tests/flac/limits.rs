//! Tests for the limits of the format and for mismatched blocks.

use tutti_buffers::{ChannelCount, ChannelMap, Interleaved};
use tutti_flac::{EncodeError, Encoder, SpecError};
use tutti_units::{Frame, SampleRate, Samples};

use crate::{discrete, spec};

#[test]
fn channel_count_limits() {
    let error = |channel_map| Encoder::<i16>::new(spec(channel_map)).err();
    assert_eq!(error(discrete(8)), None);
    assert_eq!(
        error(discrete(9)),
        Some(SpecError::TooManyChannels(ChannelCount::from(9u16)))
    );
    assert_eq!(error(ChannelMap::EMPTY), Some(SpecError::NoChannels));
}

#[test]
fn sample_rate_limits() {
    for rate in [0.5, 44_100.5, 1_048_576.0, 1e12] {
        let mut spec = spec(ChannelMap::MONO);
        spec.sample_rate = SampleRate::new(rate).unwrap();
        assert_eq!(
            Encoder::<i16>::new(spec).err(),
            Some(SpecError::InvalidSampleRate(spec.sample_rate))
        );
    }
}

#[test]
fn channel_count_mismatch() {
    let mut encoder = Encoder::<i16>::new(spec(ChannelMap::STEREO)).unwrap();
    assert_eq!(
        encoder.encode(Interleaved::mono(&[1, 2]), &mut Vec::new()),
        Err(EncodeError::ChannelCountMismatch {
            expected: ChannelCount::STEREO,
            found: ChannelCount::MONO
        })
    );
    assert_eq!(encoder.position(), Frame::ZERO);
    assert_eq!(encoder.remaining_frames(), Samples::new((1 << 36) - 1));
}
