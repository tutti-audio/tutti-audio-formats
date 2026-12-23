//! Which channel maps a file states, and as what.

use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelMap, I24, Origin, SoundSystem, Speaker,
    SpeakerArrangement,
};
use tutti_wav::{Encoder, Header, SpecError, encode};

use crate::{audio, discrete, spec, u16_at, u32_at};

fn speakers(list: &[Speaker]) -> ChannelMap {
    SpeakerArrangement::new(list.iter().copied())
        .unwrap()
        .into()
}

/// Every map a file can state is the map read from it, and is stated and not guessed.
#[test]
fn a_map_survives_the_file() {
    use Speaker::*;
    let first_order = AmbisonicFormat::fuma(AmbisonicOrder::new(1).unwrap()).unwrap();
    for map in [
        ChannelMap::MONO,
        ChannelMap::STEREO,
        SoundSystem::Quad.into(),
        SoundSystem::Surround51.into(),
        // The side pair alone: two channels a plain header would call front left and right.
        speakers(&[SideLeft, SideRight]),
        // Fewer speakers than channels.
        speakers(&[FrontLeft, FrontRight, Unassigned, Unassigned]),
        discrete(1),
        discrete(2),
        discrete(6),
        discrete(100),
        first_order.into(),
    ] {
        let header = Header::parse(&encode(&audio::<i16>(spec(map), 2)).unwrap()).unwrap();
        assert_eq!(header.spec(), spec(map));
        assert_eq!(header.origin(), Origin::Stated);
    }
}

/// `SUBTYPE_AMBISONIC_B_FORMAT_PCM`, `{00000001-0721-11D3-8644-C8C1CA000000}`.
#[test]
fn b_format_has_its_own_sub_format() {
    let map = AmbisonicFormat::fuma(AmbisonicOrder::new(1).unwrap()).unwrap();
    let file = encode(&audio::<I24>(spec(map), 1)).unwrap();
    assert_eq!(u32_at(&file, 40), 0, "speaker mask");
    let guid = [
        0x01, 0, 0, 0, 0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0, 0, 0,
    ];
    assert_eq!(file[44..60], guid);
}

#[test]
fn a_map_no_file_states_is_refused() {
    use Speaker::*;
    for map in [
        // The sides come before the backs; the mask's order is the other way round.
        SoundSystem::Surround71.into(),
        speakers(&[FrontRight, FrontLeft]),
        speakers(&[Unassigned, FrontLeft]),
        speakers(&[FrontLeft, TopSideLeft]),
        speakers(&[FrontLeft, Unknown(3)]),
        AmbisonicFormat::ambix(AmbisonicOrder::new(1).unwrap()).into(),
    ] {
        assert_eq!(
            Encoder::<i16>::new(spec(map)).err(),
            Some(SpecError::ChannelMap),
            "{map:?}"
        );
    }
}

/// `patch` writes into the header of a six-channel extensible file, whose map is returned.
fn map_with(patch: impl Fn(&mut [u8])) -> (ChannelMap, Origin) {
    let mut file = encode(&audio::<i16>(spec(SoundSystem::Surround51), 1)).unwrap();
    patch(&mut file);
    let header = Header::parse(&file).unwrap();
    (header.spec().channels, header.origin())
}

/// The eight bits of 7.1 on six channels: the bits name the channels from the lowest up, and
/// those past the last channel are ignored.
#[test]
fn a_mask_wider_than_the_file_names_its_lowest_bits() {
    use Speaker::*;
    let (map, _) = map_with(|file| file[40..44].copy_from_slice(&0x63Fu32.to_le_bytes()));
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
fn a_reserved_bit_keeps_its_channel() {
    let (map, _) = map_with(|file| file[40..44].copy_from_slice(&0x4_0001u32.to_le_bytes()));
    let ChannelMap::Speakers(list) = map else {
        panic!("{map:?}")
    };
    assert_eq!(
        list.as_slice()[..2],
        [Speaker::FrontLeft, Speaker::Unknown(18)]
    );
    assert!(list.as_slice()[2..].iter().all(|s| s.is_unassigned()));
}

/// A plain header of six channels says nothing of them.
#[test]
fn a_wide_plain_file_is_a_guess() {
    let mut file = encode(&audio::<i16>(spec(ChannelMap::STEREO), 3)).unwrap();
    file[22..24].copy_from_slice(&6u16.to_le_bytes());
    file[32..34].copy_from_slice(&12u16.to_le_bytes());
    assert_eq!(u16_at(&file, 20), 1);
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.spec(), spec(SoundSystem::Surround51));
    assert_eq!(header.origin(), Origin::Guessed);
}
