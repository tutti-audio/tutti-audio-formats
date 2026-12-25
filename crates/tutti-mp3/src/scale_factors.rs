//! Scale factors, which control the precision of each band.

use crate::bands::Bands;
use crate::bit_reader::BitReader;
use crate::header::{Header, Version};
use crate::side_info::Granule;

/// The scale factors of one channel.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScaleFactors {
    /// The scale factor of each band. The last band of each window has none.
    pub(crate) values: [u8; 39],
    /// The lowest value of each band that is not a valid position for intensity stereo.
    position_limits: [u8; 39],
}

impl Default for ScaleFactors {
    fn default() -> Self {
        Self {
            values: [0; 39],
            position_limits: [7; 39],
        }
    }
}

impl ScaleFactors {
    /// Reads the scale factors of `channel`.
    ///
    /// `self` contains the ones of the previous granule, which can be reused.
    pub(crate) fn read(
        &mut self,
        bits: &mut BitReader<'_>,
        header: &Header,
        granule: &Granule,
        bands: &Bands,
        channel: usize,
    ) {
        let is_intensity_position = header.has_intensity && channel == 1;
        let (bit_counts, group_lens) = if header.version == Version::Mpeg1 {
            first_version_layout(granule.scale_factor_sizes as usize, bands)
        } else {
            second_version_layout(granule.scale_factor_sizes, bands, is_intensity_position)
        };
        let mut start = 0;
        for (group, (bit_count, len)) in bit_counts.into_iter().zip(group_lens).enumerate() {
            let range = start..start + len;
            start += len;
            // Only granules with long windows can reuse the scale factors.
            if granule.reused_groups[group] && bands.long_count == 22 {
                continue;
            }
            for value in &mut self.values[range.clone()] {
                *value = bits.read(bit_count) as u8;
            }
            self.position_limits[range].fill(match header.version {
                Version::Mpeg1 => 7,
                // The position 0 is valid if the positions have no bits.
                _ if bit_count == 0 => u8::MAX,
                _ => (1 << bit_count) - 1,
            });
        }
        self.values[start..].fill(0);
    }
}

impl ScaleFactors {
    /// Returns the position of a band for intensity stereo, if it is valid.
    pub(crate) fn position(&self, band: usize) -> Option<u8> {
        let position = self.values[band];
        (position < self.position_limits[band]).then_some(position)
    }
}

/// Returns the number of bits of the scale factors in each group, and the sizes of the groups.
pub(crate) fn first_version_layout(sizes: usize, bands: &Bands) -> ([u32; 4], [usize; 4]) {
    const BIT_COUNTS: [(u32, u32); 16] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (0, 3),
        (3, 0),
        (1, 1),
        (1, 2),
        (1, 3),
        (2, 1),
        (2, 2),
        (2, 3),
        (3, 1),
        (3, 2),
        (3, 3),
        (4, 2),
        (4, 3),
    ];
    let (low, high) = BIT_COUNTS[sizes];
    let lens = match bands.long_count {
        22 => [6, 5, 5, 5],
        0 => [9, 9, 9, 9],
        _ => [8, 9, 9, 9],
    };
    ([low, low, high, high], lens)
}

/// Returns the number of bits of the scale factors in each group, and the sizes of the groups,
/// for MPEG-2.
pub(crate) fn second_version_layout(
    sizes: u32,
    bands: &Bands,
    is_intensity_position: bool,
) -> ([u32; 4], [usize; 4]) {
    /// The number of choices for the number of bits in each group, and the sizes of the groups for
    /// long, short and mixed windows.
    type Layout = ([u32; 4], [[usize; 4]; 3]);
    const LAYOUTS: [Layout; 3] = [
        ([5, 5, 4, 4], [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]]),
        ([5, 5, 4, 1], [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]]),
        (
            [4, 3, 1, 1],
            [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
        ),
    ];
    const POSITION_LAYOUTS: [Layout; 3] = [
        (
            [5, 6, 6, 1],
            [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]],
        ),
        ([4, 4, 4, 1], [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]]),
        ([4, 3, 1, 1], [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]]),
    ];
    let (mut rest, layouts) = if is_intensity_position {
        (sizes >> 1, POSITION_LAYOUTS)
    } else {
        (sizes, LAYOUTS)
    };
    let window = match bands.long_count {
        22 => 0,
        0 => 1,
        _ => 2,
    };
    for (choices, lens) in layouts {
        let combinations: u32 = choices.iter().product();
        if rest < combinations {
            let mut bit_counts = [0; 4];
            for (bit_count, choices) in bit_counts.iter_mut().zip(choices).rev() {
                *bit_count = rest % choices;
                rest /= choices;
            }
            return (bit_counts, lens[window]);
        }
        rest -= combinations;
    }
    unreachable!("the layouts cover all 512 or 256 numbers")
}
