//! Decoding of FLAC frames (RFC 9639, section 9).

use crate::bit_reader::{BitReader, EndOfBytes};
use crate::checksum::{crc8, crc16};
use alloc::vec::Vec;

/// The maximum size of a frame header in bytes.
pub(crate) const MAX_HEADER_LEN: usize = 16;
/// The size of the checksum after the subframes in bytes.
const FOOTER_LEN: usize = 2;
/// The maximum order of a linear predictor.
const MAX_ORDER: usize = 32;

/// An error returned when a frame cannot be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameError {
    /// The bytes end before the frame does.
    Incomplete,
    /// The frame is invalid, for the given reason.
    Invalid(&'static str),
}

impl From<EndOfBytes> for FrameError {
    fn from(_: EndOfBytes) -> Self {
        Self::Incomplete
    }
}

/// The position of a frame, as stored in its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FramePosition {
    /// The number of frames before it, if all of them have the same block size.
    FrameNumber(u64),
    /// The number of samples per channel before it.
    SampleNumber(u64),
}

/// How the channels of a frame are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelCoding {
    /// Each channel is stored separately.
    Independent(u8),
    /// The left channel, and the difference between left and right.
    LeftSide,
    /// The difference between left and right, and the right channel.
    SideRight,
    /// The average of left and right, and their difference.
    MidSide,
}

impl ChannelCoding {
    pub(crate) fn channel_count(self) -> usize {
        match self {
            Self::Independent(count) => count.into(),
            Self::LeftSide | Self::SideRight | Self::MidSide => 2,
        }
    }

    /// Returns whether `channel` is a difference, which has one more bit than a sample.
    fn is_side(self, channel: usize) -> bool {
        match self {
            Self::Independent(_) => false,
            Self::LeftSide | Self::MidSide => channel == 1,
            Self::SideRight => channel == 0,
        }
    }
}

/// The header of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameHeader {
    pub(crate) position: FramePosition,
    /// The number of samples per channel.
    pub(crate) block_size: usize,
    /// The sample rate in hertz, if the frame stores it.
    pub(crate) sample_rate: Option<u32>,
    pub(crate) channel_coding: ChannelCoding,
    /// The number of bits per sample, if the frame stores it.
    pub(crate) bits_per_sample: Option<u32>,
    /// The size of the header in bytes.
    len: usize,
}

impl FrameHeader {
    /// Parses the header at the start of `bytes`.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, FrameError> {
        let mut bits = BitReader::new(bytes);
        if bits.read(15)? != 0b111_1111_1111_1100 {
            return Err(FrameError::Invalid(
                "a frame does not start with a sync code",
            ));
        }
        let is_variable = bits.read_bit()?;
        let block_size_code = bits.read(4)?;
        let sample_rate_code = bits.read(4)?;
        let channel_code = bits.read(4)?;
        let bit_depth_code = bits.read(3)?;
        if bits.read_bit()? {
            return Err(FrameError::Invalid("a frame header has a reserved bit"));
        }
        let number = read_coded_number(&mut bits)?;
        let position = if is_variable {
            FramePosition::SampleNumber(number)
        } else {
            FramePosition::FrameNumber(number)
        };
        let block_size = match block_size_code {
            0 => return Err(FrameError::Invalid("a frame has a reserved block size")),
            1 => 192,
            2..=5 => 144 << block_size_code,
            6 => bits.read(8)? + 1,
            7 => bits.read(16)? + 1,
            _ => 1 << block_size_code,
        };
        if block_size > u32::from(u16::MAX) {
            return Err(FrameError::Invalid("a frame has a forbidden block size"));
        }
        let sample_rate = match sample_rate_code {
            0 => None,
            1 => Some(88_200),
            2 => Some(176_400),
            3 => Some(192_000),
            4 => Some(8_000),
            5 => Some(16_000),
            6 => Some(22_050),
            7 => Some(24_000),
            8 => Some(32_000),
            9 => Some(44_100),
            10 => Some(48_000),
            11 => Some(96_000),
            12 => Some(bits.read(8)? * 1000),
            13 => Some(bits.read(16)?),
            14 => Some(bits.read(16)? * 10),
            _ => return Err(FrameError::Invalid("a frame has a forbidden sample rate")),
        };
        let channel_coding = match channel_code {
            0..=7 => ChannelCoding::Independent(channel_code as u8 + 1),
            8 => ChannelCoding::LeftSide,
            9 => ChannelCoding::SideRight,
            10 => ChannelCoding::MidSide,
            _ => return Err(FrameError::Invalid("a frame has reserved channels")),
        };
        let bits_per_sample = match bit_depth_code {
            0 => None,
            1 => Some(8),
            2 => Some(12),
            4 => Some(16),
            5 => Some(20),
            6 => Some(24),
            7 => Some(32),
            _ => return Err(FrameError::Invalid("a frame has a reserved bit depth")),
        };
        let checksum = crc8(&bytes[..bits.byte_position()]);
        if bits.read(8)? != u32::from(checksum) {
            return Err(FrameError::Invalid(
                "the checksum of a frame header does not match",
            ));
        }
        Ok(Self {
            position,
            block_size: block_size as usize,
            sample_rate,
            channel_coding,
            bits_per_sample,
            len: bits.byte_position(),
        })
    }

    /// Returns the size of the frame in bytes if its samples are not compressed.
    ///
    /// A compressed frame can be larger, but encoders avoid this.
    pub(crate) fn uncompressed_len(&self, bits_per_sample: u32) -> usize {
        let channel_count = self.channel_coding.channel_count();
        // A channel has a header of one byte, and a difference has an additional bit per sample.
        let channel_len = 1 + (self.block_size * (bits_per_sample as usize + 1)).div_ceil(8);
        self.len + channel_count * channel_len + FOOTER_LEN
    }
}

