//! Conversion of the speakers of a file to a [`ChannelMap`].

use symphonia::core::audio::Channels;
use symphonia::core::meta::{MetadataRevision, RawValue};
use tutti_buffers::{ChannelCount, ChannelMap, Speaker, SpeakerArrangement};

/// The speakers of a speaker mask, indexed by bit.
///
/// The mask of a FLAC file (RFC 9639, section 8.6.2) and `symphonia` both use these bits.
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

/// The name of the Vorbis comment field that stores the speaker mask of a FLAC file.
const SPEAKER_MASK_FIELD: &str = "WAVEFORMATEXTENSIBLE_CHANNEL_MASK";

/// Returns the channel map of `channels`, whose samples are in ascending bit order.
pub(crate) fn to_channel_map(channels: &Channels) -> Option<ChannelMap> {
    let channel_count = u16::try_from(channels.count()).ok().filter(|&n| n > 0)?;
    let channel_count = ChannelCount::from(channel_count);
    Some(match channels {
        // `symphonia` names the channel of a mono file "front left".
        _ if channel_count == ChannelCount::MONO => ChannelMap::MONO,
        Channels::Positioned(positions) => u32::try_from(positions.bits())
            .map_or(ChannelMap::Discrete(channel_count), |mask| {
                from_speaker_mask(mask, channel_count)
            }),
        _ => ChannelMap::Discrete(channel_count),
    })
}

/// Returns the speaker mask in the metadata of a FLAC file, if there is a valid one.
pub(crate) fn find_speaker_mask(metadata: &MetadataRevision) -> Option<u32> {
    let tag = metadata
        .media
        .tags
        .iter()
        .find(|tag| tag.raw.key.eq_ignore_ascii_case(SPEAKER_MASK_FIELD))?;
    let RawValue::String(value) = &tag.raw.value else {
        return None;
    };
    let digits = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))?;
    u32::from_str_radix(digits, 16).ok()
}

/// Returns the channel map of a speaker mask. Channels beyond the last set bit have no speaker.
pub(crate) fn from_speaker_mask(mask: u32, channel_count: ChannelCount) -> ChannelMap {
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
        .chain(std::iter::repeat(Speaker::Unassigned))
        .take(channel_count.count());
    SpeakerArrangement::from_format(speakers)
        .map_or(ChannelMap::Discrete(channel_count), ChannelMap::Speakers)
}
