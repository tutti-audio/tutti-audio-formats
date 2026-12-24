//! Conversion of joint stereo to the left and the right channel.

use core::f32::consts::FRAC_1_SQRT_2;

use crate::bands::Bands;
#[cfg(not(any(feature = "std", test)))]
use crate::float::SingleFloat;
use crate::header::{GRANULE_LEN, Header, Version};
use crate::scale_factors::ScaleFactors;
use crate::side_info::Granule;

/// Converts the spectra of a granule to the left and the right channel.
///
/// `granule`, `bands` and `positions` are those of the second channel.
pub(crate) fn decode_stereo(
    spectra: &mut [[f32; GRANULE_LEN]; 2],
    header: &Header,
    granule: &Granule,
    bands: &Bands,
    positions: &ScaleFactors,
) {
    let [first, second] = spectra;
    if !header.has_intensity {
        if header.has_mid_side {
            decode_mid_side(first, second);
        }
        return;
    }

    let all_bands = bands.as_slice();
    // Intensity stereo is used in the bands after the last one that the second channel contains.
    let is_used = |index: usize| {
        let band = all_bands[index];
        second[band.start..band.end]
            .iter()
            .any(|&value| value != 0.0)
    };
    // The end of the used bands for each short window, and for long windows.
    let mut used_ends = [0; 3];
    for index in (0..all_bands.len()).filter(|&index| is_used(index)) {
        match all_bands[index].window {
            Some(window) => used_ends[window] = index + 1,
            None => used_ends = [index + 1; 3],
        }
    }
    let used_end = used_ends.into_iter().max().unwrap_or_default();
    let has_intensity = |index: usize| match all_bands[index].window {
        Some(window) => index >= used_ends[window],
        None => index >= used_end,
    };

    for (index, band) in all_bands.iter().enumerate() {
        let first = &mut first[band.start..band.end];
        let second = &mut second[band.start..band.end];
        // The last band has no position. It uses the one of the previous band, or the neutral one if
        // the second channel contains the previous band. The standard does not state the latter, but
        // the reference decoder does it.
        let window_count = if band.window.is_some() { 3 } else { 1 };
        let position = if index + window_count < all_bands.len() {
            positions.position(index)
        } else if has_intensity(index - window_count) {
            positions.position(index - window_count)
        } else {
            Some(match header.version {
                Version::Mpeg1 => 3,
                Version::Mpeg2 | Version::Mpeg25 => 0,
            })
        };
        match position.filter(|_| has_intensity(index)) {
            Some(position) => {
                let [left, right] = intensity_factors(header, granule, position);
                for (first, second) in first.iter_mut().zip(second) {
                    let value = *first;
                    *first = value * left;
                    *second = value * right;
                }
            }
            None if header.has_mid_side => decode_mid_side(first, second),
            None => {}
        }
    }
}

fn decode_mid_side(first: &mut [f32], second: &mut [f32]) {
    for (first, second) in first.iter_mut().zip(second) {
        let (mid, side) = (*first, *second);
        *first = (mid + side) * FRAC_1_SQRT_2;
        *second = (mid - side) * FRAC_1_SQRT_2;
    }
}

/// Returns the factors of the left and the right channel.
fn intensity_factors(header: &Header, granule: &Granule, position: u8) -> [f32; 2] {
    if header.version == Version::Mpeg1 {
        // tan(position * pi / 12) is the ratio of the channels.
        let (sine, cosine) = (f32::from(position) * core::f32::consts::PI / 12.0).sin_cos();
        return [sine / (sine + cosine), cosine / (sine + cosine)];
    }
    let base = if granule.scale_factor_sizes & 1 == 0 {
        FRAC_1_SQRT_2.sqrt()
    } else {
        FRAC_1_SQRT_2
    };
    let factor = base.powi(i32::from(position.div_ceil(2)));
    if position % 2 == 1 {
        [factor, 1.0]
    } else {
        [1.0, factor]
    }
}