/// Reads a number of up to 36 bits, which is stored like a character in UTF-8.
fn read_coded_number(bits: &mut BitReader<'_>) -> Result<u64, FrameError> {
    const INVALID: FrameError = FrameError::Invalid("a frame has an invalid number");
    let first = bits.read(8)? as u8;
    let following = match first.leading_ones() {
        0 => return Ok(first.into()),
        ones @ 2..=7 => ones - 1,
        _ => return Err(INVALID),
    };
    let mut number = u64::from(first) & (0x3F >> following);
    for _ in 0..following {
        if bits.read(2)? != 0b10 {
            return Err(INVALID);
        }
        number = number << 6 | u64::from(bits.read(6)?);
    }
    Ok(number)
}

/// Decodes the samples of frames.
#[derive(Clone, Debug, Default)]
pub(crate) struct FrameDecoder {
    /// The samples of each channel, one channel after the other.
    samples: Vec<i64>,
    /// The number of samples per channel.
    block_size: usize,
    /// How to compute the samples of each channel from the values in `samples`.
    subframes: Vec<Subframe>,
}

/// How to compute the samples of a subframe.
#[derive(Clone, Copy, Debug)]
struct Subframe {
    /// Whether all samples have the value of the first one.
    is_constant: bool,
    /// The factors of the previous samples, starting with the last one. Their sum is added to each
    /// residual.
    coefficients: [i64; MAX_ORDER],
    /// The number of coefficients.
    order: usize,
    /// The number of bits by which the sum is shifted to the right.
    shift: u32,
    /// The number of bits that are zero in every sample.
    wasted_bits: u32,
}

impl FrameDecoder {
    /// Decodes the frame at the start of `bytes`, and returns its size in bytes.
    ///
    /// `header` must be the header of this frame. If an error is returned, the samples are
    /// unspecified.
    pub(crate) fn decode(
        &mut self,
        bytes: &[u8],
        header: &FrameHeader,
        bits_per_sample: u32,
    ) -> Result<usize, FrameError> {
        self.block_size = header.block_size;
        let channel_count = header.channel_coding.channel_count();
        self.samples.resize(channel_count * header.block_size, 0);

        self.subframes.clear();

        let subframes = bytes.get(header.len..).ok_or(FrameError::Incomplete)?;
        let mut bits = BitReader::new(subframes);
        for (channel, samples) in self.samples.chunks_exact_mut(header.block_size).enumerate() {
            let side_bit = u32::from(header.channel_coding.is_side(channel));
            let subframe = read_subframe(&mut bits, bits_per_sample + side_bit, samples)?;
            self.subframes.push(subframe);
        }
        let len = header.len + bits.byte_position();
        let footer = bytes
            .get(len..len + FOOTER_LEN)
            .ok_or(FrameError::Incomplete)?;
        if footer != crc16(&bytes[..len]).to_be_bytes() {
            return Err(FrameError::Invalid(
                "the checksum of a frame does not match",
            ));
        }

        // Most bytes that look like a header are not a frame, so this is only done for valid ones.
        let channels = self.samples.chunks_exact_mut(header.block_size);
        for (samples, subframe) in channels.zip(&self.subframes) {
            subframe.restore(samples);
        }
        self.restore_stereo(header.channel_coding);
        let unused_bits = 64 - bits_per_sample;
        let is_in_range = self.samples.iter().fold(true, |is_in_range, &sample| {
            is_in_range & (sample << unused_bits >> unused_bits == sample)
        });
        if !is_in_range {
            return Err(FrameError::Invalid("a sample has too many bits"));
        }
        Ok(len + FOOTER_LEN)
    }

