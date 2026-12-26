//! The cue sheets in a FLAC file (RFC 9639, section 8.7).

use alloc::string::String;
use alloc::vec::Vec;

use tutti_units::Frame;

use crate::{DecodeError, MetadataError};

/// The size of the catalog number in bytes.
const CATALOG_NUMBER_LEN: usize = 128;
/// The number of digits in the catalog number of a CD.
const CD_CATALOG_NUMBER_LEN: usize = 13;
/// The number of characters in an ISRC.
const ISRC_LEN: usize = 12;
/// The number of reserved bytes after the flags of a cue sheet.
const RESERVED_LEN: usize = 258;
/// The number of reserved bytes after the flags of a track.
const RESERVED_TRACK_LEN: usize = 13;
/// The number of frames in a sector of a CD, at 44.1 kHz.
const FRAMES_PER_SECTOR: u64 = 588;
/// The minimum lead-in of a CD, which is two seconds.
const MIN_CD_LEAD_IN: u64 = 2 * 44_100;
/// The maximum number of index points in a track of a CD.
const MAX_CD_INDEX_POINTS: usize = 100;
/// The track number of the lead-out of a CD.
const CD_LEAD_OUT_NUMBER: u8 = 170;
/// The track number of the lead-out in other cue sheets.
const LEAD_OUT_NUMBER: u8 = 255;

/// The tracks of a CD that are stored in one FLAC file, or other positions of interest.
///
/// [`Decoder::cue_sheets`](crate::Decoder::cue_sheets) returns those of a file, and
/// [`EncoderOptions::cue_sheet`](crate::EncoderOptions::cue_sheet) stores them in a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct CueSheet {
    /// The media catalog number, or an empty string if there is none.
    ///
    /// It has up to 128 characters of printable ASCII. That of a CD has 13 digits.
    pub catalog_number: String,
    /// The number of frames on the CD before the first index point of the first track.
    ///
    /// These frames are usually not in the file. The number has no meaning if the audio is not from
    /// a CD, and should then be zero.
    pub lead_in_frames: u64,
    /// Whether the cue sheet describes an audio CD.
    pub is_cd: bool,
    /// The tracks, without the lead-out.
    pub tracks: Vec<CueTrack>,
    /// The position of the lead-out, which is the end of the last track.
    pub lead_out: Frame,
}

/// A track of a [`CueSheet`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct CueTrack {
    /// The number of the track, from 1 to 99 for a CD, and from 1 to 254 otherwise.
    pub number: u8,
    /// The position in the file to which the index points are relative.
    ///
    /// This should be the position of the first index point, whose offset is then zero. In the
    /// table of contents of a CD, the track starts at the index point with number 1 instead.
    pub position: Frame,
    /// The International Standard Recording Code, or an empty string if there is none.
    ///
    /// It has 12 letters and digits.
    pub isrc: String,
    /// Whether the track has audio, and not other data.
    pub is_audio: bool,
    /// Whether the high frequencies of the track were raised (*pre-emphasis*), and must be lowered
    /// for playback.
    ///
    /// [`Decoder::decode`](crate::Decoder::decode) does not do this.
    pub has_pre_emphasis: bool,
    /// The positions of interest in the track. There is at least one.
    pub index_points: Vec<IndexPoint>,
}

/// A position in a [`CueTrack`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct IndexPoint {
    /// The number of the index point. The first one in a track is 0 or 1, and each of the others is
    /// one higher than the one before.
    ///
    /// On a CD, 0 is the gap before the track, and 1 is the start of the track.
    pub number: u8,
    /// The number of frames after the [`position`](CueTrack::position) of the track.
    pub offset: u64,
}

impl CueTrack {
    /// Creates an audio track with one index point, which has the number 1 and is at `position`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_flac::CueTrack;
    /// use tutti_units::Frame;
    ///
    /// // The second track starts 3 seconds into a 48 kHz file.
    /// let track = CueTrack::new(2, Frame::new(3 * 48_000));
    /// assert!(track.is_audio);
    /// assert_eq!(track.index_points[0].offset, 0);
    /// ```
    #[must_use]
    pub fn new(number: u8, position: Frame) -> Self {
        Self {
            number,
            position,
            isrc: String::new(),
            is_audio: true,
            has_pre_emphasis: false,
            index_points: [IndexPoint {
                number: 1,
                offset: 0,
            }]
            .into(),
        }
    }

