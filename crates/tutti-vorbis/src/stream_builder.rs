//! Writing of the headers and packets of a stream (Vorbis I specification, section 4).

use alloc::vec;
use alloc::vec::Vec;

use crate::bit_reader::bit_width;
use crate::bit_writer::BitWriter;
use crate::checksum::crc32;
use crate::codebook_builder::CodebookBuilder;
use crate::encoder_options::EncodedFields;
use crate::floor_builder::FloorBuilder;
use crate::page_writer::PageWriter;
use crate::residue_builder::ResidueBuilder;
use crate::setup::{COMMENT, IDENTIFICATION, SETUP};

/// The number of elements in a partition of a residue.
const PARTITION_LEN: usize = 16;
/// The name of the encoder in the comment header.
const VENDOR: &str = concat!("tutti-vorbis ", env!("CARGO_PKG_VERSION"));

/// The integers that represent a block.
#[derive(Debug)]
pub(crate) struct QuantizedBlock {
    /// The index of the block size.
    pub(crate) size: usize,
    /// The position after the last sample that can be decoded with this block, in frames.
    pub(crate) end: u64,
    /// The heights of the floor of each channel, or `None` if the channel is silent.
    pub(crate) heights: Vec<Option<Vec<i32>>>,
    /// The residue of each channel.
    pub(crate) residues: Vec<Vec<i32>>,
}

impl QuantizedBlock {
    /// Returns the residues that are stored. The channels of a pair are both stored, or neither.
    fn stored_residues(&self, coupling: Option<(usize, usize)>) -> Vec<&[i32]> {
        let is_audible = |channel: usize| self.heights[channel].is_some();
        let is_stored = |channel: usize| match coupling {
            Some((first, second)) if channel == first || channel == second => {
                is_audible(first) || is_audible(second)
            }
            _ => is_audible(channel),
        };
        (0..self.residues.len())
            .filter(|&channel| is_stored(channel))
            .map(|channel| &self.residues[channel][..])
            .collect()
    }
}

/// How the blocks of one size are stored. Its index is that of the floor, residue, mapping and mode.
#[derive(Debug)]
struct Format {
    size: usize,
    /// The index of the first codebook. Those of the floor precede those of the residue.
    first_codebook: usize,
    floor_codebooks: Vec<CodebookBuilder>,
    residue: Option<ResidueBuilder>,
}

/// The properties of a stream.
#[derive(Debug)]
pub(crate) struct StreamBuilder<'a> {
    pub(crate) channel_count: u8,
    pub(crate) sample_rate: u32,
    pub(crate) frames: u64,
    pub(crate) block_lens: [usize; 2],
    pub(crate) floors: &'a [FloorBuilder; 2],
    pub(crate) fields: &'a EncodedFields,
}

