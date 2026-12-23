//! Which channel maps a file states, and as what.

use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelCount, ChannelMap, I24, SoundSystem, Speaker,
    SpeakerArrangement,
};
use tutti_wav::{Encoder, Header, HeaderError, SpecError, encode};

use crate::{audio, discrete, spec, u16_at, u32_at};

fn speakers(list: &[Speaker]) -> ChannelMap {
    SpeakerArrangement::new(list.iter().copied())
        .unwrap()
        .into()
}

/// Every map a file can state is the map read from it.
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
        // B-format starts at first order.
        AmbisonicFormat::fuma(AmbisonicOrder::new(0).unwrap())
            .unwrap()
            .into(),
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
fn map_with(patch: impl Fn(&mut [u8])) -> ChannelMap {
    let mut file = encode(&audio::<i16>(spec(SoundSystem::Surround51), 1)).unwrap();
    patch(&mut file);
    Header::parse(&file).unwrap().spec().channels
}

/// The eight bits of 7.1 on six channels: the bits name the channels from the lowest up, and
/// those past the last channel are ignored.
#[test]
fn a_mask_wider_than_the_file_names_its_lowest_bits() {
    use Speaker::*;
    let map = map_with(|file| file[40..44].copy_from_slice(&0x63Fu32.to_le_bytes()));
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
    let map = map_with(|file| file[40..44].copy_from_slice(&0x4_0001u32.to_le_bytes()));
    let ChannelMap::Speakers(list) = map else {
        panic!("{map:?}")
    };
    assert_eq!(
        list.as_slice()[..2],
        [Speaker::FrontLeft, Speaker::Unknown(18)]
    );
    assert!(list.as_slice()[2..].iter().all(|s| s.is_unassigned()));
}

/// The top bit stands for every configuration at once, so such a mask places no channel.
#[test]
fn a_mask_with_the_top_bit_names_no_speakers() {
    for mask in [0xFFFF_FFFFu32, 0x8000_0003] {
        let map = map_with(|file| file[40..44].copy_from_slice(&mask.to_le_bytes()));
        assert_eq!(map, discrete(6));
    }
}

/// Turns a plain stereo file into a plain one of six channels, whose speakers are undefined.
#[test]
fn a_wide_plain_file_has_no_speakers() {
    let mut file = encode(&audio::<i16>(spec(ChannelMap::STEREO), 3)).unwrap();
    file[22..24].copy_from_slice(&6u16.to_le_bytes());
    file[32..34].copy_from_slice(&12u16.to_le_bytes());
    assert_eq!(u16_at(&file, 20), 1);
    assert_eq!(Header::parse(&file).unwrap().spec(), spec(discrete(6)));
}

/// The channel counts of the B-format definition: the full-sphere ones are read, and the
/// horizontal and mixed-order ones are refused instead of read as something else.
#[test]
fn b_format_is_read_by_its_channel_count() {
    let read = |count: u16| {
        let mut file = encode(&audio::<i16>(spec(discrete(count)), 1)).unwrap();
        // The sub-format's bytes after its tag.
        file[48..60].copy_from_slice(&[
            0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0, 0, 0,
        ]);
        Header::parse(&file).map(|header| header.spec().channels)
    };
    for (count, order) in [(4, 1), (9, 2), (16, 3)] {
        let order = AmbisonicOrder::new(order).unwrap();
        assert_eq!(
            read(count),
            Ok(AmbisonicFormat::fuma(order).unwrap().into())
        );
    }
    for count in [1, 2, 3, 5, 6, 7, 8, 11, 25] {
        let refused = HeaderError::BFormatChannels(ChannelCount::from(count));
        assert_eq!(read(count), Err(refused));
    }
}
