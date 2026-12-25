//! Parsing of the metadata before the first frame of a FLAC file (RFC 9639, section 8).

use alloc::string::String;
use alloc::vec::Vec;

use tutti_buffers::{ChannelCount, SignalSpec};
use tutti_units::SampleRate;

use crate::byte_reader::ByteReader;
use crate::channel_layout::ChannelLayout;
use crate::frame_decoder::{FrameHeader, FramePosition};
use crate::vorbis_comment::find_speaker_mask;
use crate::{ApplicationBlock, CueSheet, DecodeError, Picture, VorbisComment};
use tutti_audio_file::io::{self, Read, Seek};

/// The bytes that every FLAC file starts with.
pub(crate) const SIGNATURE: &[u8; 4] = b"fLaC";
/// The metadata block type of the stream information.
pub(crate) const STREAM_INFO: u8 = 0;
/// The metadata block type of an application block.
const APPLICATION: u8 = 2;
/// The metadata block type of a Vorbis comment.
pub(crate) const VORBIS_COMMENT: u8 = 4;
/// The metadata block type of a cue sheet.
pub(crate) const CUE_SHEET: u8 = 5;
/// The metadata block type of a picture.
pub(crate) const PICTURE: u8 = 6;
/// The size of the stream information in bytes.
pub(crate) const STREAM_INFO_LEN: u8 = 34;
/// The name of the Vorbis comment field that stores the speaker mask.
pub(crate) const SPEAKER_MASK_FIELD: &str = "WAVEFORMATEXTENSIBLE_CHANNEL_MASK";

/// The properties of the samples, which can change between two frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StreamFormat {
    pub(crate) channel_count: ChannelCount,
    channel_layout: ChannelLayout,
    sample_rate: SampleRate,
    /// The number of bits per sample, from 4 to 32.
    pub(crate) bits_per_sample: u32,
}

impl StreamFormat {
    /// Returns the channel map and the sample rate.
    pub(crate) fn spec(&self) -> SignalSpec {
        let channels = self.channel_layout.to_channel_map(self.channel_count);
        SignalSpec::new(channels, self.sample_rate)
    }
}

/// The properties of a file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Metadata {
    /// The format of the frames whose headers do not state another one.
    pub(crate) format: StreamFormat,
    /// The minimum number of samples per channel in every frame except for the last.
    pub(crate) min_block_size: u64,
    /// The maximum number of samples per channel in a frame.
    pub(crate) max_block_size: u64,
    /// The number of samples per channel, if it is known.
    pub(crate) frames: Option<u64>,
    /// The MD5 checksum of the samples, if it is known.
    pub(crate) checksum: Option<[u8; 16]>,
    /// The position of the first frame in bytes.
    pub(crate) data_start: u64,
}

impl Metadata {
    /// Reads the metadata from the start of a file.
    pub(crate) fn read(reader: &mut ByteReader<impl Read + Seek>) -> Result<Self, DecodeError> {
        let mut position = skip_id3_tag(reader)?;
        if read_array(reader)? != Some(*SIGNATURE) {
            return Err(DecodeError::NotFlac);
        }
        position += SIGNATURE.len() as u64;

        let mut stream_info = None;
        let mut speaker_mask = None;
        loop {
            let BlockHeader {
                is_last,
                block_type,
                len,
            } = BlockHeader::read(reader)?;
            position += BlockHeader::LEN + len;
            match block_type {
                STREAM_INFO if stream_info.is_none() && len == u64::from(STREAM_INFO_LEN) => {
                    stream_info = Some(read_array(reader)?.ok_or(INCOMPLETE)?);
                }
                _ if stream_info.is_none() => {
                    return Err(DecodeError::InvalidData(
                        "the file does not start with its stream information",
                    ));
                }
                STREAM_INFO | FORBIDDEN_TYPE => {
                    return Err(DecodeError::InvalidData("a metadata block is not allowed"));
                }
                VORBIS_COMMENT if speaker_mask.is_none() => {
                    let len = len as usize;
                    let contents = reader.fill(len)?;
                    speaker_mask = find_speaker_mask(contents.get(..len).unwrap_or(contents));
                }
                _ => {}
            }
            reader.seek(position);
            if is_last {
                break;
            }
        }
        let stream_info = stream_info.ok_or(INCOMPLETE)?;
        Self::new(&stream_info, speaker_mask, position)
    }

