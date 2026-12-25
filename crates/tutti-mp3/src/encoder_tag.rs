//! The frame that some encoders add at the start of a file to describe it.
//!
//! It is not a part of the MPEG standard. The names of the tags are those of the encoders `Xing`,
//! whose tag was extended by LAME, and `VBRI` by Fraunhofer.

use alloc::vec::Vec;

use crate::header::{HEADER_LEN, Header, Layer};

/// The number of samples that a decoder adds at the start.
pub(crate) const DECODER_DELAY: u32 = 529;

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

/// The size of the tag that is written.
pub(crate) const TAG_LEN: usize = 156;

/// The properties of a file that its first frame states.
#[derive(Clone, Debug)]
pub(crate) struct FileSummary {
    pub(crate) has_constant_bit_rate: bool,
    /// The bit rate, or the lowest one, in kilobits per second.
    pub(crate) bit_rate: u32,
    /// The number of frames that follow.
    pub(crate) frame_count: u32,
    /// The size of these frames in bytes.
    pub(crate) data_len: u64,
    /// The checksum of these frames.
    pub(crate) checksum: u16,
    /// The position of each percent of the duration, in 256ths of the file.
    pub(crate) positions: [u8; 100],
    /// The quality from 0 to 100.
    pub(crate) quality_percent: u32,
    /// The highest frequency in hertz.
    pub(crate) bandwidth: u32,
    /// The number of samples that the encoder added at the start.
    pub(crate) start_padding: u32,
    /// The number of samples after the end of the audio.
    pub(crate) end_padding: u32,
}

impl FileSummary {
    /// Encodes the first frame, which contains no audio.
    pub(crate) fn encode(&self, header_bytes: [u8; HEADER_LEN], header: &Header) -> Vec<u8> {
        let mut frame = header_bytes.to_vec();
        let len = header.frame_len().unwrap_or_default();
        frame.resize(header.data_start(), 0);
        frame.extend_from_slice(if self.has_constant_bit_rate {
            b"Info"
        } else {
            b"Xing"
        });
        // The number of frames, the size, the positions and the quality follow.
        frame.extend_from_slice(&0xF_u32.to_be_bytes());
        frame.extend_from_slice(&self.frame_count.to_be_bytes());
        // Zero stands for an unknown size, if it is too large.
        let total_len = u32::try_from(self.data_len + len as u64).unwrap_or(0);
        frame.extend_from_slice(&total_len.to_be_bytes());
        frame.extend_from_slice(&self.positions);
        frame.extend_from_slice(&self.quality_percent.to_be_bytes());
        // The extension of LAME starts with the name of the encoder.
        frame.extend_from_slice(b"tutti-mp3");
        frame.push(if self.has_constant_bit_rate { 1 } else { 3 });
        frame.push((self.bandwidth / 100).min(255) as u8);
        // The peak and the loudness are not known.
        frame.extend_from_slice(&[0; 9]);
        frame.push(self.bit_rate.min(255) as u8);
        let paddings = self.start_padding << 12 | self.end_padding;
        frame.extend_from_slice(&paddings.to_be_bytes()[1..]);
        frame.extend_from_slice(&[0; 4]);
        frame.extend_from_slice(&total_len.to_be_bytes());
        frame.extend_from_slice(&self.checksum.to_be_bytes());
        let checksum = file_checksum(0, &frame);
        frame.extend_from_slice(&checksum.to_be_bytes());
        debug_assert_eq!(frame.len(), header.data_start() + TAG_LEN);
        frame.resize(len, 0);
        frame
    }
}

/// Adds bytes to the checksum of a file, which starts at 0.
pub(crate) fn file_checksum(checksum: u16, bytes: &[u8]) -> u16 {
    bytes.iter().fold(checksum, |checksum, &byte| {
        (0..8).fold(checksum ^ u16::from(byte), |checksum, _| {
            checksum >> 1 ^ if checksum & 1 == 1 { 0xA001 } else { 0 }
        })
    })
}
