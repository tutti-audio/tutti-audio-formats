//! Decoding of audio packets (Vorbis I specification, section 4.3).

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::f64::consts::FRAC_PI_2;

use crate::bit_reader::{BitReader, bit_width};
#[cfg(not(any(feature = "std", test)))]
use crate::float::Float;
use crate::floor::FloorValues;
use crate::residue::ResidueBuffers;
use crate::setup::{Identification, Mapping, Mode, Setup};
use crate::transform::Transform;

/// Converts audio packets to samples.
///
/// The blocks of successive packets overlap, so each packet returns the samples from the center of
/// the previous block to the center of its own.
#[derive(Debug)]
pub(crate) struct PacketDecoder {
    setup: Arc<Setup>,
    block_lens: [usize; 2],
    transforms: [Transform; 2],
    /// The rising half of the window that joins two blocks, by the size of the shorter one.
    windows: [Vec<f32>; 2],
    /// The spectrum of each channel.
    spectra: Vec<Vec<f32>>,
    floor_values: Vec<FloorValues>,
    residue_buffers: ResidueBuffers,
    /// The first half of the current block.
    first_half: Vec<f32>,
    /// The second half of the current block.
    second_half: Vec<f32>,
    /// The second half of the previous block of each channel.
    previous: Vec<Vec<f32>>,
    /// The index of the size of the previous block, if there is one.
    previous_size: Option<usize>,
    /// The samples of the last packet for each channel.
    output: Vec<Vec<f32>>,
}

impl PacketDecoder {
    pub(crate) fn new(identification: &Identification, setup: Setup) -> Self {
        Self::with_setup(
            usize::from(identification.channel_count),
            identification.block_lens,
            Arc::new(setup),
        )
    }

    /// Creates another decoder for the same stream, without the state of this one.
    pub(crate) fn with_same_setup(&self) -> Self {
        Self::with_setup(self.output.len(), self.block_lens, Arc::clone(&self.setup))
    }

    fn with_setup(channel_count: usize, block_lens: [usize; 2], setup: Arc<Setup>) -> Self {
        Self {
            setup,
            block_lens,
            transforms: block_lens.map(|len| Transform::new(len / 2)),
            windows: block_lens.map(|len| window(len / 2)),
            spectra: vec![Vec::new(); channel_count],
            floor_values: (0..channel_count).map(|_| FloorValues::default()).collect(),
            residue_buffers: ResidueBuffers::default(),
            first_half: Vec::new(),
            second_half: Vec::new(),
            previous: vec![Vec::new(); channel_count],
            previous_size: None,
            output: vec![Vec::new(); channel_count],
        }
    }

    /// Forgets the previous block, so that the next packet returns no samples.
    pub(crate) fn reset(&mut self) {
        self.previous_size = None;
        self.clear_output();
    }

    /// Returns the samples of the last packet for each channel.
    pub(crate) fn output(&self) -> &[Vec<f32>] {
        &self.output
    }

