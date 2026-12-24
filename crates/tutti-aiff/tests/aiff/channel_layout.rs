//! Tests for storing channel maps in a file.

use tutti_aiff::{Encoder, Header, HeaderError, SpecError, encode};
use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelMap, SoundSystem, Speaker, SpeakerArrangement,
};

use crate::parse_header::{aiff_file, common_chunk};
use crate::{discrete, spec, test_audio};

/// First-order Furse-Malham B-format.
fn b_format() -> ChannelMap {
    AmbisonicFormat::fuma(AmbisonicOrder::new(1).unwrap())
        .unwrap()
        .into()
}

fn speakers(list: &[Speaker]) -> ChannelMap {
    SpeakerArrangement::new(list.iter().copied())
        .unwrap()
        .into()
}

#[test]
fn channel_map_round_trip() {
    use Speaker::*;
    for channel_map in [
        ChannelMap::MONO,
        ChannelMap::STEREO,
        SoundSystem::Quad.into(),
        SoundSystem::Surround51.into(),
        SoundSystem::Surround71.into(),
        // Any order can be stored.
        speakers(&[FrontRight, FrontLeft]),
        speakers(&[Unassigned, FrontLeft]),
        speakers(&[LowFrequency2, FrontLeftWide, FrontRightWide]),
        // Without a `CHAN` chunk, these would have speakers.
        discrete(1),
        discrete(2),
        discrete(3),
        discrete(6),
        discrete(4),
        discrete(100),
        b_format(),
    ] {
        let file = encode(&test_audio::<i16>(spec(channel_map), 2)).unwrap();
        assert_eq!(Header::parse(&file).unwrap().spec(), spec(channel_map));
    }
}

#[test]
fn unsupported_channel_maps() {
    use Speaker::*;
    for channel_map in [
        AmbisonicFormat::ambix(AmbisonicOrder::new(1).unwrap()).into(),
        AmbisonicFormat::fuma(AmbisonicOrder::new(2).unwrap())
            .unwrap()
            .into(),
        speakers(&[FrontLeft, TopSideLeft]),
        speakers(&[FrontLeft, Unknown(3)]),
        // This would be decoded as discrete channels.
        speakers(&[Unassigned, Unassigned]),
    ] {
        assert_eq!(
            Encoder::<i16>::new(spec(channel_map)).err(),
            Some(SpecError::UnsupportedChannelMap),
            "{channel_map:?}"
        );
    }
}

/// Parses an empty file with the given `CHAN` chunk.
fn parse_layout(channel_count: u16, layout: &[u32]) -> Result<ChannelMap, HeaderError> {
    let layout: Vec<u8> = layout
        .iter()
        .flat_map(|field| field.to_be_bytes())
        .collect();
    let file = aiff_file(
        b"AIFF",
        &[
            (b"COMM", &common_chunk(channel_count, 0, 16)),
            (b"CHAN", &layout),
            (b"SSND", &[0; 8]),
        ],
    );
    Header::parse(&file).map(|header| header.spec().channels)
}

/// The conventions of the AIFF specification, which defines two layouts for four channels.
#[test]
fn default_channel_maps() {
    use Speaker::*;
    let default_for = |channel_count| {
        let file = aiff_file(
            b"AIFF",
            &[
                (b"COMM", &common_chunk(channel_count, 0, 16)),
                (b"SSND", &[0; 8]),
            ],
        );
        Header::parse(&file).unwrap().spec().channels
    };
    assert_eq!(default_for(1), ChannelMap::MONO);
    assert_eq!(default_for(2), ChannelMap::STEREO);
    assert_eq!(
        default_for(3),
        speakers(&[FrontLeft, FrontRight, FrontCenter])
    );
    assert_eq!(default_for(4), discrete(4));
    assert_eq!(default_for(5), discrete(5));
    assert_eq!(
        default_for(6),
        speakers(&[
            FrontLeft,
            FrontLeftOfCenter,
            FrontCenter,
            FrontRight,
            FrontRightOfCenter,
            BackCenter,
        ])
    );
    assert_eq!(default_for(8), discrete(8));
}

#[test]
fn layout_tags() {
    use Speaker::*;
    let front = [FrontLeft, FrontRight, FrontCenter, LowFrequency];
    // `MPEG_5_1_A` and `MPEG_7_1_C`.
    assert_eq!(
        parse_layout(6, &[121 << 16 | 6, 0, 0]),
        Ok(speakers(&[&front[..], &[BackLeft, BackRight]].concat()))
    );
    assert_eq!(
        parse_layout(8, &[128 << 16 | 8, 0, 0]),
        Ok(SoundSystem::Surround71.into())
    );
    assert_eq!(parse_layout(5, &[147 << 16 | 5, 0, 0]), Ok(discrete(5)));
    // A speaker mask, with the bits that WAV uses.
    assert_eq!(
        parse_layout(6, &[1 << 16, 0x60F, 0]),
        Ok(speakers(&[&front[..], &[SideLeft, SideRight]].concat()))
    );
}

