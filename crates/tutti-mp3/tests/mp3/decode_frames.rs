//! Tests of all features of the format, with frames that have random contents.
//!
//! The expected samples are the output of FFmpeg 8.1.3 for intensity stereo, and of libmpg123 1.32.10
//! for the other formats. The exception is `intensity_last_band`: both decoders differ there from the
//! conformance streams of the standard, unlike minimp3, whose output is used.

use crate::frame::{Format, LONG, Mode, SHORT, START, STOP, SecondChannel};
use crate::{assert_seeking_is_exact, assert_similar, decode};

macro_rules! test_formats {
    ($($name:ident: $format:expr,)*) => {
        $(
            #[test]
            fn $name() {
                let file = $format.random_file(FRAME_COUNT);
                let samples = decode(&file);
                let expected = include_bytes!(concat!("../data/", stringify!($name), ".f32"));
                let expected = expected.as_chunks().0;
                let expected: Vec<_> = expected.iter().map(|&bytes| f32::from_le_bytes(bytes)).collect();
                assert_similar(&samples, &expected, 3e-5);
                assert_seeking_is_exact(&file, (0..4000).step_by(97));
            }
        )*
    };
}

const FRAME_COUNT: usize = 6;

/// Granules with any type of window that is not short.
const LONG_TYPES: &[u32] = &[LONG, START, STOP];

test_formats! {
    long_blocks: Format { mode: Mode::MidSide, has_checksum: true, ..Format::DEFAULT },
    short_blocks: Format { rate: 1, mode: Mode::Mono, block_types: &[SHORT], ..Format::DEFAULT },
    mixed_blocks: Format { rate: 2, block_types: &[SHORT], has_mixed_blocks: true, ..Format::DEFAULT },
    intensity: Format { mode: Mode::Intensity, block_types: LONG_TYPES, has_mixed_blocks: true, ..Format::DEFAULT },
    intensity_short_blocks: Format { mode: Mode::MidSideAndIntensity, block_types: &[SHORT], ..Format::DEFAULT },
    intensity_last_band: Format {
        version: 3,
        rate: 1,
        bit_rate: 14,
        mode: Mode::Intensity,
        second_channel: SecondChannel::Long,
        ..Format::DEFAULT
    },
    second_version: Format { version: 2, rate: 1, mode: Mode::MidSide, block_types: &[LONG, START, SHORT, STOP], ..Format::DEFAULT },
    second_version_mixed_blocks: Format { version: 2, rate: 2, mode: Mode::Mono, block_types: &[SHORT], has_mixed_blocks: true, ..Format::DEFAULT },
    second_version_intensity: Format { version: 2, mode: Mode::MidSideAndIntensity, block_types: LONG_TYPES, has_mixed_blocks: true, ..Format::DEFAULT },
    second_version_intensity_short_blocks: Format { version: 2, rate: 2, mode: Mode::Intensity, block_types: &[SHORT], ..Format::DEFAULT },
    extension: Format { version: 3, rate: 2, mode: Mode::Stereo, block_types: LONG_TYPES, has_mixed_blocks: true, ..Format::DEFAULT },
    extension_intensity: Format { version: 3, rate: 1, mode: Mode::Intensity, block_types: LONG_TYPES, has_mixed_blocks: true, ..Format::DEFAULT },
    extension_short_blocks: Format { version: 3, rate: 2, mode: Mode::Mono, block_types: &[SHORT], ..Format::DEFAULT },
}

/// Bands with an invalid position are not converted from intensity stereo.
///
/// MPEG-1 defines that 7 is invalid, and MPEG-2 the largest number for the size of the position.
#[test]
fn invalid_positions() {
    for version in 1..=3 {
        for (block_types, has_mixed_blocks) in [(LONG_TYPES, false), (&[SHORT], false)] {
            let format = Format {
                version,
                mode: Mode::Intensity,
                block_types,
                has_mixed_blocks,
                second_channel: SecondChannel::Empty,
                ..Format::DEFAULT
            };
            let samples = decode(&format.random_file(FRAME_COUNT));
            let frames = samples.as_chunks::<2>().0;
            assert!(frames.iter().any(|[left, _]| *left != 0.0));
            assert!(frames.iter().all(|[_, right]| *right == 0.0));

            let format = Format {
                mode: Mode::MidSideAndIntensity,
                ..format
            };
            let samples = decode(&format.random_file(FRAME_COUNT));
            let frames = samples.as_chunks::<2>().0;
            assert!(frames.iter().any(|[left, _]| *left != 0.0));
            assert!(frames.iter().all(|[left, right]| left == right));
        }
    }
}
