//! The choice of the block sizes.

use alloc::vec;
use alloc::vec::Vec;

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
    pub(crate) center: usize,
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

/// Divides `frames` frames into blocks, with short ones around attacks.
///
/// The first block has its center at the start, and the last one has it at the end or after it. The
/// quantization noise of a block is spread over its whole duration, and would be heard before an
/// attack in a long block.
pub(crate) fn plan_blocks(
    channels: &[&[f32]],
    frames: usize,
    block_lens: [usize; 2],
) -> Vec<Block> {
    let part_len = block_lens[0] / PARTS;
    let attacks = find_attacks(channels, frames, part_len);
    let has_attack = |start: usize, end: usize| {
        let (start, end) = (start / part_len, end.div_ceil(part_len));
        let index = attacks.partition_point(|&attack| attack < start);
        attacks.get(index).is_some_and(|&attack| attack < end)
    };

    let plan = |first_size| plan_from(first_size, frames, block_lens, has_attack);
    let blocks = plan(1);
    // A short block after a long one is valid, but some decoders lose samples if they are the first.
    match blocks.get(1) {
        Some(Block { size: 0, .. }) => plan(0),
        _ => blocks,
    }
}

/// Divides `frames` frames into blocks, of which the first one has the index `first_size`.
fn plan_from(
    first_size: usize,
    frames: usize,
    block_lens: [usize; 2],
    has_attack: impl Fn(usize, usize) -> bool,
) -> Vec<Block> {
    let [short, long] = block_lens;
    let mut block = Block {
        size: first_size,
        center: 0,
    };
    let mut blocks = vec![block];
    while block.center < frames {
        let previous_len = block_lens[block.size];
        let center = block.center + (previous_len + long) / 4;
        // The parts of the block before the previous one ends, and after the next one starts, if
        // that one is short.
        let start = center - long / 4 - previous_len / 4;
        let end = center + long / 4 + short / 4;
        block = if has_attack(start, end) {
            Block {
                size: 0,
                center: block.center + (previous_len + short) / 4,
            }
        } else {
            Block { size: 1, center }
        };
        blocks.push(block);
    }
    blocks
}

/// Returns the indices of the parts of `part_len` frames that are much louder than the ones before.
fn find_attacks(channels: &[&[f32]], frames: usize, part_len: usize) -> Vec<usize> {
    let mut attacks = Vec::new();
    for channel in channels {
        let mut average = 0.0;
        for (index, start) in (0..frames).step_by(part_len).enumerate() {
            // The differences are louder at high frequencies, where attacks are more distinct.
            let part = &channel[start.saturating_sub(1)..frames.min(start + part_len)];
            let energy = part
                .windows(2)
                .map(|pair| (pair[1] - pair[0]) * (pair[1] - pair[0]))
                .sum::<f32>()
                / part_len as f32;
            if index > 0 && energy > ATTACK_RATIO * average && energy > MIN_ENERGY {
                attacks.push(index);
            }
            average = if index == 0 {
                energy
            } else {
                (average * 0.7 + energy * 0.3).max(energy * 0.3)
            };
        }
    }
    attacks.sort_unstable();
    attacks.dedup();
    attacks
}
