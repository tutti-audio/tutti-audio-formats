//! Conversion between a [`ChannelMap`] and the channel layout of a file.
//!
//! The layout is in a `CHAN` chunk, whose contents are the `CAFChannelLayout` structure of Apple's
//! Core Audio Format. A file without the chunk has the default layout of its channel count.

use alloc::vec::Vec;

use tutti_buffers::Speaker::{
    self, BackCenter, BackLeft, BackRight, FrontCenter, FrontLeft, FrontLeftOfCenter,
    FrontLeftWide, FrontRight, FrontRightOfCenter, FrontRightWide, LowFrequency, LowFrequency2,
    SideLeft, SideRight, TopBackCenter, TopBackLeft, TopBackRight, TopCenter, TopFrontCenter,
    TopFrontLeft, TopFrontRight, Unassigned,
};
use tutti_buffers::{ChannelCount, ChannelMap, SpeakerArrangement};

use crate::HeaderError;
use crate::header::read_u32;

/// The layout tag of a file that describes each channel (`UseChannelDescriptions`).
const TAG_DESCRIPTIONS: u32 = 0;
/// The layout tag of a file with a speaker mask (`UseChannelBitmap`).
const TAG_SPEAKER_MASK: u32 = 1 << 16;
/// The high half of the layout tag of channels without speakers (`DiscreteInOrder`).
const TAG_DISCRETE: u32 = 147;

/// The label of a channel without a speaker (`Unknown`).
const LABEL_UNKNOWN: u32 = 0xFFFF_FFFF;

/// The size of the fields before the channel descriptions.
const LAYOUT_LEN: usize = 12;
/// The size of a channel description: a label, flags and three coordinates.
const DESCRIPTION_LEN: usize = 20;

/// The speaker of each channel label. A label below 19 is one more than the speaker's bit in a
/// mask.
const LABELS: [(u32, Speaker); 21] = [
    (1, FrontLeft),
    (2, FrontRight),
    (3, FrontCenter),
    (4, LowFrequency),
    (5, BackLeft),
    (6, BackRight),
    (7, FrontLeftOfCenter),
    (8, FrontRightOfCenter),
    (9, BackCenter),
    (10, SideLeft),
    (11, SideRight),
    (12, TopCenter),
    (13, TopFrontLeft),
    (14, TopFrontCenter),
    (15, TopFrontRight),
    (16, TopBackLeft),
    (17, TopBackCenter),
    (18, TopBackRight),
    (35, FrontLeftWide),
    (36, FrontRightWide),
    (37, LowFrequency2),
];

/// The speakers of the supported layout tags, by the high half of the tag.
///
/// Apple's "surround" speakers are the back speakers, except in a layout that also has rear
/// speakers, where they are the side speakers.
const TAGS: [(u32, &[Speaker]); 20] = [
    (100, &[FrontCenter]),
    (101, &[FrontLeft, FrontRight]),
    (108, &[FrontLeft, FrontRight, BackLeft, BackRight]),
    (113, &[FrontLeft, FrontRight, FrontCenter]),
    (114, &[FrontCenter, FrontLeft, FrontRight]),
    (115, &[FrontLeft, FrontRight, FrontCenter, BackCenter]),
    (116, &[FrontCenter, FrontLeft, FrontRight, BackCenter]),
    (
        117,
        &[FrontLeft, FrontRight, FrontCenter, BackLeft, BackRight],
    ),
    (
        118,
        &[FrontLeft, FrontRight, BackLeft, BackRight, FrontCenter],
    ),
    (
        119,
        &[FrontLeft, FrontCenter, FrontRight, BackLeft, BackRight],
    ),
    (
        120,
        &[FrontCenter, FrontLeft, FrontRight, BackLeft, BackRight],
    ),
    (
        121,
        &[
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
        ],
    ),
    (
        122,
        &[
            FrontLeft,
            FrontRight,
            BackLeft,
            BackRight,
            FrontCenter,
            LowFrequency,
        ],
    ),
    (
        123,
        &[
            FrontLeft,
            FrontCenter,
            FrontRight,
            BackLeft,
            BackRight,
            LowFrequency,
        ],
    ),
    (
        124,
        &[
            FrontCenter,
            FrontLeft,
            FrontRight,
            BackLeft,
            BackRight,
            LowFrequency,
        ],
    ),
    (
        125,
        &[
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
            BackCenter,
        ],
    ),
    (
        126,
        &[
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
            FrontLeftOfCenter,
            FrontRightOfCenter,
        ],
    ),
    (
        128,
        &[
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            SideLeft,
            SideRight,
            BackLeft,
            BackRight,
        ],
    ),
    (131, &[FrontLeft, FrontRight, BackCenter]),
    (132, &[FrontLeft, FrontRight, BackLeft, BackRight]),
];