/// Returns the speaker of an abbreviation in the Core Audio Format specification.
fn speaker_from_abbreviation(abbreviation: &str) -> Speaker {
    use Speaker::*;
    match abbreviation {
        "L" => FrontLeft,
        "R" => FrontRight,
        "C" => FrontCenter,
        "LFE" | "Lfe" | "LFE1" => LowFrequency,
        "LFE2" => LowFrequency2,
        "Ls" | "Rls" => BackLeft,
        "Rs" | "Rrs" => BackRight,
        "Lsd" => SideLeft,
        "Rsd" => SideRight,
        "Vhl" => TopFrontLeft,
        "Vhc" => TopFrontCenter,
        "Vhr" => TopFrontRight,
        "Lw" => FrontLeftWide,
        "Rw" => FrontRightWide,
        // The labels `LeftTotal`, `RightTotal`, `HearingImpaired`, `Narration` and
        // `CenterSurroundDirect`.
        "Lt" => Unknown(38),
        "Rt" => Unknown(39),
        "HI" => Unknown(40),
        "VI" => Unknown(41),
        "Csd" => Unknown(44),
        "Haptic" => Unassigned,
        "Lc" => FrontLeftOfCenter,
        "Rc" => FrontRightOfCenter,
        "Cs" => BackCenter,
        _ => panic!("{abbreviation}"),
    }
}

/// The comments of the layout tags in the Core Audio Format specification.
#[test]
fn every_layout_tag() {
    const TMH: &str = "L R C Vhc Lsd Rsd Ls Rs Vhl Vhr Lw Rw Csd Cs LFE1 LFE2";
    for (tag, description) in [
        (100, "C"),
        (101, "L R"),
        (102, "L R"),
        (103, "Lt Rt"),
        (108, "L R Ls Rs"),
        (113, "L R C"),
        (114, "C L R"),
        (115, "L R C Cs"),
        (116, "C L R Cs"),
        (117, "L R C Ls Rs"),
        (118, "L R Ls Rs C"),
        (119, "L C R Ls Rs"),
        (120, "C L R Ls Rs"),
        (121, "L R C LFE Ls Rs"),
        (122, "L R Ls Rs C LFE"),
        (123, "L C R Ls Rs LFE"),
        (124, "C L R Ls Rs LFE"),
        (125, "L R C LFE Ls Rs Cs"),
        (126, "L R C LFE Ls Rs Lc Rc"),
        (127, "C Lc Rc L R Ls Rs LFE"),
        (129, "L R Ls Rs C LFE Lc Rc"),
        (130, "L R C LFE Ls Rs Lt Rt"),
        (131, "L R Cs"),
        (132, "L R Ls Rs"),
        (133, "L R LFE"),
        (134, "L R LFE Cs"),
        (135, "L R LFE Ls Rs"),
        (136, "L R C LFE"),
        (137, "L R C LFE Cs"),
        (138, "L R Ls Rs LFE"),
        (139, "L R Ls Rs C Cs"),
        (140, "L R Ls Rs C Rls Rrs"),
        (141, "C L R Ls Rs Cs"),
        (142, "C L R Ls Rs Cs Lfe"),
        (143, "C L R Ls Rs Rls Rrs"),
        (144, "C L R Ls Rs Rls Rrs Cs"),
        (145, TMH),
        (146, &format!("{TMH} Lc Rc HI VI Haptic")),
    ] {
        let has_rear_speakers = description.contains("Rls");
        let expected: Vec<Speaker> = description
            .split(' ')
            .map(|abbreviation| match abbreviation {
                "Ls" if has_rear_speakers => Speaker::SideLeft,
                "Rs" if has_rear_speakers => Speaker::SideRight,
                _ => speaker_from_abbreviation(abbreviation),
            })
            .collect();
        let channel_count = expected.len() as u16;
        let layout = [tag << 16 | u32::from(channel_count), 0, 0];
        assert_eq!(
            parse_layout(channel_count, &layout),
            Ok(speakers(&expected)),
            "tag {tag}"
        );
        // The channel count in the tag must be that of the layout.
        for channel_count in [channel_count - 1, channel_count + 1] {
            if channel_count > 0 {
                let layout = [tag << 16 | u32::from(channel_count), 0, 0];
                let error = parse_layout(channel_count, &layout).unwrap_err();
                assert_eq!(error, HeaderError::InvalidChannelLayout, "tag {tag}");
            }
        }
    }
}