impl StreamBuilder<'_> {
    /// Returns the file with `blocks`. The residues of the channels in `coupling` are magnitudes and
    /// angles.
    pub(crate) fn encode(
        &self,
        blocks: &[QuantizedBlock],
        coupling: Option<(usize, usize)>,
    ) -> Vec<u8> {
        let formats = self.formats(blocks, coupling);
        let setup = self.setup_header(&formats, coupling);
        // Different files have different numbers, as far as possible without a random one.
        let mut pages = PageWriter::new(crc32(crc32(0, &setup), &self.fields.bytes));
        pages.write_packet(&self.identification_header(), 0);
        pages.end_page(false);
        pages.write_packet(&comment_header(self.fields), 0);
        pages.write_packet(&setup, 0);
        if self.frames == 0 {
            return pages.finish();
        }
        pages.end_page(false);
        let mut has_audio_page = false;
        for (index, block) in blocks.iter().enumerate() {
            if index + 1 == blocks.len() && !has_audio_page {
                // If the first page with audio were also the last one, some decoders could not tell
                // whether its position leaves out samples at the start or at the end.
                pages.end_page(false);
            }
            let size_at = |index: usize| blocks.get(index).map_or(1, |block| block.size);
            let neighbors = [size_at(index.wrapping_sub(1)), size_at(index + 1)];
            let packet = self.audio_packet(&formats, block, neighbors, coupling);
            has_audio_page |= pages.write_packet(&packet, block.end);
        }
        pages.finish()
    }

    /// Creates the codebooks for each block size that occurs.
    fn formats(&self, blocks: &[QuantizedBlock], coupling: Option<(usize, usize)>) -> Vec<Format> {
        let mut formats = Vec::new();
        let mut first_codebook = 0;
        for (size, floor) in self.floors.iter().enumerate() {
            let blocks: Vec<_> = blocks.iter().filter(|block| block.size == size).collect();
            if blocks.is_empty() {
                continue;
            }
            let mut counts = [vec![], vec![]];
            for heights in blocks
                .iter()
                .flat_map(|block| block.heights.iter().flatten())
            {
                floor.count(heights, &mut counts);
            }
            let residues = blocks
                .iter()
                .flat_map(|block| block.stored_residues(coupling));
            let format = Format {
                size,
                first_codebook,
                floor_codebooks: counts
                    .iter()
                    .map(|counts| CodebookBuilder::new(1, counts))
                    .collect(),
                residue: ResidueBuilder::new(PARTITION_LEN, residues),
            };
            first_codebook += format.codebooks().count();
            formats.push(format);
        }
        formats
    }

    /// Returns the first packet (section 4.2.2).
    fn identification_header(&self) -> Vec<u8> {
        let mut bits = header(IDENTIFICATION);
        bits.write(0, 32); // The version of Vorbis.
        bits.write(self.channel_count.into(), 8);
        bits.write(self.sample_rate, 32);
        for _ in 0..3 {
            bits.write(0, 32); // The bit rates, which are not stated.
        }
        for len in self.block_lens {
            bits.write(len.trailing_zeros(), 4);
        }
        bits.write_flag(true);
        bits.finish()
    }

    /// Returns the third packet (section 4.2.4).
    fn setup_header(&self, formats: &[Format], coupling: Option<(usize, usize)>) -> Vec<u8> {
        let mut bits = header(SETUP);
        let codebooks = || formats.iter().flat_map(Format::codebooks);
        bits.write(codebooks().count() as u32 - 1, 8);
        for codebook in codebooks() {
            codebook.write(&mut bits);
        }
        bits.write(0, 6); // One time transform, which is not used.
        bits.write(0, 16);
        let last_format = formats.len() as u32 - 1;
        bits.write(last_format, 6);
        for format in formats {
            self.floors[format.size].write(&mut bits, format.first_codebook);
        }
        bits.write(last_format, 6);
        for format in formats {
            match &format.residue {
                Some(residue) => residue.write(
                    &mut bits,
                    format.first_codebook + format.floor_codebooks.len(),
                ),
                None => ResidueBuilder::write_empty(&mut bits, format.first_codebook),
            }
        }
        bits.write(last_format, 6);
        for index in 0..=last_format {
            bits.write(0, 16); // The type of the mapping.
            bits.write_flag(false); // One group of channels.
            bits.write_flag(coupling.is_some());
            if let Some((magnitude, angle)) = coupling {
                let channel_bits = bit_width(usize::from(self.channel_count) - 1);
                bits.write(0, 8); // One pair.
                bits.write(magnitude as u32, channel_bits);
                bits.write(angle as u32, channel_bits);
            }
            bits.write(0, 2);
            bits.write(0, 8); // The time transform.
            bits.write(index, 8);
            bits.write(index, 8);
        }
        bits.write(last_format, 6);
        for (index, format) in formats.iter().enumerate() {
            bits.write(format.size as u32, 1);
            bits.write(0, 16); // The type of the window.
            bits.write(0, 16); // The type of the transform.
            bits.write(index as u32, 8);
        }
        bits.write_flag(true);
        bits.finish()
    }

    /// Returns the packet of a block between blocks with the sizes `neighbors` (section 4.3).
    fn audio_packet(
        &self,
        formats: &[Format],
        block: &QuantizedBlock,
        neighbors: [usize; 2],
        coupling: Option<(usize, usize)>,
    ) -> Vec<u8> {
        let mut bits = BitWriter::default();
        bits.write_flag(false); // The type of the packet.
        let (index, format) = formats
            .iter()
            .enumerate()
            .find(|(_, format)| format.size == block.size)
            .expect("there is a format for each size");
        bits.write(index as u32, bit_width(formats.len() - 1));
        if block.size == 1 {
            for size in neighbors {
                bits.write(size as u32, 1);
            }
        }
        for heights in &block.heights {
            bits.write_flag(heights.is_some());
            if let Some(heights) = heights {
                self.floors[block.size].write_heights(&mut bits, heights, &format.floor_codebooks);
            }
        }
        if let Some(residue) = &format.residue {
            residue.write_vectors(&mut bits, &block.stored_residues(coupling));
        }
        bits.finish()
    }
}

impl Format {
    /// Returns the codebooks in the order of their indices.
    fn codebooks(&self) -> impl Iterator<Item = &CodebookBuilder> {
        let residue = self.residue.iter().flat_map(ResidueBuilder::codebooks);
        self.floor_codebooks.iter().chain(residue)
    }
}

/// Returns the second packet (section 5).
fn comment_header(fields: &EncodedFields) -> Vec<u8> {
    let mut bits = header(COMMENT);
    bits.write(VENDOR.len() as u32, 32);
    bits.write_bytes(VENDOR.as_bytes());
    bits.write(fields.count, 32);
    bits.write_bytes(&fields.bytes);
    bits.write_flag(true);
    bits.finish()
}

/// Starts a header packet (section 4.2.1).
fn header(packet_type: u8) -> BitWriter {
    let mut bits = BitWriter::default();
    bits.write_bytes(&[packet_type]);
    bits.write_bytes(b"vorbis");
    bits
}
