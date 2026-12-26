//! The conversion of a spectrum to whole numbers, with steps that keep the noise below a limit.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::bands::Bands;
use crate::bit_writer::BitWriter;
#[cfg(not(any(feature = "std", test)))]
use crate::float::SingleFloat;
use crate::frame_decoder::{exp2_quarters, magnitudes};
use crate::header::{GRANULE_LEN, Header, Version};
use crate::huffman_encoder::{Division, HuffmanEncoder, MAX_VALUE, bands};
use crate::masking::Noise;
use crate::scale_factor_encoder::{EncodedScaleFactors, max_scale_factor};
use crate::side_info::{BlockType, Granule};

/// The number that is added to a value before removing its fractional digits.
///
/// The values are farther apart when they are larger, so that the middle between two of them is
/// below a half in the scale of the numbers.
const ROUNDING: f32 = 0.4054;
/// The range of the step sizes, which are the fourth roots of powers of two with this exponent.
const EXPONENTS: core::ops::RangeInclusive<i32> = -140..=45;
/// The largest number of bits of a granule that can be stored.
pub(crate) const MAX_GRANULE_BITS: usize = (1 << 12) - 1;

/// The functions and codes that are the same for all granules.
#[derive(Debug)]
pub(crate) struct Quantizer {
    huffman: HuffmanEncoder,
    /// The absolute values of a spectrum, by the number that is stored.
    magnitudes: Vec<f32>,
}

/// The spectrum of a granule, and the noise that it can have.
#[derive(Debug)]
pub(crate) struct Spectrum {
    block_type: BlockType,
    bands: Bands,
    /// The values in the order in which they are stored.
    values: Box<[f32; GRANULE_LEN]>,
    /// The absolute values to the power of 3 / 4.
    roots: Box<[f32; GRANULE_LEN]>,
    limits: Vec<BandLimit>,
}

/// The noise of a band.
#[derive(Clone, Debug)]
struct BandLimit {
    energy: f32,
    /// The energy of the noise that is not audible.
    noise: f32,
    /// The largest exponent of the step size whose noise is that of a small step, for a limit of 1.
    estimate: f32,
    /// The smallest exponent with which all values can be stored.
    min_exponent: i32,
    /// The noise for each exponent, or a negative number if it was not calculated yet.
    known: Vec<f32>,
}

/// A spectrum as whole numbers.
#[derive(Clone, Debug)]
pub(crate) struct QuantizedGranule {
    values: Box<[u16; GRANULE_LEN]>,
    /// The exponent of the step size of the bands with a scale factor of zero.
    exponent: i32,
    window_gains: [u32; 3],
    has_large_steps: bool,
    scale_factors: EncodedScaleFactors,
    division: Division,
}

impl QuantizedGranule {
    /// Returns the number of bits of the scale factors and the spectrum.
    pub(crate) fn bit_count(&self) -> usize {
        self.scale_factors.bit_count() + self.division.bit_count
    }
}

impl Spectrum {
    /// Prepares a spectrum, whose noise can have the energy `noise` for each value.
    ///
    /// The values and the noise of the three short windows are interleaved.
    pub(crate) fn new(
        header: &Header,
        block_type: BlockType,
        spectrum: &[f32; GRANULE_LEN],
        noise: &Noise,
    ) -> Self {
        let bands = bands(header, block_type);
        let mut values = Box::new([0.0; GRANULE_LEN]);
        let mut roots = Box::new([0.0; GRANULE_LEN]);
        let limits = bands
            .as_slice()
            .iter()
            .map(|band| {
                let len = band.end - band.start;
                let mut limit = BandLimit {
                    energy: 0.0,
                    noise: 0.0,
                    estimate: 0.0,
                    min_exponent: 0,
                    known: alloc::vec![-1.0; EXPONENTS.count()],
                };
                let (mut max, mut root_sum) = (0.0f32, 0.0);
                for index in 0..len {
                    // The first window has the values at the start of the interleaved ones.
                    let source = match band.window {
                        Some(window) => band.start - window * len + 3 * index + window,
                        None => band.start + index,
                    };
                    let value = spectrum[source];
                    let root = value.abs().sqrt();
                    values[band.start + index] = value;
                    roots[band.start + index] = (value.abs() * root).sqrt();
                    limit.energy += value * value;
                    limit.noise += noise[source];
                    root_sum += root;
                    max = max.max(value.abs());
                }
                // The distance between values is the step to the power of 3 / 4, multiplied by 4 / 3 of
                // the fourth root of the value. The energy of the rounding errors is a twelfth of its
                // square.
                limit.estimate = 8.0 / 3.0 * (6.75 / root_sum.max(1e-20)).log2();
                let largest = f32::from(MAX_VALUE - 1).powf(4.0 / 3.0);
                limit.min_exponent = (4.0 * (max / largest).max(1e-12).log2()).ceil() as i32 + 1;
                limit
            })
            .collect();
        Self {
            block_type,
            bands,
            values,
            roots,
            limits,
        }
    }

