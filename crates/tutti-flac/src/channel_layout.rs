//! Conversion between a [`ChannelMap`] and the speaker mask of a FLAC file.

use tutti_buffers::{ChannelCount, ChannelMap, Speaker, SpeakerArrangement};

/// The speakers of a speaker mask, indexed by bit (RFC 9639, section 8.6.2).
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

/// The speaker masks of files that do not store one, for 1 to 8 channels (RFC 9639, section
/// 9.1.3).
const DEFAULT_MASKS: [u32; 8] = [0x4, 0x3, 0x7, 0x33, 0x37, 0x3F, 0x70F, 0x63F];

/// How a file stores a channel map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelLayout {
    /// The default for the channel count, which is not stored.
    Default,
    /// A mask with one bit per speaker. Channels are stored in ascending bit order, and channels
    /// beyond the last set bit have no speaker.
    SpeakerMask(u32),
}

impl ChannelLayout {
    /// Returns the layout that represents `channel_map`, or `None` if there is none.
    #[cfg(feature = "std")]
    pub(crate) fn from_channel_map(channel_map: &ChannelMap) -> Option<Self> {
        let mask = match channel_map {
            ChannelMap::Discrete(_) => 0,
            ChannelMap::Ambisonic(_) => return None,
            ChannelMap::Speakers(speakers) => speaker_mask(speakers.as_slice())?,
        };
        let default_mask = DEFAULT_MASKS.get(channel_map.channels().count().checked_sub(1)?);
        Some(if default_mask == Some(&mask) {
            Self::Default
        } else {
            Self::SpeakerMask(mask)
        })
    }

    /// Returns the channel map that the layout represents.
    pub(crate) fn to_channel_map(self, channel_count: ChannelCount) -> ChannelMap {
        let mask = match self {
            Self::Default => channel_count
                .count()
                .checked_sub(1)
                .and_then(|index| DEFAULT_MASKS.get(index).copied())
                .unwrap_or(0),
            Self::SpeakerMask(mask) => mask,
        };
        if mask == 0 {
            return ChannelMap::Discrete(channel_count);
        }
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
        SpeakerArrangement::from_format(speakers)
            .map_or(ChannelMap::Discrete(channel_count), ChannelMap::Speakers)
    }
}

/// Returns the mask of `speakers`.
///
/// Returns `None` unless `speakers` is one or more speakers in ascending bit order, followed only
/// by unassigned channels.
#[cfg(feature = "std")]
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
