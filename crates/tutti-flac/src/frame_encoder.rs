//! Compression of blocks of samples as FLAC frames (RFC 9639, section 9).

use alloc::vec;
use alloc::vec::Vec;

use crate::bit_writer::BitWriter;
use crate::checksum::{crc8, crc16};
use crate::header::Format;
use crate::subframe::{Effort, Subframe, SubframeEncoder};

/// The number of samples per channel in every block except for the last.
pub(crate) const BLOCK_SIZE: usize = 4096;

/// How hard the encoder works to make the file small.
///
/// Every level is lossless: the decoded samples are the same. A higher level usually creates a
/// smaller file and takes longer, but the smaller size is not guaranteed for every signal.
///
/// # Examples
///
/// ```
/// use tutti_flac::{CompressionLevel, EncoderOptions};
///
/// assert_eq!(CompressionLevel::default(), CompressionLevel::Standard);
/// EncoderOptions::new().compression_level(CompressionLevel::Fast);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum CompressionLevel {
    /// The fastest encoding, with the largest files.
    Fast,
    /// A balance between speed and size.
    #[default]
    Standard,
    /// The smallest files on average, with the slowest encoding.
    Best,
}

impl CompressionLevel {
    fn effort(self) -> Effort {
        let (max_order, max_part_count) = match self {
            Self::Fast => (0, 1),
            Self::Standard => (8, 1),
            Self::Best => (12, 3),
        };
        Effort {
            max_order,
            max_part_count,
        }
    }
}

/// The positions of the channels in [`FrameEncoder::subframes`], if there are two.
const LEFT: usize = 0;
const RIGHT: usize = 1;
const MID: usize = 2;
const SIDE: usize = 3;

/// Encodes blocks of samples as consecutive frames.
#[derive(Clone, Debug)]
pub(crate) struct FrameEncoder {
    format: Format,
    effort: Effort,
    subframe_encoder: SubframeEncoder,
    /// The channels, followed by the mid and side channel if there are two.
    subframes: Vec<Subframe>,
    /// The number of frames encoded so far.
    frame_count: u32,
}

impl FrameEncoder {
    pub(crate) fn new(format: Format, level: CompressionLevel) -> Self {
        let subframe_count = match format.channel_count {
            2 => 4,
            count => count.into(),
        };
        Self {
            format,
            effort: level.effort(),
            subframe_encoder: SubframeEncoder::default(),
            subframes: vec![Subframe::default(); subframe_count],
            frame_count: 0,
        }
    }

    /// Encodes interleaved samples as one frame, appends it to `buf`, and returns its size in
    /// bytes.
    ///
    /// `samples` must contain [`BLOCK_SIZE`] samples per channel, or from 1 to `BLOCK_SIZE` for the
    /// last frame.
    pub(crate) fn encode(&mut self, samples: &[i32], buf: &mut Vec<u8>) -> u32 {
        let channel_count = usize::from(self.format.channel_count);
        let bits_per_sample = self.format.bits_per_sample.into();
        let block_size = samples.len() / channel_count;
        for (channel, subframe) in self.subframes[..channel_count].iter_mut().enumerate() {
            let channel = samples.iter().skip(channel).step_by(channel_count);
            let samples = subframe.samples_mut();
            samples.clear();
            samples.extend(channel);
        }
        let has_side = channel_count == 2 && self.set_mid_and_side(samples);
        for subframe in &mut self.subframes[..channel_count] {
            self.subframe_encoder
                .encode(subframe, bits_per_sample, self.effort);
        }
        let (channel_code, channels) = if has_side {
            // The difference of two samples has one more bit.
            for (channel, bits) in [(MID, bits_per_sample), (SIDE, bits_per_sample + 1)] {
                self.subframe_encoder
                    .encode(&mut self.subframes[channel], bits, self.effort);
            }
            self.smallest_stereo()
        } else {
            let all: &[usize] = &[0, 1, 2, 3, 4, 5, 6, 7];
            (self.format.channel_count - 1, &all[..channel_count])
        };

        let start = buf.len();
        self.write_header(block_size, channel_code, buf);
        let mut bits = BitWriter::new(buf);
        for &channel in channels {
            self.subframes[channel].write(&mut bits);
        }
        bits.finish();
        let checksum = crc16(&buf[start..]);
        buf.extend_from_slice(&checksum.to_be_bytes());
        self.frame_count += 1;
        (buf.len() - start) as u32
    }

    /// Computes the average and the difference of the two channels of interleaved `samples`.
    ///
    /// Returns `false` if a difference is too large, which is only possible with 32 bits per
    /// sample.
    fn set_mid_and_side(&mut self, samples: &[i32]) -> bool {
        let pairs = samples.as_chunks::<2>().0;
        let mid = self.subframes[MID].samples_mut();
        mid.clear();
        // The lowest bit of the sum is not stored, because it is that of the difference.
        mid.extend(
            pairs
                .iter()
                .map(|&[left, right]| ((i64::from(left) + i64::from(right)) >> 1) as i32),
        );
        let side = self.subframes[SIDE].samples_mut();
        side.clear();
        let mut is_in_range = true;
        side.extend(pairs.iter().map(|&[left, right]| {
            let (side, has_overflow) = left.overflowing_sub(right);
            is_in_range &= !has_overflow;
            side
        }));
        is_in_range
    }

