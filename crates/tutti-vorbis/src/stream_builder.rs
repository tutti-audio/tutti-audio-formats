//! Writing of the headers and packets of a stream (Vorbis I specification, section 4).

use alloc::vec::Vec;

use crate::bit_reader::bit_width;
use crate::bit_writer::BitWriter;
use crate::codebook_builder::CodebookBuilder;
use crate::encoder_options::EncodedFields;
use crate::floor_builder::FloorBuilder;
use crate::page_writer::PageWriter;
use crate::residue_builder::{ResidueBuilder, Weights};
use crate::setup::{COMMENT, IDENTIFICATION, SETUP};
use tutti_audio_file::ogg::crc32;

/// The number of elements in a partition of a residue.
pub(crate) const PARTITION_LEN: usize = 16;
/// The name of the encoder in the comment header.
const VENDOR: &str = concat!("tutti-vorbis ", env!("CARGO_PKG_VERSION"));

/// The integers that represent a block.
#[derive(Clone, Debug)]
pub(crate) struct QuantizedBlock {
    /// The index of the block size.
    pub(crate) size: usize,
    /// The indices of the sizes of the previous and the next block.
    pub(crate) neighbors: [usize; 2],
    /// The position after the last sample that can be decoded with this block, in frames.
    pub(crate) end: u64,
    /// The heights of the floor of each channel, or `None` if the channel is silent.
    ///
    /// This and `residues` are empty if all channels are silent.
    pub(crate) heights: Vec<Option<Vec<i32>>>,
    /// The residue of each channel. All have the same length, and the elements after it are zero.
    pub(crate) residues: Vec<Vec<i32>>,
}

impl QuantizedBlock {
    /// Returns the block with magnitudes and angles for the channels in `coupling`.
    fn coupled(&self, (first, second): (usize, usize)) -> Self {
        let mut block = self.clone();
        // A silent block has no residues.
        if let Ok([first, second]) = block.residues.get_disjoint_mut([first, second]) {
            couple(first, second);
        }
        block
    }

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

/// How the blocks of one size are stored. Its index is that of the floor, residue, mapping and
/// mode.
#[derive(Debug)]
struct Format {
    size: usize,
    /// The channels whose residues are magnitudes and angles.
    coupling: Option<(usize, usize)>,
    /// The index of the first codebook. Those of the floor precede those of the residue.
    first_codebook: usize,
    floor_codebooks: Vec<CodebookBuilder>,
    residue: Option<ResidueBuilder>,
}

/// The properties of a stream.
#[derive(Debug)]
pub(crate) struct StreamBuilder {
    pub(crate) channel_count: u8,
    pub(crate) sample_rate: u32,
    pub(crate) block_lens: [usize; 2],
    pub(crate) floors: [FloorBuilder; 2],
    pub(crate) fields: EncodedFields,
}

/// A stream with headers.
#[derive(Debug)]
pub(crate) struct Stream {
    formats: Vec<Format>,
    pages: PageWriter,
    has_audio: bool,
    /// Whether a page with audio is complete.
    has_audio_page: bool,
}

impl Stream {
    /// Returns the size of the pages that were not taken, including the one that is not complete.
    pub(crate) fn len(&self) -> usize {
        self.pages.len()
    }

    /// Moves the complete pages to `buf`.
    pub(crate) fn take_pages(&mut self, buf: &mut Vec<u8>) {
        self.pages.take_pages(buf);
    }

    /// Ends the last page.
    pub(crate) fn finish(&mut self) {
        self.pages.end_page(true);
    }
}

impl StreamBuilder {
    /// Creates a stream with codebooks for `blocks`, which are not written yet.
    ///
    /// Each block can be written with any of `couplings`. The residues of its channels are
    /// magnitudes and angles.
    ///
    /// If `allows_others` is `true`, other blocks can be written too.
    pub(crate) fn start(
        &self,
        blocks: &[QuantizedBlock],
        couplings: &[Option<(usize, usize)>],
        allows_others: bool,
    ) -> Stream {
        let formats = self.formats(blocks, couplings, allows_others);
        let setup = self.setup_header(&formats);
        // Different files have different numbers, as far as possible without a random one.
        let mut pages = PageWriter::new(crc32(crc32(0, &setup), &self.fields.bytes));
        pages.write_packet(&self.identification_header(), 0);
        pages.end_page(false);
        pages.write_packet(&comment_header(&self.fields), 0);
        pages.write_packet(&setup, 0);
        Stream {
            formats,
            pages,
            has_audio: false,
            has_audio_page: false,
        }
    }

