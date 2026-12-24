//! The headers of a Vorbis stream (Vorbis I specification, section 4.2).

use crate::DecodeError;
use crate::bit_reader::{BitReader, EndOfPacket, bit_width};
use crate::codebook::{Codebook, MAX_TOTAL_LEN};
use crate::floor::Floor;
use crate::residue::Residue;
use alloc::vec;
use alloc::vec::Vec;

/// The type of each header packet.
pub(crate) const IDENTIFICATION: u8 = 1;
pub(crate) const COMMENT: u8 = 3;
pub(crate) const SETUP: u8 = 5;

/// An error in the headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetupError {
    Invalid(&'static str),
    Unsupported(&'static str),
}

impl SetupError {
    pub(crate) const MISSING_CODEBOOK: Self = Self::Invalid("a codebook does not exist");
}

impl From<EndOfPacket> for SetupError {
    fn from(_: EndOfPacket) -> Self {
        Self::Invalid("a header is incomplete")
    }
}

impl From<SetupError> for DecodeError {
    fn from(error: SetupError) -> Self {
        match error {
            SetupError::Invalid(reason) => Self::InvalidData(reason),
            SetupError::Unsupported(reason) => Self::Unsupported(reason),
        }
    }
}

/// Returns the contents of a header packet, or `None` if it has another type.
fn header_contents(packet: &[u8], packet_type: u8) -> Option<&[u8]> {
    packet.strip_prefix(&[packet_type])?.strip_prefix(b"vorbis")
}

/// The properties in the identification header.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Identification {
    pub(crate) channel_count: u8,
    pub(crate) sample_rate: u32,
    /// The sizes of a short and of a long block.
    pub(crate) block_lens: [usize; 2],
}

impl Identification {
    /// Parses the first packet (section 4.2.2), or returns `None` if it is not from a Vorbis
    /// stream.
    pub(crate) fn parse(packet: &[u8]) -> Option<Result<Self, SetupError>> {
        header_contents(packet, IDENTIFICATION)
            .map(|contents| Self::read(&mut BitReader::new(contents)))
    }

    fn read(bits: &mut BitReader<'_>) -> Result<Self, SetupError> {
        if bits.read(32)? != 0 {
            return Err(SetupError::Unsupported("the version of Vorbis is unknown"));
        }
        let channel_count = bits.read(8)? as u8;
        let sample_rate = bits.read(32)?;
        let _bit_rates = [bits.read(32)?, bits.read(32)?, bits.read(32)?];
        let block_lens = [1 << bits.read(4)?, 1 << bits.read(4)?];
        if channel_count == 0 || sample_rate == 0 {
            return Err(SetupError::Invalid(
                "there are no channels, or no sample rate",
            ));
        }
        if block_lens[0] > block_lens[1] || block_lens.iter().any(|len| !(64..=8192).contains(len))
        {
            return Err(SetupError::Invalid("a block size is invalid"));
        }
        if !bits.read_flag()? {
            return Err(SetupError::Invalid("a header is incomplete"));
        }
        Ok(Self {
            channel_count,
            sample_rate,
            block_lens,
        })
    }
}

/// The configuration of the decoder in the setup header.
#[derive(Debug)]
pub(crate) struct Setup {
    pub(crate) codebooks: Vec<Codebook>,
    pub(crate) floors: Vec<Floor>,
    pub(crate) residues: Vec<Residue>,
    pub(crate) mappings: Vec<Mapping>,
    pub(crate) modes: Vec<Mode>,
}

/// How the channels of a block are stored.
#[derive(Debug)]
pub(crate) struct Mapping {
    /// The pairs of channels that are stored as magnitude and angle.
    pub(crate) couplings: Vec<(usize, usize)>,
    /// The group of each channel.
    pub(crate) channel_groups: Vec<usize>,
    pub(crate) groups: Vec<ChannelGroup>,
}

/// The configuration of a group of channels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChannelGroup {
    pub(crate) floor: usize,
    pub(crate) residue: usize,
}

/// The configuration of a block.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mode {
    /// The index of the block size.
    pub(crate) size: usize,
    pub(crate) mapping: usize,
}

