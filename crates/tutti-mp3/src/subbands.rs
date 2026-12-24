//! Reading of the subbands in a frame of Layer I or II.

use crate::allocation::allocation_groups;
use crate::bit_reader::BitReader;
use crate::checksum::checksum;
use crate::header::{HEADER_LEN, Header, Layer};
use crate::transform::SUBBAND_COUNT;

/// The number of samples of each subband that have the same scale factor.
pub(crate) const PART_LEN: usize = 12;
/// The maximum number of parts in a frame.
pub(crate) const MAX_PART_COUNT: usize = 3;

/// The samples of each subband in a part of a frame for one channel.
pub(crate) type SubbandPart = [[f32; PART_LEN]; SUBBAND_COUNT];

/// The properties of a subband of one channel.
#[derive(Clone, Copy, Default)]
struct Subband {
    /// The number of levels that a sample can have, or 0 if there are no samples.
    level_count: u16,
    /// The distance between two levels in each part.
    steps: [f32; MAX_PART_COUNT],
}

/// Reads the subbands of a frame, which contains at least its header and checksum.
///
/// Only the first [`part_count`] parts are used.
pub(crate) fn read_subbands(
    frame: &[u8],
    header: &Header,
    parts: &mut [[SubbandPart; 2]; MAX_PART_COUNT],
) -> Result<(), &'static str> {
    parts
        .as_flattened_mut()
        .as_flattened_mut()
        .as_flattened_mut()
        .fill(0.0);
    let is_layer_2 = header.layer == Layer::Second;
    let channel_count = header.channel_count;
    // The other subbands have the same samples for both channels, with different scale factors.
    let separate_count = |subband| {
        if subband < header.separate_subbands {
            channel_count
        } else {
            1
        }
    };
    let data = &frame[header.data_start()..];
    let bits = &mut BitReader::new(data);

    let mut subbands = [[Subband::default(); 2]; SUBBAND_COUNT];
    let mut subband_count = 0;
    let mut is_valid = true;
    for group in allocation_groups(header) {
        for channels in &mut subbands[subband_count..subband_count + group.len] {
            let separate_count = separate_count(subband_count);
            for subband in &mut channels[..separate_count] {
                let index = bits.read(group.index_bits) as usize;
                match group.level_counts.get(index) {
                    Some(&level_count) => subband.level_count = level_count,
                    None => is_valid = false,
                }
            }
            if separate_count < channel_count {
                channels[1] = channels[0];
            }
            subband_count += 1;
        }
    }
    let subbands = &mut subbands[..subband_count];

    // The indices of the scale factors that are stored in each part.
    let mut selections = [[0; 2]; SUBBAND_COUNT];
    if is_layer_2 {
        for (channels, selections) in subbands.iter().zip(&mut selections) {
            for (subband, selection) in channels.iter().zip(selections) {
                if subband.level_count != 0 {
                    *selection = bits.read(2);
                }
            }
        }
    }
    if header.has_checksum {
        let stated = u16::from_be_bytes([frame[HEADER_LEN], frame[HEADER_LEN + 1]]);
        if checksum(&frame[..HEADER_LEN], data, bits.position()) != stated {
            return Err("a frame has the wrong checksum");
        }
    }
    if !is_valid {
        return Err("a frame has an invalid bit allocation");
    }

    for (channels, selections) in subbands.iter_mut().zip(selections) {
        for (subband, selection) in channels.iter_mut().zip(selections) {
            if subband.level_count == 0 {
                continue;
            }
            let mut read_step = || {
                let index = bits.read(6);
                // The samples are between -1 and 1 before they are scaled.
                let step = 2.0 / f32::from(subband.level_count);
                scale_factor(index)
                    .map(|scale_factor| scale_factor * step)
                    .ok_or("a frame has an invalid scale factor")
            };
            let first = read_step()?;
            subband.steps = match (is_layer_2, selection) {
                (false, _) | (true, 2) => [first; 3],
                (true, 0) => [first, read_step()?, read_step()?],
                (true, 1) => [first, first, read_step()?],
                (true, _) => {
                    let second = read_step()?;
                    [first, second, second]
                }
            };
        }
    }

    for (part_index, part) in parts[..part_count(header)].iter_mut().enumerate() {
        // Layer II stores three samples of each subband together.
        let group_len = if is_layer_2 { 3 } else { 1 };
        for time in (0..PART_LEN).step_by(group_len) {
            for (index, channels) in subbands.iter().enumerate() {
                let mut levels = [0.0; 3];
                for (channel, subband) in channels[..channel_count].iter().enumerate() {
                    if subband.level_count == 0 {
                        continue;
                    }
                    if channel < separate_count(index) {
                        levels = if is_layer_2 {
                            read_group(bits, subband.level_count)?
                        } else {
                            [read_level(bits, subband.level_count), 0.0, 0.0]
                        };
                    }
                    let samples = &mut part[channel][index][time..time + group_len];
                    for (sample, level) in samples.iter_mut().zip(levels) {
                        *sample = level * subband.steps[part_index];
                    }
                }
            }
        }
    }
    if bits.position() > data.len() * 8 {
        return Err("the samples of a frame are incomplete");
    }
    Ok(())
}

/// Returns the number of parts in a frame.
pub(crate) fn part_count(header: &Header) -> usize {
    header.sample_count() / (PART_LEN * SUBBAND_COUNT)
}

/// Reads three samples of Layer II as the numbers of levels from the middle one.
fn read_group(bits: &mut BitReader<'_>, level_count: u16) -> Result<[f32; 3], &'static str> {
    let code_bits = match level_count {
        3 => 5,
        5 => 7,
        9 => 10,
        _ => return Ok([(); 3].map(|()| read_level(bits, level_count))),
    };
    // The three samples are the digits of one number.
    let count = u32::from(level_count);
    let code = bits.read(code_bits);
    if code >= count.pow(3) {
        return Err("a frame has an invalid sample");
    }
    let digits = [code % count, code / count % count, code / count.pow(2)];
    Ok(digits.map(|digit| to_level(digit, level_count)))
}

/// Reads a sample as the number of levels from the middle one.
fn read_level(bits: &mut BitReader<'_>, level_count: u16) -> f32 {
    to_level(bits.read(level_count.ilog2() + 1), level_count)
}

fn to_level(value: u32, level_count: u16) -> f32 {
    (value as i32 - i32::from(level_count / 2)) as f32
}

/// Returns `2^(1 - index / 3)`, or `None` for the last index, which is reserved.
fn scale_factor(index: u32) -> Option<f32> {
    const FRACTIONS: [f32; 3] = [1.0, 0.793_700_5, 0.629_960_5];
    // The bits of a power of two are its biased exponent.
    let power = f32::from_bits((128 - index / 3) << 23);
    (index < 63).then(|| FRACTIONS[index as usize % 3] * power)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values of ETSI TS 103 466, table 1.
    #[test]
    fn scale_factors() {
        for (index, expected) in [
            (0, 2.0),
            (1, 1.587_401_1),
            (2, 1.259_921),
            (3, 1.0),
            (31, 0.001_550_196_3),
            (62, 0.000_001_201_554_4),
        ] {
            let scale_factor = scale_factor(index).unwrap();
            assert!((scale_factor / expected - 1.0).abs() < 1e-6, "{index}");
        }
        assert_eq!(scale_factor(63), None);
    }
}
