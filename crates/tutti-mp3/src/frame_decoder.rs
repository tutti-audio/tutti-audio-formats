//! Decoding of a frame to samples.

use crate::bands::{Bands, MIXED_LEN};
use crate::bit_reader::BitReader;
use crate::checksum::checksum;
#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;
use crate::header::{GRANULE_LEN, HEADER_LEN, Header, Layer};
use crate::huffman::HuffmanDecoder;
use crate::scale_factors::ScaleFactors;
use crate::side_info::{Granule, SideInfo};
use crate::stereo::decode_stereo;
use crate::subbands::{PART_LEN, part_count, read_subbands};
use crate::synthesis::{SynthesisFilter, SynthesisHistory};
use crate::transform::{SUBBAND_COUNT, SUBBAND_LEN, Transform};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// The maximum number of bytes of previous frames that a frame can use.
pub(crate) const MAX_RESERVOIR_LEN: usize = 511;

/// The values that are added to the scale factors of the highest bands.
pub(crate) const EMPHASIS: [u8; 22] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
];

/// Converts frames to samples.
#[derive(Debug)]
pub(crate) struct FrameDecoder {
    huffman: HuffmanDecoder,
    transform: Transform,
    synthesis: SynthesisFilter,
    /// The absolute values of a spectrum, by the number that is stored.
    magnitudes: Vec<f32>,
    /// The data of the previous frames and the current one.
    data: Vec<u8>,
    spectra: Box<[[f32; GRANULE_LEN]; 2]>,
    channels: [Channel; 2],
}

/// The state and the samples of a channel.
#[derive(Debug)]
struct Channel {
    /// The second halves of the last blocks.
    overlap: Box<[[f32; SUBBAND_LEN]; SUBBAND_COUNT]>,
    history: SynthesisHistory,
    output: Vec<f32>,
}

impl FrameDecoder {
    pub(crate) fn new() -> Self {
        Self {
            huffman: HuffmanDecoder::new(),
            transform: Transform::new(),
            synthesis: SynthesisFilter::new(),
            magnitudes: magnitudes(),
            data: Vec::new(),
            spectra: Box::new([[0.0; GRANULE_LEN]; 2]),
            channels: core::array::from_fn(|_| Channel {
                overlap: Box::new([[0.0; SUBBAND_LEN]; SUBBAND_COUNT]),
                history: SynthesisHistory::new(),
                output: Vec::new(),
            }),
        }
    }

    /// Forgets the previous frames.
    pub(crate) fn reset(&mut self) {
        self.data.clear();
        for channel in &mut self.channels {
            channel.overlap.as_flattened_mut().fill(0.0);
            channel.history.clear();
        }
    }

    /// Returns the samples of the last frame for a channel.
    pub(crate) fn output(&self, channel: usize) -> &[f32] {
        &self.channels[channel].output
    }

    /// Stores the data of a frame of Layer III for the following ones without decoding it.
    pub(crate) fn skip(&mut self, frame: &[u8], header: &Header) {
        self.add_data(&frame[header.data_start()..]);
    }

    /// Appends the data of a frame to the part of the previous data that can still be used.
    ///
    /// Returns the size of that part.
    fn add_data(&mut self, data: &[u8]) -> usize {
        let unused_len = self.data.len().saturating_sub(MAX_RESERVOIR_LEN);
        self.data.drain(..unused_len);
        let previous_len = self.data.len();
        self.data.extend_from_slice(data);
        previous_len
    }