    /// Returns approximately how many bits are necessary.
    pub(crate) fn information(&self) -> f32 {
        let bands = self.bands.as_slice().iter().zip(&self.limits);
        let bits = bands.map(|(band, limit)| {
            let ratio = limit.energy / limit.noise.max(1e-30);
            (band.end - band.start) as f32 * (1.0 + ratio).log2()
        });
        bits.sum()
    }
}

impl Quantizer {
    pub(crate) fn new() -> Self {
        Self {
            huffman: HuffmanEncoder::new(),
            magnitudes: magnitudes(),
        }
    }

    /// Converts a spectrum with noise that is `noise_factor` times as large as the limit.
    pub(crate) fn quantize(
        &self,
        header: &Header,
        spectrum: &mut Spectrum,
        noise_factor: f32,
    ) -> QuantizedGranule {
        let Spectrum {
            block_type,
            bands,
            values,
            roots,
            limits,
        } = spectrum;
        let bands: &Bands = bands;
        // The largest exponent of each band, or `None` if the band can be zero.
        let mut exponents = [None; 39];
        for ((exponent, band), limit) in exponents
            .iter_mut()
            .zip(bands.as_slice())
            .zip(limits.iter_mut())
        {
            let range = band.start..band.end;
            *exponent = self.find_exponent(
                &values[range.clone()],
                &roots[range],
                limit,
                limit.noise * noise_factor,
            );
        }
        let small = Steps::new(&exponents, bands, false);
        let mut steps = if small.is_limited {
            Steps::new(&exponents, bands, true)
        } else {
            small
        };

        // A step can be smaller than the one that was found, but not so small that a value is too large.
        let missing = bands.as_slice().iter().enumerate().map(|(index, _)| {
            let is_used = exponents[index].is_some();
            let missing = limits[index].min_exponent - steps.exponent(bands, index);
            if is_used { missing } else { 0 }
        });
        steps.exponent += missing.max().unwrap_or(0).max(0);

        let mut quantized = Box::new([0; GRANULE_LEN]);
        for (index, band) in bands.as_slice().iter().enumerate() {
            // Without a limit, the noise of zeros is not audible, but that of other values could be.
            if exponents[index].is_none() {
                continue;
            }
            let exponent = steps.exponent(bands, index);
            let factor = root_factor(exponent);
            let range = band.start..band.end;
            for (output, root) in quantized[range.clone()].iter_mut().zip(&roots[range]) {
                *output = (root * factor + ROUNDING) as u16;
            }
        }
        let division = self.huffman.divide(&quantized, header, *block_type);
        QuantizedGranule {
            values: quantized,
            exponent: steps.exponent,
            window_gains: steps.window_gains,
            has_large_steps: steps.has_large_steps,
            scale_factors: EncodedScaleFactors::new(steps.scale_factors, header, bands),
            division,
        }
    }

    /// Returns the largest exponent whose noise is at most `limit`, or `None` if zeros are
    /// sufficient.
    fn find_exponent(
        &self,
        values: &[f32],
        roots: &[f32],
        band: &mut BandLimit,
        limit: f32,
    ) -> Option<i32> {
        if band.energy <= limit {
            return None;
        }
        let (first, last) = EXPONENTS.into_inner();
        let min = band.min_exponent.clamp(first, last);
        let mut noise = |exponent: i32| {
            let known = &mut band.known[(exponent - first) as usize];
            if *known < 0.0 {
                *known = self.noise(values, roots, exponent);
            }
            *known
        };
        let estimate = band.estimate + 8.0 / 3.0 * limit.max(1e-30).log2();
        let mut exponent = (estimate as i32).clamp(min, last);
        if noise(exponent) <= limit {
            while exponent < last && noise(exponent + 1) <= limit {
                exponent += 1;
            }
        } else {
            while exponent > min && noise(exponent) > limit {
                exponent -= 1;
            }
        }
        Some(exponent)
    }

    /// Returns the energy of the rounding errors.
    fn noise(&self, values: &[f32], roots: &[f32], exponent: i32) -> f32 {
        let factor = root_factor(exponent);
        let step = exp2_quarters(exponent);
        let errors = values.iter().zip(roots).map(|(value, root)| {
            let index = (root * factor + ROUNDING) as usize;
            let error = value.abs() - self.magnitudes[index.min(self.magnitudes.len() - 1)] * step;
            error * error
        });
        errors.sum()
    }

