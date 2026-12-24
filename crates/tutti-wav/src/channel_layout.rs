//! Conversion between a [`ChannelMap`] and the channel fields of a `fmt ` chunk.

use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelCount, ChannelMap, Speaker, SpeakerArrangement,
};

/// The speakers of a channel mask, indexed by bit.
///
/// These are the `SPEAKER_*` constants of Microsoft's `ksmedia.h`.
const SPEAKERS: [Speaker; 18] = [
    Speaker::FrontLeft,
    Speaker::FrontRight,
    Speaker::FrontCenter,
    Speaker::LowFrequency,
    Speaker::BackLeft,
    Speaker::BackRight,
    Speaker::FrontLeftOfCenter,
    Speaker::FrontRightOfCenter,
    Speaker::BackCenter,
    Speaker::SideLeft,
    Speaker::SideRight,
    Speaker::TopCenter,
    Speaker::TopFrontLeft,
    Speaker::TopFrontCenter,
    Speaker::TopFrontRight,
    Speaker::TopBackLeft,
    Speaker::TopBackCenter,
    Speaker::TopBackRight,
];

/// The mask bit that means "any speaker configuration" (`SPEAKER_ALL`).
const ALL_SPEAKERS_BIT: u32 = 1 << 31;

/// The channel layout stored in an extensible `fmt ` chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelLayout {
    /// A mask with one bit per speaker. Channels are stored in ascending bit order, and channels
    /// beyond the last set bit have no speaker.
    SpeakerMask(u32),
    /// Furse-Malham B-format.
    ///
    /// The channel count determines the components: 1, 4, 9 and 16 channels are full-sphere orders
    /// 0 to 3, while 3, 5, 6, 7, 8 and 11 channels omit some or all vertical components.
    Ambisonic,
}

impl ChannelLayout {
    /// Returns the layout that represents `channel_map`, or `None` if there is none.
    pub(crate) fn from_channel_map(channel_map: &ChannelMap) -> Option<Self> {
        match channel_map {
            ChannelMap::Discrete(_) => Some(Self::SpeakerMask(0)),
            ChannelMap::Ambisonic(format) => (ambisonic_format(channel_map.channels())
                == Some(*format))
            .then_some(Self::Ambisonic),
            ChannelMap::Speakers(speakers) => {
                speaker_mask(speakers.as_slice()).map(Self::SpeakerMask)
            }
        }
    }

    /// Returns the channel map of `channel_count` channels in this layout.
    ///
    /// Returns `None` for ambisonics that a [`ChannelMap`] cannot represent.
    pub(crate) fn to_channel_map(self, channel_count: ChannelCount) -> Option<ChannelMap> {
        match self {
            Self::SpeakerMask(mask) if mask == 0 || mask & ALL_SPEAKERS_BIT != 0 => {
                Some(ChannelMap::Discrete(channel_count))
            }
            Self::SpeakerMask(mask) => {
                let speakers = (0..u32::BITS)
                    .filter(|bit| mask & (1 << bit) != 0)
                    .map(|bit| {
                        SPEAKERS
                            .get(bit as usize)
                            .copied()
                            .unwrap_or(Speaker::Unknown(bit as u16))
                    })
                    .chain(core::iter::repeat(Speaker::Unassigned))
                    .take(channel_count.count());
                Some(
                    SpeakerArrangement::from_format(speakers)
                        .map_or(ChannelMap::Discrete(channel_count), ChannelMap::Speakers),
                )
            }
            Self::Ambisonic => ambisonic_format(channel_count).map(ChannelMap::Ambisonic),
        }
    }
}

/// Returns the channel map of a file that stores only a channel count.
///
/// One channel is mono and two are stereo. The speakers of any other count are undefined.
pub(crate) fn default_channel_map(channel_count: ChannelCount) -> ChannelMap {
    match channel_count.count() {
        1 => ChannelMap::MONO,
        2 => ChannelMap::STEREO,
        _ => ChannelMap::Discrete(channel_count),
    }
}

/// Returns the Furse-Malham format with `channel_count` channels.
///
/// Returns `None` if there is none. Two channels are `W` and `Y`, which [`AmbisonicFormat`] does not
/// have.
fn ambisonic_format(channel_count: ChannelCount) -> Option<AmbisonicFormat> {
    let orders = || (0..=AmbisonicOrder::FUMA_MAX.get()).filter_map(AmbisonicOrder::new);
    // No two of these formats have the same channel count.
    orders()
        .flat_map(|order| orders().map(move |vertical_order| (order, vertical_order)))
        .filter_map(|(order, vertical_order)| AmbisonicFormat::fuma_mixed(order, vertical_order))
        .find(|format| format.channels() == channel_count)
}

/// Returns the channel mask of `speakers`.
///
/// Returns `None` unless `speakers` is one or more speakers in ascending bit order, followed only
/// by unassigned channels.
fn speaker_mask(speakers: &[Speaker]) -> Option<u32> {
    let assigned_count = speakers
        .iter()
        .position(|speaker| speaker.is_unassigned())
        .unwrap_or(speakers.len());
    let (assigned, rest) = speakers.split_at(assigned_count);
    if assigned.is_empty() || !rest.iter().all(|speaker| speaker.is_unassigned()) {
        return None;
    }
    assigned.iter().try_fold(0, |mask: u32, speaker| {
        let bit = 1 << SPEAKERS.iter().position(|other| other == speaker)?;
        (bit > mask).then_some(mask | bit)
    })
}