    fn new(
        stream_info: &[u8; STREAM_INFO_LEN as usize],
        speaker_mask: Option<u32>,
        data_start: u64,
    ) -> Result<Self, DecodeError> {
        // The block sizes, the frame sizes, the packed properties, and an MD5 checksum.
        let min_block_size = u16::from_be_bytes([stream_info[0], stream_info[1]]);
        let max_block_size = u16::from_be_bytes([stream_info[2], stream_info[3]]);
        let packed = stream_info[10..18]
            .iter()
            .fold(0, |packed, &byte| packed << 8 | u64::from(byte));
        let sample_rate = (packed >> 44) as u32;
        let channel_count = ChannelCount::from((packed >> 41 & 0x7) as u16 + 1);
        let bits_per_sample = (packed >> 36 & 0x1F) as u32 + 1;
        let frames = packed & ((1 << 36) - 1);
        let checksum = stream_info.last_chunk().copied();

        if bits_per_sample < 4 {
            return Err(DecodeError::InvalidData("a sample has fewer than 4 bits"));
        }
        let sample_rate = SampleRate::new(sample_rate.into())
            .ok_or(DecodeError::InvalidData("the sample rate is zero"))?;
        let channel_layout =
            speaker_mask.map_or(ChannelLayout::Default, ChannelLayout::SpeakerMask);
        Ok(Self {
            format: StreamFormat {
                channel_count,
                channel_layout,
                sample_rate,
                bits_per_sample,
            },
            min_block_size: min_block_size.into(),
            max_block_size: max_block_size.into(),
            frames: (frames != 0).then_some(frames),
            checksum: checksum.filter(|checksum| *checksum != [0; 16]),
            data_start,
        })
    }

    /// Returns the position of the first sample of a frame.
    pub(crate) fn start_of(&self, header: &FrameHeader, fixed_block_size: u64) -> u64 {
        match header.position {
            FramePosition::FrameNumber(number) if self.has_frame_number(header) => {
                number * fixed_block_size
            }
            FramePosition::FrameNumber(number) | FramePosition::SampleNumber(number) => number,
        }
    }

    /// Returns whether a header has the number of the frame, and not that of its first sample.
    pub(crate) fn has_frame_number(&self, header: &FrameHeader) -> bool {
        // Before 2007, encoders did not mark frames of different sizes, and also stored the
        // number of samples (RFC 9639, appendix B.1).
        matches!(header.position, FramePosition::FrameNumber(_))
            && self.min_block_size == self.max_block_size
    }

    /// Returns the format of a frame, or `None` if its sample rate is zero.
    pub(crate) fn format_of(&self, header: &FrameHeader) -> Option<StreamFormat> {
        let mut format = self.format;
        let channel_count = header.channel_coding.channel_count();
        if channel_count != format.channel_count.count() {
            format.channel_count = ChannelCount::from(channel_count as u16);
            // The speaker mask in the metadata is for the other channels.
            format.channel_layout = ChannelLayout::Default;
        }
        if let Some(sample_rate) = header.sample_rate {
            format.sample_rate = SampleRate::new(sample_rate.into())?;
        }
        if let Some(bits_per_sample) = header.bits_per_sample {
            format.bits_per_sample = bits_per_sample;
        }
        Some(format)
    }
}

/// The header of a metadata block.
struct BlockHeader {
    /// Whether no other block follows.
    is_last: bool,
    block_type: u8,
    /// The size of the contents in bytes.
    len: u64,
}

impl BlockHeader {
    /// The size of the header in bytes.
    const LEN: u64 = 4;

    fn read(reader: &mut ByteReader<impl Read + Seek>) -> Result<Self, DecodeError> {
        let [first, len @ ..] = read_array::<4>(reader)?.ok_or(INCOMPLETE)?;
        Ok(Self {
            is_last: first & 0x80 != 0,
            block_type: first & 0x7F,
            len: len.iter().fold(0, |len, &byte| len << 8 | u64::from(byte)),
        })
    }
}

/// Reads the blocks of one type in a file whose metadata is valid.
///
/// Stops after the first one for which `parse` returns `false`.
fn read_blocks(
    reader: &mut ByteReader<impl Read + Seek>,
    block_type: u8,
    mut parse: impl FnMut(&[u8]) -> Result<bool, DecodeError>,
) -> Result<(), DecodeError> {
    reader.seek(0);
    let mut position = skip_id3_tag(reader)? + SIGNATURE.len() as u64;
    loop {
        reader.seek(position);
        let header = BlockHeader::read(reader)?;
        position += BlockHeader::LEN + header.len;
        if header.block_type == block_type {
            let len = header.len as usize;
            if !parse(reader.fill(len)?.get(..len).ok_or(INCOMPLETE)?)? {
                return Ok(());
            }
        }
        if header.is_last {
            return Ok(());
        }
    }
}

