//! Writing of frames, whose data can start in the frames before.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::bit_writer::BitWriter;
use crate::frame_decoder::MAX_RESERVOIR_LEN;
use crate::header::{HEADER_LEN, Header, Version};
use crate::side_info::{BlockType, Granule};

/// The number of bytes that a decoder must be able to keep, which is the size of the largest frame
/// at 48 kHz.
const DECODER_BUFFER_LEN: usize = 960;

/// The number of the block type in the configuration of a granule.
const fn block_type_number(block_type: BlockType) -> u32 {
    match block_type {
        BlockType::Long => 0,
        BlockType::Start => 1,
        BlockType::Short => 2,
        BlockType::Stop => 3,
    }
}

/// The frames that are not complete yet.
#[derive(Debug, Default)]
pub(crate) struct FrameWriter {
    frames: VecDeque<PendingFrame>,
    /// The number of bytes that are not used in the frames.
    free_len: usize,
}

#[derive(Debug)]
struct PendingFrame {
    bytes: Vec<u8>,
    len: usize,
}

impl FrameWriter {
    /// Returns the number of bytes in the previous frames that the next one can use.
    pub(crate) fn free_len(&self) -> usize {
        self.free_len
    }

    /// Adds a frame, and appends the frames that are complete to `buf`.
    ///
    /// `configuration` contains the header and the configuration of the granules. `data` starts
    /// `reservoir_len` bytes before the frame, and must fit in them and in the frame. The other
    /// bytes that are free in the previous frames stay unused.
    pub(crate) fn add(
        &mut self,
        header: &Header,
        reservoir_len: usize,
        configuration: Vec<u8>,
        data: &[u8],
        buf: &mut Vec<u8>,
    ) {
        debug_assert!(reservoir_len <= self.free_len);
        self.fill(core::iter::repeat_n(0, self.free_len - reservoir_len), buf);
        let len = header.frame_len().unwrap_or_default();
        self.free_len += len - configuration.len();
        self.frames.push_back(PendingFrame {
            bytes: configuration,
            len,
        });
        debug_assert!(data.len() <= self.free_len);
        self.fill(data.iter().copied(), buf);
    }

    /// Completes all frames.
    pub(crate) fn finish(&mut self, buf: &mut Vec<u8>) {
        self.fill(core::iter::repeat_n(0, self.free_len), buf);
    }

    fn fill(&mut self, mut data: impl ExactSizeIterator<Item = u8>, buf: &mut Vec<u8>) {
        self.free_len -= data.len();
        while let Some(frame) = self.frames.front_mut() {
            let missing_len = frame.len - frame.bytes.len();
            frame.bytes.extend(data.by_ref().take(missing_len));
            if frame.bytes.len() < frame.len {
                break;
            }
            buf.append(&mut frame.bytes);
            self.frames.pop_front();
        }
    }
}

/// Returns the largest number of bytes in the previous frames that a frame like this one can use.
///
/// A decoder has to keep them together with the frame.
pub(crate) fn max_reservoir_len(header: &Header) -> usize {
    let max_len = match header.version {
        Version::Mpeg1 => MAX_RESERVOIR_LEN,
        Version::Mpeg2 | Version::Mpeg25 => 255,
    };
    let len = header.frame_len().unwrap_or_default();
    max_len.min(DECODER_BUFFER_LEN.saturating_sub(len))
}

/// Encodes the configuration of a frame.
///
/// Each granule has the numbers of bands in the first two regions.
pub(crate) fn encode_side_info(
    header: &Header,
    reservoir_len: usize,
    granules: &[Vec<(Granule, [usize; 2])>],
) -> Vec<u8> {
    let mut bits = BitWriter::default();
    let is_first_version = header.version == Version::Mpeg1;
    if is_first_version {
        bits.write(reservoir_len as u32, 9);
        bits.write(0, if header.channel_count == 1 { 5 } else { 3 }); // Private bits.
        for (granule, _) in granules.last().into_iter().flatten() {
            for is_reused in granule.reused_groups {
                bits.write_flag(is_reused);
            }
        }
    } else {
        bits.write(reservoir_len as u32, 8);
        bits.write(0, header.channel_count as u32); // Private bits.
    }
    for (granule, region_bands) in granules.iter().flatten() {
        bits.write(granule.bit_count as u32, 12);
        bits.write(granule.paired_len as u32 / 2, 9);
        bits.write(granule.gain, 8);
        bits.write(
            granule.scale_factor_sizes,
            if is_first_version { 4 } else { 9 },
        );
        let has_other_window = granule.block_type != BlockType::Long;
        bits.write_flag(has_other_window);
        if has_other_window {
            bits.write(block_type_number(granule.block_type), 2);
            bits.write_flag(granule.is_mixed);
            for &table in &granule.tables[..2] {
                bits.write(table.into(), 5);
            }
            for gain in granule.window_gains {
                bits.write(gain, 3);
            }
        } else {
            for table in granule.tables {
                bits.write(table.into(), 5);
            }
            bits.write(region_bands[0] as u32 - 1, 4);
            bits.write(region_bands[1] as u32 - 1, 3);
        }
        if is_first_version {
            bits.write_flag(granule.has_emphasis);
        }
        bits.write_flag(granule.has_large_steps);
        bits.write_flag(granule.has_second_quad_table);
    }
    let bytes = bits.finish();
    debug_assert_eq!(bytes.len(), header.data_start() - HEADER_LEN);
    bytes
}