/// The layouts whose channels are described in words.
#[test]
fn symmetric_and_recording_layouts() {
    use Speaker::*;
    let square = [FrontLeft, FrontRight, BackLeft, BackRight];
    let top = [TopFrontLeft, TopFrontRight, TopBackLeft, TopBackRight];
    let pentagon = [&square[..], &[FrontCenter]].concat();
    let hexagon = [&pentagon[..], &[BackCenter]].concat();
    for (tag, expected) in [
        // The labels of `MidSide` and `XY`, and those for headphones.
        (104, vec![Unknown(204), Unknown(205)]),
        (105, vec![Unknown(206), Unknown(207)]),
        (106, vec![Unknown(301), Unknown(302)]),
        (109, pentagon),
        (110, hexagon.clone()),
        (111, [&hexagon[..], &[SideLeft, SideRight]].concat()),
        (112, [square, top].concat()),
    ] {
        let channel_count = expected.len() as u16;
        let layout = [tag << 16 | u32::from(channel_count), 0, 0];
        let found = parse_layout(channel_count, &layout);
        assert_eq!(found, Ok(speakers(&expected)), "tag {tag}");
    }
}

/// B-format has a layout tag, and labels for its channels in the order `W`, `X`, `Y` and `Z`.
#[test]
fn ambisonics() {
    assert_eq!(parse_layout(4, &[107 << 16 | 4, 0, 0]), Ok(b_format()));
    let parse_labels = |labels: &[u32]| {
        let mut layout = vec![0, 0, labels.len() as u32];
        for &label in labels {
            layout.extend([label, 0, 0, 0, 0]);
        }
        parse_layout(labels.len() as u16, &layout)
    };
    assert_eq!(parse_labels(&[200, 201, 202, 203]), Ok(b_format()));
    // Channels in another order are not B-format.
    let labels = [200, 202, 203, 201];
    let expected = labels.map(|label| Speaker::Unknown(label as u16));
    assert_eq!(parse_labels(&labels), Ok(speakers(&expected)));
    let first = [200, 201, 202].map(|label| Speaker::Unknown(label as u16));
    assert_eq!(parse_labels(&[200, 201, 202]), Ok(speakers(&first)));

    let mut file = encode(&test_audio::<i16>(spec(b_format()), 2)).unwrap();
    let chunk = b"CHAN\0\0\0\x0C\0\x6B\0\x04\0\0\0\0\0\0\0\0";
    let start = file.windows(20).position(|bytes| bytes == chunk).unwrap();
    // Another channel count than that of the file.
    file[start + 11] = 3;
    let error = HeaderError::InvalidChannelLayout;
    assert_eq!(Header::parse(&file).err(), Some(error));
}

/// The labels and their names in the Core Audio Format specification.
#[test]
fn every_channel_label() {
    use Speaker::*;
    for (label, expected) in [
        (1, FrontLeft),          // Left
        (2, FrontRight),         // Right
        (3, FrontCenter),        // Center
        (4, LowFrequency),       // LFEScreen
        (5, BackLeft),           // LeftSurround
        (6, BackRight),          // RightSurround
        (7, FrontLeftOfCenter),  // LeftCenter
        (8, FrontRightOfCenter), // RightCenter
        (9, BackCenter),         // CenterSurround
        (10, SideLeft),          // LeftSurroundDirect
        (11, SideRight),         // RightSurroundDirect
        (12, TopCenter),         // TopCenterSurround
        (13, TopFrontLeft),      // VerticalHeightLeft
        (14, TopFrontCenter),    // VerticalHeightCenter
        (15, TopFrontRight),     // VerticalHeightRight
        (16, TopBackLeft),       // TopBackLeft
        (17, TopBackCenter),     // TopBackCenter
        (18, TopBackRight),      // TopBackRight
        (35, FrontLeftWide),     // LeftWide
        (36, FrontRightWide),    // RightWide
        (37, LowFrequency2),     // LFE2
        (200, Unknown(200)),     // Ambisonic_W
    ] {
        let layout = [0, 0, 1, label, 0, 0, 0, 0];
        assert_eq!(parse_layout(1, &layout), Ok(speakers(&[expected])));
    }
}

#[test]
fn invalid_layouts() {
    let invalid = Err(HeaderError::InvalidChannelLayout);
    assert_eq!(parse_layout(2, &[101 << 16 | 2]), invalid);
    assert_eq!(parse_layout(6, &[101 << 16 | 2, 0, 0]), invalid);
    assert_eq!(parse_layout(2, &[1 << 16, 0x7, 0]), invalid);
    // The descriptions are missing.
    assert_eq!(parse_layout(2, &[0, 0, 2]), invalid);
    assert_eq!(parse_layout(2, &[0, 0, 3]), invalid);
    // The specification defines no layout with this number.
    let tag = 99 << 16 | 2;
    assert_eq!(
        parse_layout(2, &[tag, 0, 0]),
        Err(HeaderError::UnsupportedChannelLayout(tag))
    );
}
