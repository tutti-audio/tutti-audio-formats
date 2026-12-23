//! Tests for storing channel maps in a file.

use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelMap, SoundSystem, Speaker, SpeakerArrangement,
};
use tutti_flac::{Encoder, SpecError, encode};

use crate::{decode, discrete, spec, test_audio};

fn speakers(list: &[Speaker]) -> ChannelMap {
    SpeakerArrangement::new(list.iter().copied())
        .unwrap()
        .into()
}

fn stored_mask(channel_map: ChannelMap) -> Option<String> {
    decode(&encode(&test_audio::<i16>(spec(channel_map), 1)).unwrap()).speaker_mask
}

/// The channel layouts in section 9.1.3 of RFC 9639.
#[test]
fn default_channel_maps() {
    use Speaker::*;
    let front = [FrontLeft, FrontRight, FrontCenter];
    for channel_map in [
        ChannelMap::MONO,
        ChannelMap::STEREO,
        speakers(&front),
        speakers(&[FrontLeft, FrontRight, BackLeft, BackRight]),
        speakers(&[&front[..], &[BackLeft, BackRight]].concat()),
        speakers(&[&front[..], &[LowFrequency, BackLeft, BackRight]].concat()),
        speakers(&[&front[..], &[LowFrequency, BackCenter, SideLeft, SideRight]].concat()),
        speakers(
            &[
                &front[..],
                &[LowFrequency, BackLeft, BackRight, SideLeft, SideRight],
            ]
            .concat(),
        ),
    ] {
        assert_eq!(stored_mask(channel_map), None, "{channel_map:?}");
    }
}

#[test]
fn stored_channel_maps() {
    use Speaker::*;
    for (channel_map, mask) in [
        (discrete(1), "0x0"),
        (discrete(8), "0x0"),
        (SoundSystem::Surround51.into(), "0x60F"),
        (speakers(&[FrontLeft, FrontRight, Unassigned]), "0x3"),
        // The examples in section 8.6.2 of RFC 9639.
        (speakers(&[LowFrequency]), "0x8"),
        (
            speakers(&[FrontLeft, FrontRight, TopFrontLeft, TopFrontRight]),
            "0x5003",
        ),
        (
            speakers(&[FrontCenter, BackCenter, TopFrontCenter, TopBackCenter]),
            "0x12104",
        ),
    ] {
        assert_eq!(stored_mask(channel_map).as_deref(), Some(mask));
    }
}

#[test]
fn unsupported_channel_maps() {
    use Speaker::*;
    for channel_map in [
        AmbisonicFormat::ambix(AmbisonicOrder::new(1).unwrap()).into(),
        speakers(&[FrontRight, FrontLeft]),
        speakers(&[Unassigned, FrontLeft]),
        speakers(&[Unassigned]),
        speakers(&[FrontLeft, LowFrequency2]),
    ] {
        assert_eq!(
            Encoder::<i16>::new(spec(channel_map)).err(),
            Some(SpecError::UnsupportedChannelMap),
            "{channel_map:?}"
        );
    }
}