impl Setup {
    /// Parses the third packet (section 4.2.4).
    pub(crate) fn parse(
        packet: &[u8],
        identification: &Identification,
    ) -> Result<Self, SetupError> {
        let contents = header_contents(packet, SETUP)
            .ok_or(SetupError::Invalid("the setup header is missing"))?;
        let bits = &mut BitReader::new(contents);
        let channel_count = usize::from(identification.channel_count);

        let mut remaining_len = MAX_TOTAL_LEN;
        let codebook_count = bits.read(8)? + 1;
        let codebooks = (0..codebook_count)
            .map(|_| Codebook::read(bits, &mut remaining_len))
            .collect::<Result<Vec<_>, _>>()?;

        let transform_count = bits.read(6)? + 1;
        for _ in 0..transform_count {
            if bits.read(16)? != 0 {
                return Err(SetupError::Invalid("a time transform has an unknown type"));
            }
        }
        let spectrum_lens = identification.block_lens.map(|len| len / 2);
        let floor_count = bits.read(6)? + 1;
        let floors = (0..floor_count)
            .map(|_| Floor::read(bits, &codebooks, spectrum_lens))
            .collect::<Result<Vec<_>, _>>()?;
        let residue_count = bits.read(6)? + 1;
        let residues = (0..residue_count)
            .map(|_| Residue::read(bits, &codebooks))
            .collect::<Result<Vec<_>, _>>()?;
        let mapping_count = bits.read(6)? + 1;
        let mappings = (0..mapping_count)
            .map(|_| Mapping::read(bits, channel_count, floors.len(), residues.len()))
            .collect::<Result<Vec<_>, _>>()?;
        let mode_count = bits.read(6)? + 1;
        let modes = (0..mode_count)
            .map(|_| Mode::read(bits, mappings.len()))
            .collect::<Result<Vec<_>, _>>()?;
        if !bits.read_flag()? {
            return Err(SetupError::Invalid("a header is incomplete"));
        }
        Ok(Self {
            codebooks,
            floors,
            residues,
            mappings,
            modes,
        })
    }
}

impl Mapping {
    fn read(
        bits: &mut BitReader<'_>,
        channel_count: usize,
        floor_count: usize,
        residue_count: usize,
    ) -> Result<Self, SetupError> {
        if bits.read(16)? != 0 {
            return Err(SetupError::Invalid("a mapping has an unknown type"));
        }
        let group_count = if bits.read_flag()? {
            bits.read_index(4)? + 1
        } else {
            1
        };
        let coupling_count = if bits.read_flag()? {
            bits.read(8)? + 1
        } else {
            0
        };
        let channel_bits = bit_width(channel_count - 1);
        let couplings = (0..coupling_count)
            .map(|_| {
                let magnitude = bits.read_index(channel_bits)?;
                let angle = bits.read_index(channel_bits)?;
                if magnitude == angle || magnitude.max(angle) >= channel_count {
                    return Err(SetupError::Invalid("a mapping has an invalid channel"));
                }
                Ok((magnitude, angle))
            })
            .collect::<Result<_, _>>()?;
        if bits.read(2)? != 0 {
            return Err(SetupError::Invalid("a mapping has an unknown property"));
        }
        let channel_groups = if group_count > 1 {
            (0..channel_count)
                .map(|_| bits.read_index(4))
                .collect::<Result<_, _>>()?
        } else {
            vec![0; channel_count]
        };
        let groups = (0..group_count)
            .map(|_| {
                bits.read(8)?; // The time transform, which is not used.
                Ok(ChannelGroup {
                    floor: bits.read_index(8)?,
                    residue: bits.read_index(8)?,
                })
            })
            .collect::<Result<Vec<_>, EndOfPacket>>()?;
        if channel_groups.iter().any(|&group| group >= group_count)
            || groups
                .iter()
                .any(|group| group.floor >= floor_count || group.residue >= residue_count)
        {
            return Err(SetupError::Invalid("a mapping has an invalid part"));
        }
        Ok(Self {
            couplings,
            channel_groups,
            groups,
        })
    }
}

impl Mode {
    fn read(bits: &mut BitReader<'_>, mapping_count: usize) -> Result<Self, SetupError> {
        let size = bits.read_index(1)?;
        let window_type = bits.read(16)?;
        let transform_type = bits.read(16)?;
        let mapping = bits.read_index(8)?;
        if window_type != 0 || transform_type != 0 || mapping >= mapping_count {
            return Err(SetupError::Invalid("a mode is invalid"));
        }
        Ok(Self { size, mapping })
    }
}

/// Reads the index of a codebook that exists.
pub(crate) fn codebook_index(
    bits: &mut BitReader<'_>,
    codebooks: &[Codebook],
) -> Result<usize, SetupError> {
    let index = bits.read_index(8)?;
    if index >= codebooks.len() {
        return Err(SetupError::MISSING_CODEBOOK);
    }
    Ok(index)
}
