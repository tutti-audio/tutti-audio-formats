//! Writing of scale factors.

use crate::bands::Bands;
use crate::bit_writer::BitWriter;
use crate::frame_decoder::EMPHASIS;
use crate::header::{Header, Version};
use crate::scale_factors::{first_version_layout, second_version_layout};

/// The scale factors of a granule, and how they are stored.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EncodedScaleFactors {
    /// The stored values, from which the emphasis is subtracted.
    values: [u8; 39],
    /// The number that selects the sizes.
    pub(crate) sizes: u32,
    pub(crate) has_emphasis: bool,
    bit_counts: [u32; 4],
    group_lens: [usize; 4],
    pub(crate) reused_groups: [bool; 4],
}

impl EncodedScaleFactors {
    /// Finds the shortest way to store scale factors, which must not be larger than
    /// [`max_scale_factor`].
    pub(crate) fn new(values: [u8; 39], header: &Header, bands: &Bands) -> Self {
        let is_first_version = header.version == Version::Mpeg1;
        let layout = |sizes: u32| {
            if is_first_version {
                first_version_layout(sizes as usize, bands)
            } else {
                second_version_layout(sizes, bands, false)
            }
        };
        let can_have_emphasis = bands.long_count > 0
            && values
                .iter()
                .zip(EMPHASIS)
                .all(|(&value, emphasis)| value >= emphasis);
        let mut lower_values = values;
        if can_have_emphasis {
            for (value, emphasis) in lower_values.iter_mut().zip(EMPHASIS) {
                *value -= emphasis;
            }
        }
        // MPEG-2 has emphasis if the number is at least 500.
        let choices = if is_first_version {
            [(0..16, false), (0..16, true)]
        } else {
            [(0..500, false), (500..512, true)]
        };
        let mut best: Option<(usize, Self)> = None;
        for (sizes, has_emphasis) in choices {
            if has_emphasis && !can_have_emphasis {
                continue;
            }
            let values = if has_emphasis { lower_values } else { values };
            for sizes in sizes {
                let (bit_counts, group_lens) = layout(sizes);
                let mut start = 0;
                let is_sufficient = bit_counts.iter().zip(group_lens).all(|(&bits, len)| {
                    let range = start..start + len;
                    start += len;
                    values[range]
                        .iter()
                        .all(|&value| u32::from(value) >> bits == 0)
                });
                let len = group_lens
                    .iter()
                    .zip(bit_counts)
                    .map(|(&len, bits)| len * bits as usize);
                let len: usize = len.sum();
                if is_sufficient && best.as_ref().is_none_or(|&(best, _)| len < best) {
                    let choice = Self {
                        values,
                        sizes,
                        has_emphasis,
                        bit_counts,
                        group_lens,
                        reused_groups: [false; 4],
                    };
                    best = Some((len, choice));
                }
            }
        }
        best.expect("the scale factors are in the range of the format")
            .1
    }

    /// Leaves out the groups that are the same as in the first granule of the frame.
    ///
    /// Both granules must have long blocks.
    pub(crate) fn reuse(&mut self, first: &Self) {
        let mut start = 0;
        for (is_reused, len) in self.reused_groups.iter_mut().zip(self.group_lens) {
            let range = start..start + len;
            start += len;
            *is_reused = self.values[range.clone()] == first.values[range];
        }
    }

    pub(crate) fn bit_count(&self) -> usize {
        self.groups()
            .map(|(values, bits)| values.len() * bits as usize)
            .sum()
    }

    pub(crate) fn write(&self, bits: &mut BitWriter) {
        for (values, bit_count) in self.groups() {
            for &value in values {
                bits.write(value.into(), bit_count);
            }
        }
    }

    /// Returns the groups that are stored, with their number of bits per value.
    fn groups(&self) -> impl Iterator<Item = (&[u8], u32)> {
        let mut start = 0;
        (0..4).filter_map(move |group| {
            let range = start..start + self.group_lens[group];
            start = range.end;
            (!self.reused_groups[group]).then(|| (&self.values[range], self.bit_counts[group]))
        })
    }
}

/// Returns the largest scale factor that the band with this index can have.
pub(crate) fn max_scale_factor(bands: &Bands, index: usize) -> u8 {
    let last_start = if bands.long_count > 0 { 21 } else { 36 };
    let small_start = if bands.long_count > 0 { 11 } else { 18 };
    if index >= last_start {
        0
    } else if index >= small_start {
        7
    } else {
        15
    }
}