    /// Returns the samples of each channel.
    pub(crate) fn channels(&self) -> impl Iterator<Item = &[i64]> {
        self.samples.chunks_exact(self.block_size.max(1))
    }

    /// Computes the left and right channels (RFC 9639, section 4.2).
    fn restore_stereo(&mut self, coding: ChannelCoding) {
        let (first, second) = self.samples.split_at_mut(self.block_size);
        let pairs = first.iter_mut().zip(second);
        match coding {
            ChannelCoding::Independent(_) => {}
            ChannelCoding::LeftSide => {
                for (left, side) in pairs {
                    *side = left.wrapping_sub(*side);
                }
            }
            ChannelCoding::SideRight => {
                for (side, right) in pairs {
                    *side = side.wrapping_add(*right);
                }
            }
            ChannelCoding::MidSide => {
                for (mid, side) in pairs {
                    // The sum of left and right is odd if their difference is.
                    let sum = *mid << 1 | *side & 1;
                    (*mid, *side) = (sum.wrapping_add(*side) >> 1, sum.wrapping_sub(*side) >> 1);
                }
            }
        }
    }
}

impl Subframe {
    /// Replaces the values that were read with the samples.
    fn restore(&self, samples: &mut [i64]) {
        if self.is_constant {
            samples.fill(samples[0]);
        } else {
            add_prediction(&self.coefficients[..self.order], self.shift, samples);
        }
        if self.wasted_bits > 0 {
            for sample in samples {
                *sample <<= self.wasted_bits;
            }
        }
    }
}

/// Reads the warm-up samples and the residual of one channel (RFC 9639, section 9.2).
fn read_subframe(
    bits: &mut BitReader<'_>,
    bits_per_sample: u32,
    samples: &mut [i64],
) -> Result<Subframe, FrameError> {
    if bits.read_bit()? {
        return Err(FrameError::Invalid("a subframe has a reserved bit"));
    }
    let subframe_type = bits.read(6)?;
    // The least significant bits that are zero in every sample are not stored.
    let wasted_bits = if bits.read_bit()? {
        bits.read_unary()? + 1
    } else {
        0
    };
    let bits_per_sample = u64::from(bits_per_sample)
        .checked_sub(wasted_bits)
        .filter(|&bits| bits > 0)
        .ok_or(FrameError::Invalid("a subframe has samples without bits"))?
        as u32;
    let mut coefficients = [0; MAX_ORDER];
    let (order, shift) = match subframe_type {
        0 => {
            samples[0] = bits.read_signed(bits_per_sample)?;
            (0, 0)
        }
        1 => {
            for sample in samples {
                *sample = bits.read_signed(bits_per_sample)?;
            }
            (0, 0)
        }
        8..=12 => {
            let order = subframe_type as usize - 8;
            read_warm_up(bits, bits_per_sample, order, samples)?;
            read_residual(bits, order, samples)?;
            let fixed: &[i64] = match order {
                0 => &[],
                1 => &[1],
                2 => &[2, -1],
                3 => &[3, -3, 1],
                _ => &[4, -6, 4, -1],
            };
            coefficients[..order].copy_from_slice(fixed);
            (order, 0)
        }
        32..=63 => {
            let order = subframe_type as usize - 31;
            read_warm_up(bits, bits_per_sample, order, samples)?;
            let precision = bits.read(4)? + 1;
            if precision == 16 {
                return Err(FrameError::Invalid("a predictor has a forbidden precision"));
            }
            let shift = u32::try_from(bits.read_signed(5)?)
                .map_err(|_| FrameError::Invalid("a predictor has a negative shift"))?;
            for coefficient in &mut coefficients[..order] {
                *coefficient = bits.read_signed(precision)?;
            }
            read_residual(bits, order, samples)?;
            (order, shift)
        }
        _ => return Err(FrameError::Invalid("a subframe has a reserved type")),
    };
    Ok(Subframe {
        is_constant: subframe_type == 0,
        coefficients,
        order,
        shift,
        wasted_bits: wasted_bits as u32,
    })
}

