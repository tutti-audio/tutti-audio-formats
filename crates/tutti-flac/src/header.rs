//! Encoding of the metadata before the first frame of a FLAC file.

use crate::channel_layout::ChannelLayout;
use crate::frame_encoder::BLOCK_SIZE;

/// The bytes that every FLAC file starts with.
pub(crate) const SIGNATURE: &[u8; 4] = b"fLaC";
/// The metadata block type of the stream information.
pub(crate) const STREAM_INFO: u8 = 0;
/// The metadata block type of a Vorbis comment.
pub(crate) const VORBIS_COMMENT: u8 = 4;
/// The size of the stream information in bytes.
pub(crate) const STREAM_INFO_LEN: u8 = 34;
/// The name of the Vorbis comment field that stores the speaker mask.
pub(crate) const SPEAKER_MASK_FIELD: &str = "WAVEFORMATEXTENSIBLE_CHANNEL_MASK";
/// The name of the software that encoded the file, which a Vorbis comment requires.
const VENDOR: &str = concat!("tutti-flac ", env!("CARGO_PKG_VERSION"));

/// The encoded header of a FLAC file, which contains every byte before the first frame.
///
/// The header stores the length and the checksum of the samples, which are not known until the
/// end. Its length does not change, so the final header can overwrite the initial one at the start
/// of the file.
///
/// This struct is created by [`Encoder::header`](crate::Encoder::header) and
/// [`Encoder::finish`](crate::Encoder::finish).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderBytes(Vec<u8>);

impl HeaderBytes {
    /// Returns the header as a byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for HeaderBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

/// The properties of a file that do not change while encoding.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Format {
    /// The sample rate in hertz, less than 2^20.
    pub(crate) sample_rate: u32,
    /// The number of channels, from 1 to 8.
    pub(crate) channel_count: u8,
    pub(crate) bits_per_sample: u8,
    pub(crate) channel_layout: ChannelLayout,
}

/// The properties of the encoded samples. The default value means that they are unknown.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Totals {
    /// The size in bytes of the smallest encoded frame.
    pub(crate) min_frame_len: u32,
    /// The size in bytes of the largest encoded frame.
    pub(crate) max_frame_len: u32,
    /// The number of samples in each channel, less than 2^36.
    pub(crate) samples: u64,
    /// The MD5 checksum of the samples.
    pub(crate) checksum: [u8; 16],
}

/// Encodes a header (RFC 9639, section 8).
pub(crate) fn encode(format: Format, totals: Totals) -> HeaderBytes {
    let vorbis_comment = match format.channel_layout {
        ChannelLayout::Default => None,
        ChannelLayout::SpeakerMask(mask) => Some(vorbis_comment(mask)),
    };

    let mut header = SIGNATURE.to_vec();
    let is_last = if vorbis_comment.is_none() { 0x80 } else { 0 };
    header.extend_from_slice(&[is_last | STREAM_INFO, 0, 0, STREAM_INFO_LEN]);
    // Every block has the same size, except for the last, which is not taken into account.
    header.extend_from_slice(&(BLOCK_SIZE as u16).to_be_bytes());
    header.extend_from_slice(&(BLOCK_SIZE as u16).to_be_bytes());
    header.extend_from_slice(&totals.min_frame_len.to_be_bytes()[1..]);
    header.extend_from_slice(&totals.max_frame_len.to_be_bytes()[1..]);
    let packed = u64::from(format.sample_rate) << 44
        | u64::from(format.channel_count - 1) << 41
        | u64::from(format.bits_per_sample - 1) << 36
        | totals.samples;
    header.extend_from_slice(&packed.to_be_bytes());
    header.extend_from_slice(&totals.checksum);

    if let Some(contents) = vorbis_comment {
        header.push(0x80 | VORBIS_COMMENT);
        header.extend_from_slice(&(contents.len() as u32).to_be_bytes()[1..]);
        header.extend_from_slice(&contents);
    }
    HeaderBytes(header)
}

/// Returns a Vorbis comment that contains a speaker mask. Its integers are little-endian.
fn vorbis_comment(speaker_mask: u32) -> Vec<u8> {
    let field = format!("{SPEAKER_MASK_FIELD}=0x{speaker_mask:X}");
    let mut contents = Vec::new();
    contents.extend_from_slice(&(VENDOR.len() as u32).to_le_bytes());
    contents.extend_from_slice(VENDOR.as_bytes());
    contents.extend_from_slice(&1u32.to_le_bytes()); // The number of fields.
    contents.extend_from_slice(&(field.len() as u32).to_le_bytes());
    contents.extend_from_slice(field.as_bytes());
    contents
}