    /// Parses a track.
    fn parse(block: &mut &[u8]) -> Option<Self> {
        let position = Frame::new(read_u64(block)?);
        let number = *block.split_off_first()?;
        let isrc = read_text(block, ISRC_LEN)?;
        let flags = *block.split_off_first()?;
        block.split_off(..RESERVED_TRACK_LEN)?;
        let index_point_count = *block.split_off_first()?;
        let index_points = (0..index_point_count).map(|_| {
            let offset = read_u64(block)?;
            let number = *block.split_off(..4)?.first()?;
            Some(IndexPoint { number, offset })
        });
        Some(Self {
            index_points: index_points.collect::<Option<_>>()?,
            number,
            position,
            isrc,
            is_audio: flags & 0x80 == 0,
            has_pre_emphasis: flags & 0x40 != 0,
        })
    }

    /// Returns the reason why the track is not valid, or `None` if it is.
    fn find_error(&self, is_cd: bool) -> Option<&'static str> {
        let max_number = if is_cd { 99 } else { LEAD_OUT_NUMBER - 1 };
        let max_index_points = if is_cd {
            MAX_CD_INDEX_POINTS
        } else {
            usize::from(u8::MAX)
        };
        let has_valid_isrc = self.isrc.is_empty()
            || self.isrc.len() == ISRC_LEN
                && self.isrc.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let has_successive_numbers = self
            .index_points
            .windows(2)
            .all(|points| points[0].number.checked_add(1) == Some(points[1].number));
        if !(1..=max_number).contains(&self.number) {
            Some("a track number is out of range")
        } else if !has_valid_isrc {
            Some("an ISRC does not have 12 letters and digits")
        } else if self
            .index_points
            .first()
            .is_none_or(|first| first.number > 1)
        {
            Some("a track has no index point with the number 0 or 1")
        } else if self.index_points.len() > max_index_points {
            Some("a track has too many index points")
        } else if !has_successive_numbers {
            Some("the numbers of the index points are not successive")
        } else {
            None
        }
    }
}

impl CueSheet {
    /// Creates a cue sheet for audio that is not from a CD, without a catalog number.
    ///
    /// `lead_out` is where the last track ends.
    ///
    /// See [`EncoderOptions::cue_sheet`](crate::EncoderOptions::cue_sheet) for an example.
    #[must_use]
    pub fn new(tracks: impl Into<Vec<CueTrack>>, lead_out: Frame) -> Self {
        Self {
            catalog_number: String::new(),
            lead_in_frames: 0,
            is_cd: false,
            tracks: tracks.into(),
            lead_out,
        }
    }

    /// Parses the contents of a metadata block.
    pub(crate) fn parse(mut block: &[u8]) -> Result<Self, DecodeError> {
        Self::parse_complete(&mut block)
            .ok_or(DecodeError::InvalidData("a cue sheet is incomplete"))?
            .ok_or(DecodeError::InvalidData("a cue sheet has no lead-out"))
    }

    /// Returns `None` if the block is incomplete, or `Some(None)` if it has no lead-out.
    fn parse_complete(block: &mut &[u8]) -> Option<Option<Self>> {
        let catalog_number = read_text(block, CATALOG_NUMBER_LEN)?;
        let lead_in_frames = read_u64(block)?;
        let flags = *block.split_off_first()?;
        block.split_off(..RESERVED_LEN)?;
        let track_count = *block.split_off_first()?;
        let tracks = (0..track_count).map(|_| CueTrack::parse(block));
        let mut tracks: Vec<_> = tracks.collect::<Option<_>>()?;
        // The lead-out is always the last track.
        Some(tracks.pop().map(|lead_out| Self {
            catalog_number,
            lead_in_frames,
            is_cd: flags & 0x80 != 0,
            tracks,
            lead_out: lead_out.position,
        }))
    }