/// Reads the samples before the first predicted one, which are not compressed.
fn read_warm_up(
    bits: &mut BitReader<'_>,
    bits_per_sample: u32,
    order: usize,
    samples: &mut [i64],
) -> Result<(), FrameError> {
    let warm_up = samples.get_mut(..order).ok_or(FrameError::Invalid(
        "a predictor needs more samples than there are in the block",
    ))?;
    for sample in warm_up {
        *sample = bits.read_signed(bits_per_sample)?;
    }
    Ok(())
}

/// Reads the differences between the samples and their prediction (RFC 9639, section 9.2.7).
///
/// The first `order` samples are unchanged, because they are not predicted.
fn read_residual(
    bits: &mut BitReader<'_>,
    order: usize,
    samples: &mut [i64],
) -> Result<(), FrameError> {
    let parameter_bits = match bits.read(2)? {
        0 => 4,
        1 => 5,
        _ => {
            return Err(FrameError::Invalid(
                "a residual has a reserved coding method",
            ));
        }
    };
    let escape_code = (1 << parameter_bits) - 1;
    let partition_order = bits.read(4)?;
    let partition_len = samples.len() >> partition_order;
    // The specification requires at least one residual in the first partition, but some encoders
    // may create an empty one.
    if partition_len << partition_order != samples.len() || partition_len < order {
        return Err(FrameError::Invalid(
            "a residual has an invalid partition order",
        ));
    }
    let mut start = order;
    for partition in 1..=1 << partition_order {
        let end = partition * partition_len;
        let residuals = &mut samples[start..end];
        let parameter = bits.read(parameter_bits)?;
        if parameter == escape_code {
            match bits.read(5)? {
                0 => residuals.fill(0),
                residual_bits => {
                    for residual in residuals {
                        *residual = bits.read_signed(residual_bits)?;
                    }
                }
            }
        } else {
            bits.read_rice(parameter, residuals)?;
            let mut max = 0;
            for residual in residuals {
                let folded = residual.cast_unsigned();
                max = folded.max(max);
                *residual = (folded >> 1).cast_signed() ^ -(folded & 1).cast_signed();
            }
            // The largest 32-bit number is the forbidden residual -2^31.
            if max >= u32::MAX.into() {
                return Err(FrameError::Invalid("a residual has too many bits"));
            }
        }
        start = end;
    }
    Ok(())
}

/// Replaces each residual after the first `coefficients.len()` samples with the sample.
///
/// Each sample is predicted from the ones before it, starting with the previous one.
fn add_prediction(coefficients: &[i64], shift: u32, samples: &mut [i64]) {
    /// Calls the function for the order, which is much faster than one function for all orders.
    macro_rules! dispatch {
        ($($order:literal)*) => {
            match coefficients.len() {
                $($order => add_prediction_of_order::<$order>(coefficients, shift, samples),)*
                _ => {}
            }
        };
    }
    dispatch!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32);
}

