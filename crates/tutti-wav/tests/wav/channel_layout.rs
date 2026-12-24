//! Tests for storing channel maps in a file.

use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelCount, ChannelMap, I24, SoundSystem, Speaker,
    SpeakerArrangement,
};
use tutti_wav::{Encoder, Header, HeaderError, SpecError, encode};

use crate::{discrete, read_u16, read_u32, spec, test_audio};

fn speakers(list: &[Speaker]) -> ChannelMap {
    SpeakerArrangement::new(list.iter().copied())
        .unwrap()
        .into()
}

#[test]
fn channel_map_round_trip() {
    use Speaker::*;
    let first_order = AmbisonicFormat::fuma(AmbisonicOrder::new(1).unwrap()).unwrap();
    for map in [
        ChannelMap::MONO,
        ChannelMap::STEREO,
        SoundSystem::Quad.into(),
        SoundSystem::Surround51.into(),
        // A plain header would change these to front left and front right.
        speakers(&[SideLeft, SideRight]),
        // Some channels have no speaker.
        speakers(&[FrontLeft, FrontRight, Unassigned, Unassigned]),
        discrete(1),
        discrete(2),
        discrete(6),
        discrete(100),
        first_order.into(),
    ] {
        let header = Header::parse(&encode(&test_audio::<i16>(spec(map), 2)).unwrap()).unwrap();
        assert_eq!(header.spec(), spec(map));
    }
}

/// The GUID is `SUBTYPE_AMBISONIC_B_FORMAT_PCM`, `{00000001-0721-11D3-8644-C8C1CA000000}`.
#[test]
fn ambisonic_header() {
    let map = AmbisonicFormat::fuma(AmbisonicOrder::new(1).unwrap()).unwrap();
    let file = encode(&test_audio::<I24>(spec(map), 1)).unwrap();
    assert_eq!(read_u32(&file, 40), 0, "speaker mask");
    let guid = [
        0x01, 0, 0, 0, 0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0, 0, 0,
    ];
    assert_eq!(file[44..60], guid);
}

#[test]
fn unsupported_channel_maps() {
    use Speaker::*;
    for map in [
        // The side speakers are before the back speakers, which is not the order of the mask.
        SoundSystem::Surround71.into(),
        speakers(&[FrontRight, FrontLeft]),
        speakers(&[Unassigned, FrontLeft]),
        speakers(&[FrontLeft, TopSideLeft]),
        speakers(&[FrontLeft, Unknown(3)]),
        AmbisonicFormat::ambix(AmbisonicOrder::new(1).unwrap()).into(),
    ] {
        assert_eq!(
            Encoder::<i16>::new(spec(map)).err(),
            Some(SpecError::UnsupportedChannelMap),
            "{map:?}"
        );
    }
}

/// Returns the channel map of a six-channel file after `patch` modifies its header.
fn read_channel_map(patch: impl Fn(&mut [u8])) -> ChannelMap {
    let mut file = encode(&test_audio::<i16>(spec(SoundSystem::Surround51), 1)).unwrap();
    patch(&mut file);
    Header::parse(&file).unwrap().spec().channels
}

/// A 7.1 mask on a six-channel file. The most significant bits are ignored.
#[test]
fn mask_with_more_speakers_than_channels() {
    use Speaker::*;
    let map = read_channel_map(|file| file[40..44].copy_from_slice(&0x63Fu32.to_le_bytes()));
    let first_six = [
        FrontLeft,
        FrontRight,
        FrontCenter,
        LowFrequency,
        BackLeft,
        BackRight,
    ];
    assert_eq!(map, speakers(&first_six));
}

#[test]
fn mask_with_reserved_bit() {
    let map = read_channel_map(|file| file[40..44].copy_from_slice(&0x4_0001u32.to_le_bytes()));
    let ChannelMap::Speakers(list) = map else {
        panic!("{map:?}")
    };
    assert_eq!(
        list.as_slice()[..2],
        [Speaker::FrontLeft, Speaker::Unknown(18)]
    );
    assert!(list.as_slice()[2..].iter().all(|s| s.is_unassigned()));
}

/// The most significant bit means "any speaker configuration".
#[test]
fn mask_with_all_speakers_bit() {
    for mask in [0xFFFF_FFFFu32, 0x8000_0003] {
        let map = read_channel_map(|file| file[40..44].copy_from_slice(&mask.to_le_bytes()));
        assert_eq!(map, discrete(6));
    }
}

/// WAV does not define the speakers of a plain PCM file with more than two channels.
#[test]
fn plain_pcm_with_six_channels() {
    let mut file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 3)).unwrap();
    file[22..24].copy_from_slice(&6u16.to_le_bytes());
    file[32..34].copy_from_slice(&12u16.to_le_bytes());
    assert_eq!(read_u16(&file, 20), 1);
    assert_eq!(Header::parse(&file).unwrap().spec(), spec(discrete(6)));
}

/// The table of "The AMB Ambisonic File Format" by Richard Dobson: the channel count determines the
/// horizontal and the vertical order. One channel is `W` alone, which is order 0.
#[test]
fn ambisonic_channel_counts() {
    let read = |count: u16| {
        let mut file = encode(&test_audio::<i16>(spec(discrete(count)), 1)).unwrap();
        // Replace the GUID after its format tag.
        file[48..60].copy_from_slice(&[
            0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0, 0, 0,
        ]);
        Header::parse(&file).map(|header| header.spec().channels)
    };
    for (count, order, vertical_order) in [
        (1, 0, 0),
        (3, 1, 0),
        (4, 1, 1),
        (5, 2, 0),
        (6, 2, 1),
        (7, 3, 0),
        (8, 3, 1),
        (9, 2, 2),
        (11, 3, 2),
        (16, 3, 3),
    ] {
        let [order, vertical_order] =
            [order, vertical_order].map(|n| AmbisonicOrder::new(n).unwrap());
        let format = AmbisonicFormat::fuma_mixed(order, vertical_order).unwrap();
        assert_eq!(read(count), Ok(format.into()));
        let audio = test_audio::<i16>(spec(ChannelMap::Ambisonic(format)), 2);
        let file = encode(&audio).unwrap();
        assert_eq!(
            file[40..44],
            [0; 4],
            "the channel mask of ambisonics is zero"
        );
        assert_eq!(tutti_wav::decode(&file).unwrap(), audio.into());
    }
    for count in [2, 10, 12, 13, 14, 15, 17, 25] {
        let refused = HeaderError::UnsupportedAmbisonicChannels(ChannelCount::from(count));
        assert_eq!(read(count), Err(refused));
    }
}
