//! The configuration of the granules in a frame.

use crate::bands::{Bands, long_band_start, short_band_start};
use crate::bit_reader::BitReader;
use crate::header::{GRANULE_LEN, Header, Version};

/// The shape of the windows of a granule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BlockType {
    #[default]
    Long,
    /// A long window whose second half is short.
    Start,
    /// Three short windows.
    Short,
    /// A long window whose first half is short.
    Stop,
}

/// The configuration of one granule of one channel.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Granule {
    /// The number of bits of the scale factors and the spectrum.
    pub(crate) bit_count: usize,
    /// The number of values that are stored in pairs.
    pub(crate) paired_len: usize,
    pub(crate) gain: u32,
    /// The number that selects the sizes of the scale factors.
    pub(crate) scale_factor_sizes: u32,
    pub(crate) block_type: BlockType,
    /// Whether the lowest frequencies have a normal long window.
    pub(crate) is_mixed: bool,
    /// The Huffman table of each region.
    pub(crate) tables: [u8; 3],
    /// The positions in the spectrum at which the first two regions end.
    pub(crate) region_ends: [usize; 2],
    /// The attenuation of each short window.
    pub(crate) window_gains: [u32; 3],
    /// Whether the scale factors of the highest bands are increased.
    pub(crate) has_emphasis: bool,
    /// Whether the steps of the scale factors are twice as large.
    pub(crate) has_large_steps: bool,
    /// Whether the values that are stored in groups of four use the second table.
    pub(crate) has_second_quad_table: bool,
    /// The groups of scale factors that are the same as in the first granule.
    pub(crate) reused_groups: [bool; 4],
}

impl Granule {
    pub(crate) fn bands(&self, header: &Header) -> Bands {
        Bands::new(header, self.block_type == BlockType::Short, self.is_mixed)
    }

    /// Returns the end of the first region in a granule without the window of a normal long block.
    pub(crate) fn first_region_end(header: &Header, block_type: BlockType) -> usize {
        if block_type != BlockType::Short {
            long_band_start(header, 8)
        } else {
            // In a mixed block, long bands take the place of the first three short ones.
            short_band_start(header, 3)
        }
    }
}

/// The configuration of a frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SideInfo {
    /// The number of bytes before the data of this frame at which its granules start.
    pub(crate) reservoir_len: usize,
    /// The configuration of each channel in each granule.
    pub(crate) granules: [[Granule; 2]; 2],
}

impl SideInfo {
    pub(crate) fn parse(bytes: &[u8], header: &Header) -> Result<Self, &'static str> {
        let bits = &mut BitReader::new(bytes);
        let channel_count = header.channel_count;
        let mut side_info = Self::default();
        let mut reused_groups = [[false; 4]; 2];
        if header.version == Version::Mpeg1 {
            side_info.reservoir_len = bits.read(9) as usize;
            bits.skip(if channel_count == 1 { 5 } else { 3 }); // Private bits.
            for group in reused_groups[..channel_count].as_flattened_mut() {
                *group = bits.read_flag();
            }
        } else {
            side_info.reservoir_len = bits.read(8) as usize;
            bits.skip(channel_count as u32); // Private bits.
        }
        for (index, granules) in side_info.granules[..header.granule_count()]
            .iter_mut()
            .enumerate()
        {
            for (channel, granule) in granules[..channel_count].iter_mut().enumerate() {
                *granule = read_granule(bits, header, channel)?;
                if index == 1 {
                    granule.reused_groups = reused_groups[channel];
                }
            }
        }
        debug_assert_eq!(bits.position(), bytes.len() * 8);
        Ok(side_info)
    }
}

fn read_granule(
    bits: &mut BitReader<'_>,
    header: &Header,
    channel: usize,
) -> Result<Granule, &'static str> {
    let is_first_version = header.version == Version::Mpeg1;
    let mut granule = Granule {
        bit_count: bits.read(12) as usize,
        paired_len: bits.read(9) as usize * 2,
        gain: bits.read(8),
        scale_factor_sizes: bits.read(if is_first_version { 4 } else { 9 }),
        ..Granule::default()
    };
    if granule.paired_len > GRANULE_LEN {
        return Err("a granule has too many values");
    }
    let has_other_window = bits.read_flag();
    if has_other_window {
        granule.block_type = match bits.read(2) {
            0 => return Err("a granule has an invalid block type"),
            1 => BlockType::Start,
            2 => BlockType::Short,
            _ => BlockType::Stop,
        };
        granule.is_mixed = bits.read_flag();
        // The bands of such a block are not defined.
        if granule.is_mixed && granule.block_type == BlockType::Short && header.sample_rate == 8000
        {
            return Err("a granule has a mixed block at 8 kHz");
        }
        for table in &mut granule.tables[..2] {
            *table = bits.read(5) as u8;
        }
        granule.window_gains = [0; 3].map(|_| bits.read(3));
        let first_end = Granule::first_region_end(header, granule.block_type);
        granule.region_ends = [first_end, GRANULE_LEN];
    } else {
        granule.tables = [0; 3].map(|_| bits.read(5) as u8);
        let first_end = bits.read(4) as usize + 1;
        let second_end = first_end + bits.read(3) as usize + 1;
        granule.region_ends = [first_end, second_end].map(|band| long_band_start(header, band));
    }
    granule.has_emphasis = if is_first_version {
        bits.read_flag()
    } else {
        // The sizes have another meaning if the scale factors are positions for intensity stereo.
        let has_positions = header.has_intensity && channel == 1;
        !has_positions && granule.scale_factor_sizes >= 500
    };
    granule.has_large_steps = bits.read_flag();
    granule.has_second_quad_table = bits.read_flag();
    Ok(granule)
}