    /// Returns the smallest pair of channels, and its code in the header.
    fn smallest_stereo(&self) -> (u8, &'static [usize]) {
        let pairs: [(u8, &[usize]); 4] = [
            (1, &[LEFT, RIGHT]),
            (8, &[LEFT, SIDE]),
            (9, &[SIDE, RIGHT]),
            (10, &[MID, SIDE]),
        ];
        let size = |channels: &[usize]| -> u64 {
            let sizes = channels
                .iter()
                .map(|&index| self.subframes[index].bit_count());
            sizes.sum()
        };
        let [first, others @ ..] = pairs;
        others.into_iter().fold(first, |best, pair| {
            if size(pair.1) < size(best.1) {
                pair
            } else {
                best
            }
        })
    }

    /// Writes the header of a frame (RFC 9639, section 9.1).
    fn write_header(&self, block_size: usize, channel_code: u8, buf: &mut Vec<u8>) {
        let start = buf.len();
        // Every frame has the same block size, except for the last.
        buf.extend_from_slice(&[0xFF, 0xF8]);
        let block_size_code = match block_size {
            BLOCK_SIZE => 12,
            ..=256 => 6,
            _ => 7,
        };
        let sample_rate = self.format.sample_rate;
        let sample_rate_code = match sample_rate {
            88_200 => 1,
            176_400 => 2,
            192_000 => 3,
            8_000 => 4,
            16_000 => 5,
            22_050 => 6,
            24_000 => 7,
            32_000 => 8,
            44_100 => 9,
            48_000 => 10,
            96_000 => 11,
            _ if sample_rate.is_multiple_of(1000) && sample_rate <= 255_000 => 12,
            ..=0xFFFF => 13,
            _ if sample_rate.is_multiple_of(10) && sample_rate <= 655_350 => 14,
            // The rate is only in the header of the file.
            _ => 0,
        };
        let bit_depth_code = match self.format.bits_per_sample {
            8 => 1,
            16 => 4,
            24 => 6,
            32 => 7,
            _ => 0,
        };
        buf.push(block_size_code << 4 | sample_rate_code);
        buf.push(channel_code << 4 | bit_depth_code << 1);
        write_coded_number(self.frame_count, buf);
        let last = block_size - 1;
        match block_size_code {
            6 => buf.push(last as u8),
            7 => buf.extend_from_slice(&(last as u16).to_be_bytes()),
            _ => {}
        }
        match sample_rate_code {
            12 => buf.push((sample_rate / 1000) as u8),
            13 => buf.extend_from_slice(&(sample_rate as u16).to_be_bytes()),
            14 => buf.extend_from_slice(&((sample_rate / 10) as u16).to_be_bytes()),
            _ => {}
        }
        buf.push(crc8(&buf[start..]));
    }
}

/// Writes a number of up to 31 bits like a character in UTF-8.
fn write_coded_number(number: u32, buf: &mut Vec<u8>) {
    if number < 0x80 {
        buf.push(number as u8);
        return;
    }
    // Each following byte has 6 bits, and the first one has one less for each of them.
    let following = match number {
        0..0x800 => 1,
        0x800..0x1_0000 => 2,
        0x1_0000..0x20_0000 => 3,
        0x20_0000..0x400_0000 => 4,
        _ => 5,
    };
    let marker = !(0xFF_u8 >> (following + 1));
    buf.push(marker | (number >> (6 * following)) as u8);
    for index in (0..following).rev() {
        buf.push(0x80 | (number >> (6 * index) & 0x3F) as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers are at both ends of each length. Python encoded those that are characters.
    #[test]
    fn coded_numbers() {
        let encode = |number| {
            let mut buf = Vec::new();
            write_coded_number(number, &mut buf);
            buf
        };
        assert_eq!(encode(0x7F), [0x7F]);
        assert_eq!(encode(0x80), [0xC2, 0x80]);
        assert_eq!(encode(0x7FF), [0xDF, 0xBF]);
        assert_eq!(encode(0x800), [0xE0, 0xA0, 0x80]);
        assert_eq!(encode(0xFFFF), [0xEF, 0xBF, 0xBF]);
        assert_eq!(encode(0x1_0000), [0xF0, 0x90, 0x80, 0x80]);
        assert_eq!(encode(0x1F_FFFF), [0xF7, 0xBF, 0xBF, 0xBF]);
        assert_eq!(encode(0x20_0000), [0xF8, 0x88, 0x80, 0x80, 0x80]);
        assert_eq!(encode(0x3FF_FFFF), [0xFB, 0xBF, 0xBF, 0xBF, 0xBF]);
        assert_eq!(encode(0x400_0000), [0xFC, 0x84, 0x80, 0x80, 0x80, 0x80]);
        assert_eq!(encode(0x7FFF_FFFF), [0xFD, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF]);
    }
}
