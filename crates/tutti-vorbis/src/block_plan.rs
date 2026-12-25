//! The choice of the block sizes.

use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;

use crate::sample_history::SampleHistory;

/// The number of parts of a short block in which the energy is compared.
const PARTS: usize = 2;
/// The increase of the energy that is an attack.
const ATTACK_RATIO: f32 = 10.0;
/// The energy of a sample below which there is no attack.
const MIN_ENERGY: f32 = 1e-7;

/// A block of samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    /// The index of the block size.
    pub(crate) size: usize,
    /// The position of its center in frames.
    pub(crate) center: u64,
}

/// Returns the sizes of a short and of a long block for a sample rate in hertz.
///
/// Long blocks have a duration of 32 to 64 ms at common sample rates.
pub(crate) fn block_lens(sample_rate: u32) -> [usize; 2] {
    let long = match sample_rate {
        0..=12_000 => 512,
        12_001..=26_000 => 1024,
        26_001..=70_000 => 2048,
        70_001..=140_000 => 4096,
        _ => 8192,
    };
    [long / 8, long]
}

/// What follows a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    Block(Block),
    /// The block is the last one.
    End,
    /// This depends on samples that are missing.
    Unknown,
}

/// Divides a signal into blocks, with short ones around attacks.
///
/// The first block has its center at the start, and the last one has it at the end or after it. The
/// quantization noise of a block is spread over its whole duration, and would be heard before an
/// attack in a long block.
#[derive(Debug)]
pub(crate) struct BlockPlanner {
    block_lens: [usize; 2],
    /// The number of frames in which the energy is measured.
    part_len: usize,
    /// The average energy of the previous parts of each channel.
    averages: Vec<f32>,
    /// The number of parts that were examined.
    part_count: u64,
    /// The indices of the parts that are much louder than the ones before, in ascending order.
    attacks: VecDeque<u64>,
}

impl BlockPlanner {
    pub(crate) fn new(channel_count: usize, block_lens: [usize; 2]) -> Self {
        Self {
            block_lens,
            part_len: block_lens[0] / PARTS,
            averages: vec![0.0; channel_count],
            part_count: 0,
            attacks: VecDeque::new(),
        }
    }

    /// Finds the attacks in the samples that were added to `samples`.
    pub(crate) fn examine(&mut self, samples: &SampleHistory) {
        let part_len = self.part_len as u64;
        loop {
            let start = self.part_count * part_len;
            let end = samples.end().min(start + part_len);
            if start >= end || (end < start + part_len && !samples.is_complete()) {
                break;
            }
            let mut has_attack = false;
            for (channel, average) in self.averages.iter_mut().enumerate() {
                // The differences are louder at high frequencies, where attacks are more distinct.
                let part = samples.slice(channel, start.saturating_sub(1)..end);
                let energy = part
                    .windows(2)
                    .map(|pair| (pair[1] - pair[0]) * (pair[1] - pair[0]))
                    .sum::<f32>()
                    / self.part_len as f32;
                has_attack |= start > 0 && energy > ATTACK_RATIO * *average && energy > MIN_ENERGY;
                *average = if start == 0 {
                    energy
                } else {
                    (*average * 0.7 + energy * 0.3).max(energy * 0.3)
                };
            }
            if has_attack {
                self.attacks.push_back(self.part_count);
            }
            self.part_count += 1;
        }
    }

    /// Returns the first block, or `None` if it depends on samples that are missing.
    pub(crate) fn first(&self, samples: &SampleHistory) -> Option<Block> {
        let first = Block { size: 1, center: 0 };
        match self.next(first, samples) {
            Next::Unknown => None,
            // A short block after a long one is valid, but some decoders lose samples if they are
            // the first.
            Next::Block(Block { size: 0, .. }) => Some(Block { size: 0, center: 0 }),
            _ => Some(first),
        }
    }

    /// Returns what follows `block`.
    pub(crate) fn next(&self, block: Block, samples: &SampleHistory) -> Next {
        if block.center >= samples.end() {
            return if samples.is_complete() {
                Next::End
            } else {
                Next::Unknown
            };
        }
        let [short, long] = self.block_lens.map(|len| len as u64);
        let part_len = self.part_len as u64;
        let previous_len = self.block_lens[block.size] as u64;
        let center = block.center + (previous_len + long) / 4;
        // The parts of a long block before the previous one ends, and after the next one starts, if
        // that one is short.
        let start = block.center / part_len;
        let end = (center + long / 4 + short / 4).div_ceil(part_len);
        if self.part_count < end && !samples.is_complete() {
            return Next::Unknown;
        }
        let index = self.attacks.partition_point(|&attack| attack < start);
        let has_attack = self.attacks.get(index).is_some_and(|&attack| attack < end);
        Next::Block(if has_attack {
            Block {
                size: 0,
                center: block.center + (previous_len + short) / 4,
            }
        } else {
            Block { size: 1, center }
        })
    }

    /// Forgets what is not needed for the blocks after `block`.
    pub(crate) fn discard_before(&mut self, block: Block) {
        let start = block.center / self.part_len as u64;
        while self.attacks.front().is_some_and(|&attack| attack < start) {
            self.attacks.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use tutti_buffers::{ChannelCount, Interleaved};

    use super::*;

    /// Returns the size of the block after a long one with its center at 4096, for silence with a
    /// click.
    fn size_after(click: usize) -> usize {
        let mut samples = vec![0.0; 10_000];
        samples[click] = 1.0;
        let mut history = SampleHistory::new(1);
        history.push_interleaved(Interleaved::new(&samples, ChannelCount::MONO).unwrap());
        history.complete();
        let mut planner = BlockPlanner::new(1, [256, 2048]);
        planner.examine(&history);
        let block = Block {
            size: 1,
            center: 4096,
        };
        planner.discard_before(block);
        match planner.next(block, &history) {
            Next::Block(block) => block.size,
            next => panic!("{next:?}"),
        }
    }

    /// An attack is in the parts from the center of the block to the end of a long one after it.
    #[test]
    fn attacks_around_a_long_block() {
        let end = 4096 + 1024 + 512 + 64;
        for (click, size) in [
            (4095 - 1, 1),
            (4096, 0),
            (5000, 0),
            (end - 2, 0),
            (end + 128, 1),
        ] {
            assert_eq!(size_after(click), size, "click at {click}");
        }
    }
}