    /// Writes a block in the format that needs the fewest bytes.
    pub(crate) fn write_block(&self, stream: &mut Stream, block: &QuantizedBlock, is_last: bool) {
        if !stream.has_audio {
            // The headers are not in the same page as the audio.
            stream.pages.end_page(false);
            stream.has_audio = true;
        }
        if is_last && !stream.has_audio_page {
            // If the first page with audio were also the last one, some decoders could not tell
            // whether its position leaves out samples at the start or at the end.
            stream.pages.end_page(false);
        }
        let packet = (0..stream.formats.len())
            .filter(|&index| stream.formats[index].size == block.size)
            .map(|index| match stream.formats[index].coupling {
                Some(coupling) => {
                    self.audio_packet(&stream.formats, index, &block.coupled(coupling))
                }
                None => self.audio_packet(&stream.formats, index, block),
            })
            .min_by_key(Vec::len)
            .expect("there is a format for each size");
        stream.has_audio_page |= stream.pages.write_packet(&packet, block.end);
    }

    /// Creates the codebooks for each block size that occurs, and for each of `couplings`.
    fn formats(
        &self,
        blocks: &[QuantizedBlock],
        couplings: &[Option<(usize, usize)>],
        allows_others: bool,
    ) -> Vec<Format> {
        let Weights { initial, weight } = Weights::new(allows_others);
        let mut formats = Vec::new();
        let mut first_codebook = 0;
        for (size, floor) in self.floors.iter().enumerate() {
            let blocks: Vec<_> = blocks.iter().filter(|block| block.size == size).collect();
            if blocks.is_empty() && !allows_others {
                continue;
            }
            let mut counts = FloorBuilder::initial_counts(initial);
            for heights in blocks
                .iter()
                .flat_map(|block| block.heights.iter().flatten())
            {
                floor.count(heights, weight, &mut counts);
            }
            let other_len = allows_others.then_some(self.block_lens[size] / 2);
            for &coupling in couplings {
                let coupled: Vec<_> = coupling
                    .iter()
                    .flat_map(|&coupling| blocks.iter().map(move |block| block.coupled(coupling)))
                    .collect();
                let stored_residues = |block| QuantizedBlock::stored_residues(block, coupling);
                let residues: Vec<_> = if coupling.is_some() {
                    coupled.iter().flat_map(stored_residues).collect()
                } else {
                    blocks.iter().copied().flat_map(stored_residues).collect()
                };
                let format = Format {
                    size,
                    coupling,
                    first_codebook,
                    floor_codebooks: counts
                        .iter()
                        .map(|counts| CodebookBuilder::new(1, counts))
                        .collect(),
                    residue: ResidueBuilder::new(PARTITION_LEN, residues.into_iter(), other_len),
                };
                first_codebook += format.codebooks().count();
                formats.push(format);
            }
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
    fn setup_header(&self, formats: &[Format]) -> Vec<u8> {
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
        for (index, format) in (0..).zip(formats) {
            bits.write(0, 16); // The type of the mapping.
            bits.write_flag(false); // One group of channels.
            bits.write_flag(format.coupling.is_some());
            if let Some((magnitude, angle)) = format.coupling {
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

    /// Returns the packet of a block (section 4.3) in the format `index`, which has its size.
    ///
    /// The residues of `block` are those for the coupling of the format.
    fn audio_packet(&self, formats: &[Format], index: usize, block: &QuantizedBlock) -> Vec<u8> {
        let format = &formats[index];
        let mut bits = BitWriter::default();
        bits.write_flag(false); // The type of the packet.
        bits.write(index as u32, bit_width(formats.len() - 1));
        if block.size == 1 {
            for size in block.neighbors {
                bits.write(size as u32, 1);
            }
        }
        for channel in 0..usize::from(self.channel_count) {
            let heights = block.heights.get(channel).and_then(Option::as_ref);
            bits.write_flag(heights.is_some());
            if let Some(heights) = heights {
                self.floors[block.size].write_heights(&mut bits, heights, &format.floor_codebooks);
            }
        }
        if let Some(residue) = &format.residue {
            residue.write_vectors(&mut bits, &block.stored_residues(format.coupling));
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

/// Converts two channels to magnitudes and angles, the inverse of section 4.3.5 of the Vorbis I
/// specification.
fn couple(first: &mut [i32], second: &mut [i32]) {
    for (first, second) in first.iter_mut().zip(second) {
        let (left, right) = (*first, *second);
        let magnitude = if left.abs() > right.abs() {
            left
        } else {
            right
        };
        let angle = if magnitude > 0 {
            left - right
        } else {
            right - left
        };
        (*first, *second) = (magnitude, angle);
    }
}
