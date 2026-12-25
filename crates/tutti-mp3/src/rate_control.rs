//! The choice of the noise and of the size of each frame.

use alloc::vec::Vec;

use crate::frame_writer::max_reservoir_len;
use crate::header::{FrameFormat, HEADER_LEN, Header};
use crate::masking::power_ratio;
use crate::quantizer::{MAX_GRANULE_BITS, QuantizedGranule, Quantizer, Spectrum};
use crate::{BitRate, Quality};

/// The largest noise, in half decibels relative to the limit of the masking. With it, no spectrum of
/// valid samples has values other than zero.
const MAX_NOISE: i32 = 400;
const MIN_NOISE: i32 = -80;
/// The noise for the lowest quality, and its difference to the highest one, in half decibels.
const LOWEST_QUALITY_NOISE: f32 = 2.0;
const QUALITY_RANGE: f32 = 32.0;

/// How the bits of a frame are chosen.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Rate {
    /// The index of the bit rate.
    Constant(usize),
    /// The noise relative to the limit of the masking, in half decibels.
    Variable(i32),
}

impl Rate {
    /// Returns the number from 0 to 100 that the first frame states for the quality, or 0 for a constant
    /// bit rate.
    pub(crate) fn quality_percent(self) -> u32 {
        match self {
            Self::Constant(_) => 0,
            Self::Variable(noise) => {
                ((LOWEST_QUALITY_NOISE - noise as f32) / QUALITY_RANGE * 100.0) as u32
            }
        }
    }

    /// Returns the rate for a sample rate below 32 kHz or another one, or the bit rate that the format
    /// does not have.
    pub(crate) fn new(bit_rate: Option<BitRate>, format: &FrameFormat) -> Result<Self, u32> {
        let bit_rates = format.bit_rates();
        let find = |bit_rate: u32| bit_rates.iter().position(|rate| rate * 1000 == bit_rate);
        match bit_rate {
            // The largest one of low sample rates is 160000.
            None => Ok(Self::Constant(find(256_000).unwrap_or(bit_rates.len() - 1))),
            Some(BitRate::Constant(bit_rate)) => find(bit_rate).map(Self::Constant).ok_or(bit_rate),
            Some(BitRate::Variable(quality)) => Ok(Self::variable(quality)),
        }
    }

    fn variable(quality: Quality) -> Self {
        Self::Variable((LOWEST_QUALITY_NOISE - quality.get() * QUALITY_RANGE) as i32)
    }
}

/// The spectra of a frame as numbers, and its header.
pub(crate) struct QuantizedFrame {
    pub(crate) header_bytes: [u8; HEADER_LEN],
    pub(crate) header: Header,
    /// The number of bytes in the previous frames that this one can use.
    pub(crate) reservoir_len: usize,
    /// The channels of each granule.
    pub(crate) granules: Vec<Vec<QuantizedGranule>>,
}

/// Chooses the noise and the size of each frame.
#[derive(Debug)]
pub(crate) struct RateControl {
    rate: Rate,
    format: FrameFormat,
    quantizer: Quantizer,
    /// The part of a byte by which the frames are shorter than the bit rate, in units of the sample
    /// rate.
    missing_len: u32,
}

impl RateControl {
    pub(crate) fn new(rate: Rate, format: FrameFormat) -> Self {
        Self {
            rate,
            format,
            quantizer: Quantizer::new(),
            missing_len: 0,
        }
    }

    pub(crate) fn quantizer(&self) -> &Quantizer {
        &self.quantizer
    }

    /// Converts the spectra of a frame to numbers that fit in it.
    ///
    /// `free_len` is the number of bytes in the previous frames that are not used.
    pub(crate) fn quantize(
        &mut self,
        has_mid_side: bool,
        spectra: &mut [Vec<Spectrum>],
        free_len: usize,
    ) -> QuantizedFrame {
        let reservoir_len = |header: &Header| free_len.min(max_reservoir_len(header));
        // The number of bits that a frame can have.
        let capacity = |header: &Header| (header.payload_len() + reservoir_len(header)) * 8;
        let (granules, bit_rate, has_padding) = match self.rate {
            Rate::Constant(bit_rate) => {
                let has_padding = self.next_padding(bit_rate);
                let header = self.format.header(bit_rate, has_padding, has_mid_side);
                let granules = self.quantize_constant(&header, spectra, reservoir_len(&header));
                (granules, bit_rate, has_padding)
            }
            Rate::Variable(noise) => {
                let header = |bit_rate| self.format.header(bit_rate, false, has_mid_side);
                let last = self.format.bit_rates().len() - 1;
                let mut granules = self.quantize_with(&header(last), spectra, noise);
                let max = capacity(&header(last));
                if bit_count(&granules) > max {
                    let noises = noise + 1..=MAX_NOISE;
                    granules = self.quantize_below(&header(last), spectra, noises, max);
                }
                let needed = bit_count(&granules);
                let bit_rate = (0..last).find(|&bit_rate| needed <= capacity(&header(bit_rate)));
                (granules, bit_rate.unwrap_or(last), false)
            }
        };
        let header = self.format.header(bit_rate, has_padding, has_mid_side);
        QuantizedFrame {
            header_bytes: self.format.encode(bit_rate, has_padding, has_mid_side),
            reservoir_len: reservoir_len(&header),
            header,
            granules,
        }
    }