/// Reads the application blocks of a file whose metadata is valid.
pub(crate) fn read_application_blocks(
    reader: &mut ByteReader<impl Read + Seek>,
) -> Result<Vec<ApplicationBlock>, DecodeError> {
    let mut blocks = Vec::new();
    read_blocks(reader, APPLICATION, |contents| {
        let (id, data) = contents
            .split_first_chunk()
            .ok_or(DecodeError::InvalidData(
                "an application block has no identifier",
            ))?;
        blocks.push(ApplicationBlock {
            id: *id,
            data: data.to_vec(),
        });
        Ok(true)
    })?;
    Ok(blocks)
}

/// Reads the Vorbis comment of a file whose metadata is valid.
pub(crate) fn read_vorbis_comment(
    reader: &mut ByteReader<impl Read + Seek>,
) -> Result<Option<VorbisComment>, DecodeError> {
    let mut comment = None;
    read_blocks(reader, VORBIS_COMMENT, |contents| {
        comment = Some(VorbisComment::parse(contents)?);
        Ok(false)
    })?;
    Ok(comment)
}

/// Reads the cue sheets of a file whose metadata is valid.
pub(crate) fn read_cue_sheets(
    reader: &mut ByteReader<impl Read + Seek>,
) -> Result<Vec<CueSheet>, DecodeError> {
    let mut cue_sheets = Vec::new();
    read_blocks(reader, CUE_SHEET, |contents| {
        cue_sheets.push(CueSheet::parse(contents)?);
        Ok(true)
    })?;
    Ok(cue_sheets)
}

/// Reads the pictures of a file whose metadata is valid.
pub(crate) fn read_pictures(
    reader: &mut ByteReader<impl Read + Seek>,
) -> Result<Vec<Picture>, DecodeError> {
    let mut pictures = Vec::new();
    read_blocks(reader, PICTURE, |contents| {
        let picture = Picture::parse(contents, |uri| String::from_utf8_lossy(uri).into_owned());
        pictures.push(picture.ok_or(DecodeError::InvalidData("a picture is incomplete"))?);
        Ok(true)
    })?;
    Ok(pictures)
}

/// The type that no metadata block can have.
const FORBIDDEN_TYPE: u8 = 127;

/// The reason of the error for a file that ends within its metadata.
pub(crate) const NO_FRAME: &str = "the file ends before the first frame";

const INCOMPLETE: DecodeError = DecodeError::InvalidData(NO_FRAME);

/// Returns whether another file starts after the position of the reader.
///
/// There can be tags or padding before it, so all bytes are searched.
pub(crate) fn has_file_start(reader: &mut ByteReader<impl Read + Seek>) -> io::Result<bool> {
    // The signature, and the header of the stream information, which may be the last block.
    const STARTS: [[u8; 8]; 2] = [*b"fLaC\0\0\0\x22", *b"fLaC\x80\0\0\x22"];
    loop {
        let bytes = reader.fill(8)?;
        if bytes
            .windows(8)
            .any(|bytes| STARTS.iter().any(|start| start == bytes))
        {
            return Ok(true);
        }
        if bytes.len() < 8 {
            return Ok(false);
        }
        // A start can have up to 7 bytes at the end of the buffer.
        let len = bytes.len() - 7;
        reader.consume(len);
    }
}

/// Moves the reader to the end of an ID3v2 tag, and returns the position.
///
/// The tag is not part of the FLAC format, but some software adds one to the start of a file.
fn skip_id3_tag(reader: &mut ByteReader<impl Read + Seek>) -> io::Result<u64> {
    let mut position = 0;
    if let Some([b'I', b'D', b'3', _, _, _, size @ ..]) = read_array::<10>(reader)? {
        // The size has 7 bits per byte.
        position = 10
            + size
                .iter()
                .fold(0, |size, &byte| size << 7 | u64::from(byte & 0x7F));
    }
    reader.seek(position);
    Ok(position)
}

/// Reads the next `N` bytes, or returns `None` if the file ends before that.
fn read_array<const N: usize>(
    reader: &mut ByteReader<impl Read + Seek>,
) -> io::Result<Option<[u8; N]>> {
    let bytes = reader.fill(N)?.first_chunk().copied();
    if bytes.is_some() {
        reader.consume(N);
    }
    Ok(bytes)
}
