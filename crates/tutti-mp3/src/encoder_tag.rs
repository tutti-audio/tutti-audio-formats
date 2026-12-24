//! The frame that some encoders add at the start of a file to describe it.
//!
//! It is not a part of the MPEG standard. The names of the tags are those of the encoders `Xing`,
//! whose tag was extended by LAME, and `VBRI` by Fraunhofer.

use crate::header::{HEADER_LEN, Header, Layer};

/// The number of samples that a decoder adds at the start.
const DECODER_DELAY: u32 = 529;

/// The contents of the first frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EncoderTag {
    /// The number of frames that follow.
    pub(crate) frame_count: Option<u32>,
    /// The number of samples to remove at the start.
    pub(crate) start_padding: u32,
    /// The number of samples to remove at the end.
    pub(crate) end_padding: u32,
}

impl EncoderTag {
    /// Reads the tag in a frame, or returns `None` if the frame contains audio.
    pub(crate) fn parse(frame: &[u8], header: &Header) -> Option<Self> {
        if header.layer != Layer::Third {
            return None;
        }
        // The position of this tag does not depend on the header.
        if let Some(tag) = frame.get(HEADER_LEN + 32..)
            && tag.starts_with(b"VBRI")
        {
            // Its fields are not documented, such as whether it counts this frame.
            return Some(Self::default());
        }
        let tag = [HEADER_LEN + header.side_info_len(), header.data_start()]
            .into_iter()
            .filter_map(|start| frame.get(start..))
            .find(|tag| tag.starts_with(b"Xing") || tag.starts_with(b"Info"))?;
        let flags = read_number(tag, 4)?;
        let mut start = 8;
        let mut field = |bit: u32, len: usize| {
            let field_start = start;
            (flags & bit != 0).then(|| {
                start += len;
                field_start
            })
        };
        // An encoder that cannot change the start of a file leaves the number at zero.
        let frame_count = field(1, 4)
            .and_then(|start| read_number(tag, start))
            .filter(|&count| count > 0);
        field(2, 4); // The size of the file.
        field(4, 100); // The positions for seeking, which are not exact.
        field(8, 4); // The quality.
        let mut encoder_tag = Self {
            frame_count,
            ..Self::default()
        };
        // The extension starts with the name of the encoder.
        if let Some(extension) = tag.get(start..)
            && extension.first().is_some_and(|&byte| byte != 0)
            && let Some(paddings) = read_number(extension, 21)
        {
            let (start, end) = (paddings >> 20, paddings >> 8 & 0xFFF);
            encoder_tag.start_padding = start + DECODER_DELAY;
            encoder_tag.end_padding = end.saturating_sub(DECODER_DELAY);
        }
        Some(encoder_tag)
    }
}

fn read_number(bytes: &[u8], start: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(start..)?.first_chunk()?))
}