    /// Encodes the contents of a metadata block.
    pub(crate) fn encode(&self) -> Result<Vec<u8>, MetadataError> {
        if let Some(reason) = self.find_error() {
            return Err(MetadataError::InvalidCueSheet(reason));
        }
        let mut encoded = Vec::new();
        push_text(&mut encoded, &self.catalog_number, CATALOG_NUMBER_LEN);
        encoded.extend_from_slice(&self.lead_in_frames.to_be_bytes());
        encoded.push(u8::from(self.is_cd) << 7);
        encoded.extend_from_slice(&[0; RESERVED_LEN]);
        // The numbers of the tracks are different, so there are at most 254.
        encoded.push(self.tracks.len() as u8 + 1);
        for track in &self.tracks {
            encoded.extend_from_slice(&track.position.get().to_be_bytes());
            encoded.push(track.number);
            push_text(&mut encoded, &track.isrc, ISRC_LEN);
            encoded.push(u8::from(!track.is_audio) << 7 | u8::from(track.has_pre_emphasis) << 6);
            encoded.extend_from_slice(&[0; RESERVED_TRACK_LEN]);
            encoded.push(track.index_points.len() as u8);
            for point in &track.index_points {
                encoded.extend_from_slice(&point.offset.to_be_bytes());
                encoded.extend_from_slice(&[point.number, 0, 0, 0]);
            }
        }
        encoded.extend_from_slice(&self.lead_out.get().to_be_bytes());
        encoded.push(if self.is_cd {
            CD_LEAD_OUT_NUMBER
        } else {
            LEAD_OUT_NUMBER
        });
        // The ISRC, the flags, the reserved bytes and the number of index points.
        encoded.extend_from_slice(&[0; ISRC_LEN + 1 + RESERVED_TRACK_LEN + 1]);
        Ok(encoded)
    }

    /// Returns the reason why the cue sheet is not valid, or `None` if it is.
    fn find_error(&self) -> Option<&'static str> {
        let catalog_number = self.catalog_number.as_bytes();
        if catalog_number.len() > CATALOG_NUMBER_LEN
            || !catalog_number
                .iter()
                .all(|byte| matches!(byte, b' '..=b'~'))
        {
            return Some(
                "the catalog number does not have up to 128 characters of printable ASCII",
            );
        }
        if self.is_cd
            && let Some(reason) = self.find_cd_error()
        {
            return Some(reason);
        }
        let mut is_used = [false; 256];
        for track in &self.tracks {
            if let Some(reason) = track.find_error(self.is_cd) {
                return Some(reason);
            }
            if core::mem::replace(&mut is_used[usize::from(track.number)], true) {
                return Some("two tracks have the same number");
            }
        }
        None
    }

    /// Returns the reason why the cue sheet is not valid for a CD, or `None` if it is.
    fn find_cd_error(&self) -> Option<&'static str> {
        let catalog_number = self.catalog_number.as_bytes();
        let mut positions = self.tracks.iter().flat_map(|track| {
            let offsets = track.index_points.iter().map(|point| point.offset);
            offsets.chain([track.position.get()])
        });
        if !catalog_number.is_empty()
            && !(catalog_number.len() == CD_CATALOG_NUMBER_LEN
                && catalog_number.iter().all(u8::is_ascii_digit))
        {
            Some("the catalog number of a CD does not have 13 digits")
        } else if self.lead_in_frames < MIN_CD_LEAD_IN {
            Some("the lead-in of a CD is shorter than two seconds")
        } else if !self.lead_out.get().is_multiple_of(FRAMES_PER_SECTOR)
            || !positions.all(|position| position.is_multiple_of(FRAMES_PER_SECTOR))
        {
            Some("a position on a CD is not a multiple of 588 frames")
        } else {
            None
        }
    }
}

/// Reads a text of `len` bytes, which includes the zeros after it.
fn read_text(bytes: &mut &[u8], len: usize) -> Option<String> {
    let text = String::from_utf8_lossy(bytes.split_off(..len)?);
    Some(text.trim_end_matches('\0').into())
}

fn read_u64(bytes: &mut &[u8]) -> Option<u64> {
    let (value, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(u64::from_be_bytes(*value))
}

/// Appends a text that has at most `len` bytes, and zeros after it.
fn push_text(encoded: &mut Vec<u8>, text: &str, len: usize) {
    let end = encoded.len() + len;
    encoded.extend_from_slice(text.as_bytes());
    encoded.resize(end, 0);
}
