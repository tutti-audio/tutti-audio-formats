//! A [`ChannelMap`] as a `fmt ` chunk states it: a speaker mask, or the ambisonic sub-format.

use tutti_buffers::{
    AmbisonicFormat, AmbisonicOrder, ChannelCount, ChannelMap, Origin, Speaker, SpeakerArrangement,
};

/// `ksmedia.h`'s `SPEAKER_*`: the speaker of bit `i` is entry `i`.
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

/// What an extensible `fmt ` chunk says of the channels, beside their count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stated {
    /// The speakers of the mask's bits, in ascending order. Channels past the last bit feed none.
    Mask(u32),
    /// Furse-Malham B-format, the `AMBISONIC_B_FORMAT` sub-formats.
    AmbisonicB,
}

impl Stated {
    /// How a file states `map`, or `None` when it cannot.
    pub(crate) fn of(map: &ChannelMap) -> Option<Self> {
        match map {
            ChannelMap::Discrete(_) => Some(Self::Mask(0)),
            ChannelMap::Ambisonic(format) => {
                (AmbisonicFormat::fuma(format.order()) == Some(*format)).then_some(Self::AmbisonicB)
            }
            ChannelMap::Speakers(speakers) => mask_of(speakers.as_slice()).map(Self::Mask),
        }
    }

    /// The map of `count` channels stated this way.
    pub(crate) fn map(self, count: ChannelCount) -> ChannelMap {
        match self {
            Self::Mask(0) => ChannelMap::Discrete(count),
            Self::Mask(mask) => {
                let bits = (0..u32::BITS).filter(|bit| mask >> bit & 1 == 1);
                let speakers = bits
                    .map(|bit| {
                        SPEAKERS
                            .get(bit as usize)
                            .copied()
                            .unwrap_or(Speaker::Unknown(bit as u16))
                    })
                    .chain(core::iter::repeat(Speaker::Unassigned))
                    .take(count.count());
                SpeakerArrangement::from_format(speakers)
                    .map_or(ChannelMap::Discrete(count), ChannelMap::Speakers)
            }
            Self::AmbisonicB => AmbisonicOrder::from_channels(count)
                .and_then(AmbisonicFormat::fuma)
                .map_or(ChannelMap::Discrete(count), ChannelMap::Ambisonic),
        }
    }
}

/// The mask of `speakers`: named ones in ascending bit order, at least one, then any number that
/// feed no speaker. A mask states no other list.
fn mask_of(speakers: &[Speaker]) -> Option<u32> {
    let named = speakers
        .iter()
        .position(|s| s.is_unassigned())
        .unwrap_or(speakers.len());
    let (named, rest) = speakers.split_at(named);
    if named.is_empty() || !rest.iter().all(|s| s.is_unassigned()) {
        return None;
    }
    named.iter().try_fold(0u32, |mask, speaker| {
        let bit = 1 << SPEAKERS.iter().position(|s| s == speaker)?;
        (bit > mask).then_some(mask | bit)
    })
}

/// The map of a file whose `fmt ` chunk states a count and nothing else. One channel is mono and
/// two are left and right by the format's definition; a wider count is a guess.
pub(crate) fn map_of_count(count: ChannelCount) -> (ChannelMap, Origin) {
    let origin = if count.count() <= 2 {
        Origin::Stated
    } else {
        Origin::Guessed
    };
    (ChannelMap::default_for(count), origin)
}