    /// Decodes a frame, which contains at least its configuration.
    pub(crate) fn decode(&mut self, frame: &[u8], header: &Header) -> Result<(), &'static str> {
        for channel in &mut self.channels {
            channel.output.clear();
        }
        if header.layer != Layer::Third {
            return self.decode_subbands(frame, header);
        }
        let (configuration, data) = frame.split_at(header.data_start());
        let side_info = &configuration[HEADER_LEN + header.checksum_len()..];
        if header.has_checksum {
            let stated = u16::from_be_bytes([configuration[4], configuration[5]]);
            if checksum(&configuration[..HEADER_LEN], side_info, side_info.len() * 8) != stated {
                return Err("a frame has the wrong checksum");
            }
        }
        let side_info = SideInfo::parse(side_info, header)?;
        let previous_len = self.add_data(data);
        // The data of the first frames can start before the file, if it is a part of another one.
        // They are silent.
        let mut start = previous_len
            .checked_sub(side_info.reservoir_len)
            .map(|start| start * 8);
        let mut scale_factors = [ScaleFactors::default(); 2];
        for granules in &side_info.granules[..header.granule_count()] {
            let granules = &granules[..header.channel_count];
            match &mut start {
                Some(start) => {
                    self.read_granule(header, granules, &mut scale_factors, start)?;
                }
                None => self.spectra.as_flattened_mut().fill(0.0),
            }
            self.synthesize(header, granules);
        }
        Ok(())
    }

    /// Decodes a frame of Layer I or II.
    fn decode_subbands(&mut self, frame: &[u8], header: &Header) -> Result<(), &'static str> {
        let mut parts = Default::default();
        read_subbands(frame, header, &mut parts)?;
        for part in &parts[..part_count(header)] {
            for (subbands, channel) in part[..header.channel_count].iter().zip(&mut self.channels) {
                let mut output = [[0.0; SUBBAND_COUNT]; PART_LEN];
                self.synthesis
                    .synthesize(subbands, &mut channel.history, &mut output);
                channel.output.extend_from_slice(output.as_flattened());
            }
        }
        Ok(())
    }

    /// Reads the spectra of a granule, which starts at the bit position `start`.
    fn read_granule(
        &mut self,
        header: &Header,
        granules: &[Granule],
        scale_factors: &mut [ScaleFactors; 2],
        start: &mut usize,
    ) -> Result<(), &'static str> {
        for (channel, granule) in granules.iter().enumerate() {
            let end = *start + granule.bit_count;
            if end > self.data.len() * 8 {
                return Err("a granule is incomplete");
            }
            let bits = &mut BitReader::new(&self.data);
            bits.skip(*start as u32);
            let bands = granule.bands(header);
            let scale_factors = &mut scale_factors[channel];
            scale_factors.read(bits, header, granule, &bands, channel);
            let mut values = [0; GRANULE_LEN];
            let len = self.huffman.read(bits, end, granule, &mut values)?;
            self.scale(channel, granule, &bands, scale_factors, &values, len);
            *start = end;
        }
        if let [_, granule] = granules {
            let bands = granule.bands(header);
            decode_stereo(
                &mut self.spectra,
                header,
                granule,
                &bands,
                &scale_factors[1],
            );
        }
        Ok(())
    }

    /// Converts the values that are stored to a spectrum.
    fn scale(
        &mut self,
        channel: usize,
        granule: &Granule,
        bands: &Bands,
        scale_factors: &ScaleFactors,
        values: &[i16; GRANULE_LEN],
        len: usize,
    ) {
        let spectrum = &mut self.spectra[channel];
        spectrum[len..].fill(0.0);
        let step = if granule.has_large_steps { 4 } else { 2 };
        for (index, band) in bands.as_slice().iter().enumerate() {
            if band.start >= len {
                break;
            }
            let mut scale_factor = scale_factors.values[index];
            // The exponent in quarters.
            let mut exponent = granule.gain as i32 - 210;
            match band.window {
                Some(window) => exponent -= 8 * granule.window_gains[window] as i32,
                None if granule.has_emphasis => scale_factor += EMPHASIS[index],
                None => {}
            }
            let factor = exp2_quarters(exponent - step * i32::from(scale_factor));
            let range = band.start..band.end.min(len);
            for (output, &value) in spectrum[range.clone()].iter_mut().zip(&values[range]) {
                let magnitude = self.magnitudes[usize::from(value.unsigned_abs())] * factor;
                // This has no branch, because the processor cannot predict the signs.
                *output = magnitude.copysign(f32::from(value));
            }
        }
    }

    /// Converts the spectra to samples.
    fn synthesize(&mut self, header: &Header, granules: &[Granule]) {
        let mut subbands = [[0.0; SUBBAND_LEN]; SUBBAND_COUNT];
        for (channel, granule) in granules.iter().enumerate() {
            let spectrum = &mut self.spectra[channel];
            let channel = &mut self.channels[channel];
            let bands = granule.bands(header);
            let used_len = spectrum
                .iter()
                .rposition(|&value| value != 0.0)
                .map_or(0, |index| index + 1);
            // The windows are stored one after the other, but transformed together.
            let mut used_len = used_len;
            for windows in bands.as_slice()[bands.long_count..].as_chunks::<3>().0 {
                let (start, end) = (windows[0].start, windows[2].end);
                if start >= used_len {
                    break;
                }
                let mut stored = [0.0; GRANULE_LEN];
                stored[start..end].copy_from_slice(&spectrum[start..end]);
                let len = windows[0].end - start;
                for (index, output) in spectrum[start..end]
                    .as_chunks_mut()
                    .0
                    .iter_mut()
                    .enumerate()
                {
                    *output = [0, 1, 2].map(|window| stored[start + window * len + index]);
                }
                used_len = used_len.max(end);
            }
            self.transform.invert(
                spectrum,
                used_len,
                granule.block_type,
                if granule.is_mixed { MIXED_LEN } else { 0 },
                &mut channel.overlap,
                &mut subbands,
            );
            let mut output = [[0.0; SUBBAND_COUNT]; SUBBAND_LEN];
            self.synthesis
                .synthesize(&subbands, &mut channel.history, &mut output);
            channel.output.extend_from_slice(output.as_flattened());
        }
    }
}

/// Returns the absolute values of a spectrum, by the number that is stored.
pub(crate) fn magnitudes() -> Vec<f32> {
    (0..=15 + (1 << 13))
        .map(|value| f64::from(value).powf(4.0 / 3.0) as f32)
        .collect()
}

/// Returns `2^(quarters / 4)`.
pub(crate) fn exp2_quarters(quarters: i32) -> f32 {
    const FRACTIONS: [f32; 4] = [1.0, 1.189_207_1, core::f32::consts::SQRT_2, 1.681_792_8];
    // The exponent is more than -127 and less than 128, so that the bits of the power are its biased exponent.
    let power = f32::from_bits(((quarters.div_euclid(4) + 127) as u32) << 23);
    FRACTIONS[quarters.rem_euclid(4) as usize] * power
}
