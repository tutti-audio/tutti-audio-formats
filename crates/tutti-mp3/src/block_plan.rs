//! The choice of the block types.

use crate::analysis::Subbands;
use crate::side_info::BlockType;
use crate::transform::SUBBAND_LEN;

/// The number of parts of a granule in which the energy is compared.
const PARTS: usize = 3;
/// The increase of the energy that is an attack.
const ATTACK_RATIO: f32 = 16.0;
/// The energy of a sample in all subbands below which there is no attack.
const MIN_ENERGY: f32 = 1e-7;

/// Chooses short blocks around attacks.
///
/// The noise of a block is spread over its whole duration, and would be heard before an attack in a
/// long block.
#[derive(Debug, Default)]
pub(crate) struct BlockPlanner {
    /// The average energy of the previous parts of each channel.
    averages: [f32; 2],
    /// Whether each part of the last two granules is much louder than the ones before.
    attacks: [[bool; PARTS]; 2],
    /// Whether there was an attack in the last part of the granule before them.
    had_attack: bool,
    /// Whether the last block was short.
    was_short: bool,
}

impl BlockPlanner {
    /// Adds the next granule of all channels.
    pub(crate) fn examine(&mut self, channels: &[Subbands]) {
        let mut attacks = [false; PARTS];
        for (part, attack) in attacks.iter_mut().enumerate() {
            let range = part * SUBBAND_LEN / PARTS..(part + 1) * SUBBAND_LEN / PARTS;
            for (subbands, average) in channels.iter().zip(&mut self.averages) {
                // Attacks are more distinct at high frequencies, so the lowest subband is left out.
                let samples = subbands[1..]
                    .iter()
                    .flat_map(|subband| &subband[range.clone()]);
                let sum: f32 = samples.map(|sample| sample * sample).sum();
                let energy = sum / range.len() as f32;
                *attack |= energy > ATTACK_RATIO * *average && energy > MIN_ENERGY;
                *average = (*average * 0.7 + energy * 0.3).max(energy * 0.3);
            }
        }
        self.attacks = [self.attacks[1], attacks];
    }

    /// Returns the type of the block that ends with the first of the last two granules.
    pub(crate) fn next(&mut self) -> BlockType {
        let [current, next] = self.attacks;
        let is_short = self.had_attack || current[0] || current[1];
        let is_next_short = current[2] || next[0] || next[1];
        self.had_attack = current[2];
        // There is no window that starts and ends like a short block, except for short ones.
        let block_type = match (self.was_short, is_short, is_next_short) {
            (_, true, _) | (true, _, true) => BlockType::Short,
            (true, false, false) => BlockType::Stop,
            (false, false, true) => BlockType::Start,
            (false, false, false) => BlockType::Long,
        };
        self.was_short = block_type == BlockType::Short;
        block_type
    }
}