    /// Leaves out scale factors that are the same as in the first granule of the frame.
    pub(crate) fn reuse_scale_factors(
        header: &Header,
        first: (&Spectrum, &QuantizedGranule),
        second: (&Spectrum, &mut QuantizedGranule),
    ) {
        let is_short = |spectrum: &Spectrum| spectrum.block_type == BlockType::Short;
        if header.version == Version::Mpeg1 && !is_short(first.0) && !is_short(second.0) {
            second.1.scale_factors.reuse(&first.1.scale_factors);
        }
    }

    /// Writes the scale factors and the spectrum, and returns the configuration.
    pub(crate) fn write(
        &self,
        bits: &mut BitWriter,
        spectrum: &Spectrum,
        quantized: &QuantizedGranule,
    ) -> (Granule, [usize; 2]) {
        let QuantizedGranule {
            division,
            scale_factors,
            ..
        } = quantized;
        let granule = Granule {
            bit_count: quantized.bit_count(),
            paired_len: division.paired_len,
            gain: (quantized.exponent + 210) as u32,
            scale_factor_sizes: scale_factors.sizes,
            block_type: spectrum.block_type,
            is_mixed: false,
            tables: division.tables,
            region_ends: division.region_ends,
            window_gains: quantized.window_gains,
            has_emphasis: scale_factors.has_emphasis,
            has_large_steps: quantized.has_large_steps,
            has_second_quad_table: division.has_second_quad_table,
            reused_groups: scale_factors.reused_groups,
        };
        let start = bits.len();
        scale_factors.write(bits);
        self.huffman
            .write(bits, &quantized.values, &granule, |index| {
                spectrum.values[index] < 0.0
            });
        debug_assert_eq!(bits.len() - start, granule.bit_count);
        (granule, division.region_bands)
    }
}

/// Returns the factor from the root of a value to its number.
fn root_factor(exponent: i32) -> f32 {
    (-0.1875 * exponent as f32).exp2()
}

/// The step sizes of a granule.
#[derive(Clone, Copy, Debug)]
struct Steps {
    exponent: i32,
    window_gains: [u32; 3],
    scale_factors: [u8; 39],
    has_large_steps: bool,
    /// Whether some steps are smaller than necessary, because a scale factor would be too large.
    is_limited: bool,
}

impl Steps {
    /// Finds steps that are at most as large as those of the exponents.
    fn new(exponents: &[Option<i32>; 39], bands: &Bands, has_large_steps: bool) -> Self {
        let size = if has_large_steps { 4 } else { 2 };
        // The largest exponent that is necessary in each window, and the largest that is possible.
        let mut windows = [(i32::MIN, i32::MAX); 3];
        for (index, band) in bands.as_slice().iter().enumerate() {
            let Some(exponent) = exponents[index] else {
                continue;
            };
            let (necessary, possible) = &mut windows[band.window.unwrap_or(0)];
            *necessary = (*necessary).max(exponent);
            let max = i32::from(max_scale_factor(bands, index));
            *possible = (*possible).min(exponent + size * max);
        }
        let targets = windows.map(|(necessary, possible)| necessary.min(possible));
        let is_short = bands.long_count == 0;
        let max = targets.into_iter().max().filter(|&max| max > i32::MIN);
        let mut steps = Self {
            exponent: max.unwrap_or(0),
            window_gains: [0; 3],
            scale_factors: [0; 39],
            has_large_steps,
            is_limited: windows
                .iter()
                .any(|(necessary, possible)| necessary > possible),
        };
        if is_short {
            let lowest = windows.iter().map(|&(_, possible)| possible).min();
            if let Some(lowest) = lowest.filter(|&lowest| lowest < i32::MAX) {
                steps.exponent = steps.exponent.min(lowest + 7 * 8);
            }
            for (gain, (necessary, possible)) in steps.window_gains.iter_mut().zip(windows) {
                if necessary == i32::MIN {
                    continue;
                }
                let least = (steps.exponent - possible + 7).max(0) / 8;
                let most = (steps.exponent - necessary).max(0) / 8;
                *gain = least.max(most).min(7) as u32;
            }
        }
        for (index, exponent) in exponents.iter().enumerate().take(bands.as_slice().len()) {
            if let Some(exponent) = exponent {
                let difference = steps.exponent(bands, index) - exponent;
                steps.scale_factors[index] = ((difference + size - 1).max(0) / size) as u8;
            }
        }
        steps
    }

    /// Returns the exponent of the step size of a band.
    fn exponent(&self, bands: &Bands, index: usize) -> i32 {
        let gain = match bands.as_slice()[index].window {
            Some(window) => 8 * self.window_gains[window] as i32,
            None => 0,
        };
        let size = if self.has_large_steps { 4 } else { 2 };
        self.exponent - gain - size * i32::from(self.scale_factors[index])
    }
}