fn add_prediction_of_order<const ORDER: usize>(
    coefficients: &[i64],
    shift: u32,
    samples: &mut [i64],
) {
    let Ok(coefficients) = <&[i64; ORDER]>::try_from(coefficients) else {
        return;
    };
    for index in ORDER..samples.len() {
        let (before, rest) = samples.split_at_mut(index);
        if let (Some(before), Some(sample)) = (before.last_chunk::<ORDER>(), rest.first_mut()) {
            let mut sum = 0i64;
            for lag in 0..ORDER {
                let product = before[ORDER - 1 - lag].wrapping_mul(coefficients[lag]);
                sum = sum.wrapping_add(product);
            }
            *sample = sample.wrapping_add(sum >> shift);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns a header with the given bytes after the sync code, and its checksum.
    fn parse_header(fields: &[u8]) -> Result<FrameHeader, FrameError> {
        let mut bytes = [&[0xFF, 0xF8], fields].concat();
        bytes.push(crc8(&bytes));
        FrameHeader::parse(&bytes)
    }

    /// The values of table 14 and 15 in the specification.
    #[test]
    fn header_values() {
        let block_sizes: Vec<_> = (1..16)
            .map(|code| {
                // The size is stored in 8 or 16 bits for the codes 6 and 7.
                let stored: &[u8] = match code {
                    6 => &[99],
                    7 => &[0x12, 0x33],
                    _ => &[],
                };
                let header = parse_header(&[&[code << 4, 0, 0], stored].concat());
                header.unwrap().block_size
            })
            .collect();
        let expected = [
            192, 576, 1152, 2304, 4608, 100, 0x1234, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768,
        ];
        assert_eq!(block_sizes, expected);

        let sample_rates: Vec<_> = (0..15)
            .map(|code| {
                let stored: &[u8] = match code {
                    12 => &[37],
                    13 => &[0x12, 0x34],
                    14 => &[0x12, 0x34],
                    _ => &[],
                };
                let header = parse_header(&[&[0x10 | code, 0, 0], stored].concat());
                header.unwrap().sample_rate.unwrap_or(0)
            })
            .collect();
        let expected = [
            0, 88200, 176400, 192000, 8000, 16000, 22050, 24000, 32000, 44100, 48000, 96000, 37000,
            0x1234, 46600,
        ];
        assert_eq!(sample_rates, expected);
    }

    #[test]
    fn invalid_headers() {
        let reason = |fields: &[u8]| match parse_header(fields) {
            Err(FrameError::Invalid(reason)) => reason,
            result => panic!("{result:?}"),
        };
        assert_eq!(reason(&[0, 0, 0]), "a frame has a reserved block size");
        let largest = reason(&[0x70, 0, 0, 0xFF, 0xFF]);
        assert_eq!(largest, "a frame has a forbidden block size");
        assert!(parse_header(&[0x70, 0, 0, 0xFF, 0xFE]).is_ok());
        let sample_rate = reason(&[0x1F, 0, 0]);
        assert_eq!(sample_rate, "a frame has a forbidden sample rate");
        assert_eq!(reason(&[0x10, 0xB0, 0]), "a frame has reserved channels");
        let bit_depth = reason(&[0x10, 0x06, 0]);
        assert_eq!(bit_depth, "a frame has a reserved bit depth");
        assert_eq!(
            reason(&[0x10, 0x01, 0]),
            "a frame header has a reserved bit"
        );
        assert_eq!(
            FrameHeader::parse(&[0xFF, 0xF8, 0x10, 0, 0, 1]),
            Err(FrameError::Invalid(
                "the checksum of a frame header does not match"
            ))
        );
    }

    #[test]
    fn coded_numbers() {
        let read = |bytes: &[u8]| read_coded_number(&mut BitReader::new(bytes));
        assert_eq!(read(&[0x7F]), Ok(0x7F));
        assert_eq!(read(&[0xC2, 0x80]), Ok(0x80));
        assert_eq!(read(&[0xEF, 0xBF, 0xBF]), Ok(0xFFFF));
        assert_eq!(read(&[0xF0, 0x90, 0x80, 0x80]), Ok(0x1_0000));
        assert_eq!(read(&[0xFD, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF]), Ok(0x7FFF_FFFF));
        // The example in section 9.1.5 of the specification.
        assert_eq!(
            read(&[0xFE, 0xAF, 0x9F, 0xB5, 0xA3, 0xB8, 0x80]),
            Ok(51_000_000_000)
        );
        let invalid = Err(FrameError::Invalid("a frame has an invalid number"));
        assert_eq!(read(&[0x80]), invalid);
        assert_eq!(read(&[0xFF]), invalid);
        assert_eq!(read(&[0xC2, 0xC0]), invalid);
        assert_eq!(read(&[0xC2]), Err(FrameError::Incomplete));
    }
}