    /// Returns whether the next frame has an additional byte, so that the bit rate is exact.
    fn next_padding(&mut self, bit_rate: usize) -> bool {
        let header = self.format.header(bit_rate, false, false);
        let bits = header.sample_count() as u32 * self.format.bit_rates()[bit_rate] * 1000;
        self.missing_len += bits / 8 % header.sample_rate;
        let has_padding = self.missing_len >= header.sample_rate;
        if has_padding {
            self.missing_len -= header.sample_rate;
        }
        has_padding
    }

    fn quantize_constant(
        &self,
        header: &Header,
        spectra: &mut [Vec<Spectrum>],
        reservoir_len: usize,
    ) -> Vec<Vec<QuantizedGranule>> {
        let own = header.payload_len() * 8;
        let free = reservoir_len * 8;
        let reserve = max_reservoir_len(header) * 8;
        let granules = self.quantize_with(header, spectra, 0);
        let needed = bit_count(&granules);
        if needed <= own {
            // A tenth of the frame is kept for later ones, until the reserve is full.
            let target = (own + free).saturating_sub(reserve).max(own - own / 10);
            if needed >= target {
                return granules;
            }
            self.quantize_below(header, spectra, MIN_NOISE..=0, target)
        } else {
            // Some of the reserve is left for frames that need even more.
            let target = needed.min(own + free * 7 / 10);
            if needed <= target {
                return granules;
            }
            self.quantize_below(header, spectra, 1..=MAX_NOISE, target)
        }
    }

    /// Finds the least noise in a range with which the spectra have at most `max` bits.
    fn quantize_below(
        &self,
        header: &Header,
        spectra: &mut [Vec<Spectrum>],
        noises: core::ops::RangeInclusive<i32>,
        max: usize,
    ) -> Vec<Vec<QuantizedGranule>> {
        let (mut low, mut high) = noises.into_inner();
        let mut best = None;
        while low < high {
            let middle = low + (high - low) / 2;
            let granules = self.quantize_with(header, spectra, middle);
            if bit_count(&granules) <= max {
                best = Some(granules);
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        // Without a result, `high` is still the largest noise, which always fits.
        best.unwrap_or_else(|| self.quantize_with(header, spectra, high))
    }

    /// Converts the spectra with the same noise relative to the limit of the masking.
    fn quantize_with(
        &self,
        header: &Header,
        spectra: &mut [Vec<Spectrum>],
        noise: i32,
    ) -> Vec<Vec<QuantizedGranule>> {
        let factor = power_ratio(noise as f32 / 2.0);
        let mut granules = Vec::with_capacity(spectra.len());
        for spectra in &mut *spectra {
            let channels = spectra.iter_mut();
            let channels =
                channels.map(|spectrum| self.quantizer.quantize(header, spectrum, factor));
            granules.push(channels.collect::<Vec<_>>());
        }
        if let ([first, second], [first_spectra, second_spectra]) = (&mut granules[..], &*spectra) {
            for (channel, second) in second.iter_mut().enumerate() {
                Quantizer::reuse_scale_factors(
                    header,
                    (&first_spectra[channel], &first[channel]),
                    (&second_spectra[channel], second),
                );
            }
        }
        granules
    }
}

/// Returns the number of bits of a frame, or the maximum number if a granule has too many.
fn bit_count(granules: &[Vec<QuantizedGranule>]) -> usize {
    granules
        .iter()
        .flatten()
        .map(QuantizedGranule::bit_count)
        .try_fold(0, |sum, bits| {
            (bits <= MAX_GRANULE_BITS).then_some(sum + bits)
        })
        .unwrap_or(usize::MAX)
}
