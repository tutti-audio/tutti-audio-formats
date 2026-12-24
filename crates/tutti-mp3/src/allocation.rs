//! The numbers of levels that the samples of a subband can have in Layers I and II.

use crate::header::{Header, Layer, Version};

/// Subbands with the same choice of numbers.
#[derive(Debug)]
pub(crate) struct AllocationGroup {
    /// The number of subbands.
    pub(crate) len: usize,
    /// The size of the index in bits.
    pub(crate) index_bits: u32,
    /// The numbers of levels by index, where 0 means that there are no samples.
    pub(crate) level_counts: &'static [u16],
}

const fn group(len: usize, index_bits: u32, level_counts: &'static [u16]) -> AllocationGroup {
    AllocationGroup {
        len,
        index_bits,
        level_counts,
    }
}

/// Layer I. The last index is not allowed.
const LAYER_I: &[AllocationGroup] = &[group(
    32,
    4,
    &[
        0, 3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16_383, 32_767,
    ],
)];

const LOW_SUBBANDS: &[u16] = &[
    0, 3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16_383, 32_767, 65_535,
];
const MIDDLE_SUBBANDS: &[u16] = &[
    0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 65_535,
];
const HIGH_SUBBANDS: &[u16] = &[0, 3, 5, 7, 9, 15, 31, 65_535];
const HIGHEST_SUBBANDS: &[u16] = &[0, 3, 5, 65_535];

/// Layer II with 27 subbands (ETSI TS 103 466, table 4).
const NARROW: &[AllocationGroup] = &[
    group(3, 4, LOW_SUBBANDS),
    group(8, 4, MIDDLE_SUBBANDS),
    group(12, 3, HIGH_SUBBANDS),
    group(4, 2, HIGHEST_SUBBANDS),
];
/// Layer II with 30 subbands.
const WIDE: &[AllocationGroup] = &[
    group(3, 4, LOW_SUBBANDS),
    group(8, 4, MIDDLE_SUBBANDS),
    group(12, 3, HIGH_SUBBANDS),
    group(7, 2, HIGHEST_SUBBANDS),
];

const LOW_RATE: &[u16] = &[
    0, 3, 5, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16_383, 32_767,
];
const LOW_RATE_HIGH_SUBBANDS: &[u16] = &[0, 3, 5, 9, 15, 31, 63, 127];

/// Layer II at low bit rates (ETSI TS 103 466, table 5).
const LOW_BIT_RATE: &[AllocationGroup] =
    &[group(2, 4, LOW_RATE), group(6, 3, LOW_RATE_HIGH_SUBBANDS)];
/// Layer II at low bit rates and 32 kHz.
const LOW_BIT_RATE_32_KHZ: &[AllocationGroup] =
    &[group(2, 4, LOW_RATE), group(10, 3, LOW_RATE_HIGH_SUBBANDS)];

/// Layer II of MPEG-2 (ETSI TS 103 466, table 6).
const LOW_SAMPLE_RATE: &[AllocationGroup] = &[
    group(
        4,
        4,
        &[
            0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16_383,
        ],
    ),
    group(7, 3, LOW_RATE_HIGH_SUBBANDS),
    group(19, 2, &[0, 3, 5, 9]),
];

/// Returns the subbands of a frame in ascending order. There are no samples for those after them.
pub(crate) fn allocation_groups(header: &Header) -> &'static [AllocationGroup] {
    if header.layer == Layer::First {
        return LAYER_I;
    }
    if header.version != Version::Mpeg1 {
        return LOW_SAMPLE_RATE;
    }
    // A bit rate that the header does not state is a high one.
    let bit_rate = header
        .bit_rate
        .map_or(u32::MAX, |bit_rate| bit_rate / header.channel_count as u32);
    match (bit_rate, header.sample_rate) {
        (..56_000, 32_000) => LOW_BIT_RATE_32_KHZ,
        (..56_000, _) => LOW_BIT_RATE,
        (..96_000, _) | (_, 48_000) => NARROW,
        _ => WIDE,
    }
}