    /// Returns the size of the block in `packet`, or `None` if it is not an audio packet.
    pub(crate) fn block_len(&self, packet: &[u8]) -> Result<Option<usize>, &'static str> {
        let mode = self.read_mode(&mut BitReader::new(packet))?;
        Ok(mode.map(|mode| self.block_lens[mode.size]))
    }

    /// Decodes `packet`, and returns the number of samples per channel.
    ///
    /// Packets that do not contain audio have no samples.
    pub(crate) fn decode(&mut self, packet: &[u8]) -> Result<usize, &'static str> {
        self.clear_output();
        let bits = &mut BitReader::new(packet);
        let Some(mode) = self.read_mode(bits)? else {
            return Ok(0);
        };
        if mode.size == 1 {
            // The sizes of the adjacent blocks, which are also known from their packets.
            bits.skip(2).map_err(|_| INCOMPLETE)?;
        }
        self.decode_spectra(bits, mode)?;
        self.add_block(mode.size);
        Ok(self.output[0].len())
    }

    fn clear_output(&mut self) {
        for output in &mut self.output {
            output.clear();
        }
    }

    /// Reads the mode at the start of a packet (section 4.3.1).
    fn read_mode(&self, bits: &mut BitReader<'_>) -> Result<Option<Mode>, &'static str> {
        // Other packets are ignored. An empty one is also not audio.
        if bits.read_flag() != Ok(false) {
            return Ok(None);
        }
        let index = bits
            .read_index(bit_width(self.setup.modes.len() - 1))
            .map_err(|_| INCOMPLETE)?;
        let mode = self.setup.modes.get(index);
        mode.copied()
            .map(Some)
            .ok_or("a packet has an invalid mode")
    }

    /// Reads the spectra of all channels.
    fn decode_spectra(&mut self, bits: &mut BitReader<'_>, mode: Mode) -> Result<(), &'static str> {
        let Setup {
            codebooks,
            floors,
            residues,
            mappings,
            ..
        } = &*self.setup;
        let Mapping {
            couplings,
            channel_groups,
            groups,
        } = &mappings[mode.mapping];
        for spectrum in &mut self.spectra {
            spectrum.clear();
            spectrum.resize(self.block_lens[mode.size] / 2, 0.0);
        }

        let has_floor = channel_groups
            .iter()
            .zip(&mut self.floor_values)
            .map(|(&group, values)| {
                floors[groups[group].floor].read_values(bits, codebooks, values)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut has_residue = has_floor.clone();
        for &(magnitude, angle) in couplings {
            let is_used = has_residue[magnitude] || has_residue[angle];
            (has_residue[magnitude], has_residue[angle]) = (is_used, is_used);
        }
        for (index, group) in groups.iter().enumerate() {
            let channels: Vec<_> = channel_groups
                .iter()
                .enumerate()
                .filter(|&(_, &group)| group == index)
                .map(|(channel, _)| (channel, has_residue[channel]))
                .collect();
            residues[group.residue].decode(
                bits,
                codebooks,
                &mut self.spectra,
                &channels,
                &mut self.residue_buffers,
            );
        }

        for &(magnitude, angle) in couplings.iter().rev() {
            let [magnitude, angle] = self
                .spectra
                .get_disjoint_mut([magnitude, angle])
                .expect("the channels of a pair are different and exist");
            decouple(magnitude, angle);
        }
        for (channel, spectrum) in self.spectra.iter_mut().enumerate() {
            if has_floor[channel] {
                let floor = &floors[groups[channel_groups[channel]].floor];
                floor.apply(&mut self.floor_values[channel], mode.size, spectrum);
            } else {
                spectrum.fill(0.0);
            }
        }
        Ok(())
    }

    /// Converts the spectra to a block, and joins it with the previous one (section 4.3.8).
    fn add_block(&mut self, size: usize) {
        let half_len = self.block_lens[size] / 2;
        self.first_half.resize(half_len, 0.0);
        self.second_half.resize(half_len, 0.0);
        for (channel, spectrum) in self.spectra.iter().enumerate() {
            self.transforms[size].invert(spectrum, &mut self.first_half, &mut self.second_half);
            let previous = &mut self.previous[channel];
            if let Some(previous_size) = self.previous_size {
                let window = &self.windows[size.min(previous_size)];
                join(
                    previous,
                    &self.first_half,
                    window,
                    &mut self.output[channel],
                );
            }
            previous.clear();
            previous.extend_from_slice(&self.second_half);
        }
        self.previous_size = Some(size);
    }
}

const INCOMPLETE: &str = "a packet is incomplete";

/// Converts a magnitude and an angle to two channels (section 4.3.5).
fn decouple(magnitude: &mut [f32], angle: &mut [f32]) {
    for (magnitude, angle) in magnitude.iter_mut().zip(angle) {
        let (m, a) = (*magnitude, *angle);
        let other = if (m > 0.0) == (a > 0.0) { m - a } else { m + a };
        (*magnitude, *angle) = if a > 0.0 { (m, other) } else { (other, m) };
    }
}

/// Returns the rising half of a window, whose size is `len` (section 4.3.1).
pub(crate) fn window(len: usize) -> Vec<f32> {
    (0..len)
        .map(|index| {
            let sine = ((index as f64 + 0.5) / len as f64 * FRAC_PI_2).sin();
            (FRAC_PI_2 * sine * sine).sin() as f32
        })
        .collect()
}

/// Joins the second half of a block with the first half of the next one, and appends the samples
/// from the center of the former to the center of the latter.
///
/// The centers of both halves are at the same time, and `window` is the part that overlaps.
fn join(second_half: &[f32], first_half: &[f32], window: &[f32], output: &mut Vec<f32>) {
    let falling_start = (second_half.len() - window.len()) / 2;
    let rising_start = (first_half.len() - window.len()) / 2;
    output.extend_from_slice(&second_half[..falling_start]);
    let falling = &second_half[falling_start..falling_start + window.len()];
    let rising = &first_half[rising_start..rising_start + window.len()];
    output.extend(
        falling
            .iter()
            .zip(rising)
            .zip(window.iter().zip(window.iter().rev()))
            .map(|((old, new), (rise, fall))| old * fall + new * rise),
    );
    output.extend_from_slice(&first_half[rising_start + window.len()..]);
}
