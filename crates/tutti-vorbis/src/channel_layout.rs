//! The speaker of each channel (Vorbis I specification, section 4.3.9).

use tutti_buffers::{ChannelCount, ChannelMap, Speaker, SpeakerArrangement};

/// Returns the channel map of a file.
pub(crate) fn channel_map(channel_count: u8) -> ChannelMap {
    use Speaker::{
        BackCenter, BackLeft, BackRight, FrontCenter, FrontLeft, FrontRight, LowFrequency,
        SideLeft, SideRight,
    };
    let speakers: &[Speaker] = match channel_count {
        1 => &[FrontCenter],
        2 => &[FrontLeft, FrontRight],
        3 => &[FrontLeft, FrontCenter, FrontRight],
        4 => &[FrontLeft, FrontRight, BackLeft, BackRight],
        5 => &[FrontLeft, FrontCenter, FrontRight, BackLeft, BackRight],
        6 => &[
            FrontLeft,
            FrontCenter,
            FrontRight,
            BackLeft,
            BackRight,
            LowFrequency,
        ],
        7 => &[
            FrontLeft,
            FrontCenter,
            FrontRight,
            SideLeft,
            SideRight,
            BackCenter,
            LowFrequency,
        ],
        8 => &[
            FrontLeft,
            FrontCenter,
            FrontRight,
            SideLeft,
            SideRight,
            BackLeft,
            BackRight,
            LowFrequency,
        ],
        _ => return ChannelMap::Discrete(ChannelCount::from(u16::from(channel_count))),
    };
    SpeakerArrangement::from_format(speakers.iter().copied())
        .map(ChannelMap::Speakers)
        .expect("there are few speakers")
}