/// Returns the channel map of a file without a `CHAN` chunk.
///
/// The AIFF specification defines two layouts for four channels and none for five or more than six,
/// so those channels have no speakers.
pub(crate) fn default_channel_map(channel_count: ChannelCount) -> ChannelMap {
    let speakers: &[Speaker] = match channel_count.count() {
        1 => return ChannelMap::MONO,
        2 => return ChannelMap::STEREO,
        3 => &[FrontLeft, FrontRight, FrontCenter],
        6 => &[
            FrontLeft,
            FrontLeftOfCenter,
            FrontCenter,
            FrontRight,
            FrontRightOfCenter,
            BackCenter,
        ],
        _ => &[],
    };
    channel_map(speakers.iter().copied(), channel_count)
}

/// Returns the contents of the `CHAN` chunk that represents `channel_map`.
///
/// Returns `None` if a speaker has no label, or if the map is a speaker arrangement without
/// speakers, which could not be told apart from discrete channels.
pub(crate) fn encode(channel_map: &ChannelMap) -> Option<Vec<u8>> {
    if let ChannelMap::Speakers(speakers) = channel_map
        && speakers
            .as_slice()
            .iter()
            .all(|speaker| speaker.is_unassigned())
    {
        return None;
    }
    let channel_count = channel_map.channels().count();
    let mut layout = Vec::with_capacity(LAYOUT_LEN + channel_count * DESCRIPTION_LEN);
    layout.extend_from_slice(&TAG_DESCRIPTIONS.to_be_bytes());
    layout.extend_from_slice(&0u32.to_be_bytes()); // The speaker mask, which is not used.
    layout.extend_from_slice(&(channel_count as u32).to_be_bytes());
    for channel in 0..channel_count {
        let label = match channel_map {
            ChannelMap::Discrete(_) => LABEL_UNKNOWN,
            ChannelMap::Ambisonic(_) => return None,
            ChannelMap::Speakers(speakers) => label(speakers.as_slice()[channel])?,
        };
        layout.extend_from_slice(&label.to_be_bytes());
        layout.extend_from_slice(&[0; DESCRIPTION_LEN - 4]);
    }
    Some(layout)
}

/// Returns the channel map of a file with the `CHAN` chunk `layout`.
pub(crate) fn decode(
    layout: &[u8],
    channel_count: ChannelCount,
) -> Result<ChannelMap, HeaderError> {
    let (Some(fields), Some(descriptions)) = (layout.get(..LAYOUT_LEN), layout.get(LAYOUT_LEN..))
    else {
        return Err(HeaderError::InvalidChannelLayout);
    };
    let tag = read_u32(fields, 0);
    let speaker_mask = read_u32(fields, 4);
    let description_count = read_u32(fields, 8) as usize;
    let count = channel_count.count();
    match (tag, tag >> 16) {
        (TAG_DESCRIPTIONS, _) => {
            if description_count != count || descriptions.len() / DESCRIPTION_LEN < count {
                return Err(HeaderError::InvalidChannelLayout);
            }
            let labels = descriptions
                .as_chunks::<DESCRIPTION_LEN>()
                .0
                .iter()
                .map(|description| read_u32(description, 0));
            Ok(channel_map(labels.map(speaker), channel_count))
        }
        (TAG_SPEAKER_MASK, _) => {
            if speaker_mask.count_ones() as usize != count {
                return Err(HeaderError::InvalidChannelLayout);
            }
            let labels = (0..u32::BITS)
                .filter(|bit| speaker_mask & (1 << bit) != 0)
                .map(|bit| bit + 1);
            Ok(channel_map(labels.map(speaker), channel_count))
        }
        // The low half of any other tag is its channel count.
        _ if tag & 0xFFFF != count as u32 => Err(HeaderError::InvalidChannelLayout),
        (_, TAG_DISCRETE) => Ok(ChannelMap::Discrete(channel_count)),
        (_, tag_kind) => TAGS
            .iter()
            .find(|(other, _)| *other == tag_kind)
            .map(|(_, speakers)| channel_map(speakers.iter().copied(), channel_count))
            .ok_or(HeaderError::UnsupportedChannelLayout(tag)),
    }
}

/// Returns the channel map of `speakers`, which is discrete if no channel has a speaker.
fn channel_map(
    speakers: impl Iterator<Item = Speaker> + Clone,
    channel_count: ChannelCount,
) -> ChannelMap {
    let speakers = speakers.take(channel_count.count());
    if speakers.clone().all(Speaker::is_unassigned) {
        return ChannelMap::Discrete(channel_count);
    }
    SpeakerArrangement::from_format(speakers)
        .map_or(ChannelMap::Discrete(channel_count), ChannelMap::Speakers)
}

fn label(speaker: Speaker) -> Option<u32> {
    if speaker == Unassigned {
        return Some(LABEL_UNKNOWN);
    }
    LABELS
        .iter()
        .find(|(_, other)| *other == speaker)
        .map(|(label, _)| *label)
}

fn speaker(label: u32) -> Speaker {
    LABELS
        .iter()
        .find(|(other, _)| *other == label)
        .map(|(_, speaker)| *speaker)
        .unwrap_or_else(|| u16::try_from(label).map_or(Unassigned, Speaker::Unknown))
}
