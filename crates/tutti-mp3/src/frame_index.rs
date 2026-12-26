//! The positions of the frames in a part of a file.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::encoder_tag::EncoderTag;
use crate::header::{HEADER_LEN, Header};
use crate::subbands::read_subbands;
use crate::tags::{Id3Positions, find_first_id3v2, find_tags, skip_after_audio, starts_with_tag};
use tutti_audio_file::ByteReader;
use tutti_audio_file::io::{self, Read, Seek};

/// The maximum size of a frame whose header does not state it.
const MAX_FREE_LEN: usize = 1 << 13;
/// The number of bytes in which to search for the first frame.
const MAX_SEARCH_LEN: u64 = 1 << 16;

/// The frames of a part of a file, which all have the same format.
#[derive(Debug)]
pub(crate) struct FrameIndex {
    /// The header of the first frame.
    pub(crate) header: Header,
    pub(crate) encoder_tag: EncoderTag,
    pub(crate) id3: Id3Positions,
    /// The positions of all frames with audio, and the end of the last one.
    offsets: Vec<u64>,
    /// The reason why the part ends after the last frame, if it is not complete.
    pub(crate) error: Option<IndexError>,
    next_part: Option<NextPart>,
    /// The tags at the end of the file.
    file_end: FileEnd,
}

/// The position of the next part.
#[derive(Clone, Copy, Debug)]
struct NextPart {
    /// The start of its tags.
    start: u64,
    /// The start of its first frame.
    first_frame: u64,
}

impl NextPart {
    /// Returns the position of a part that starts with a frame.
    fn without_tags(first_frame: u64) -> Self {
        Self {
            start: first_frame,
            first_frame,
        }
    }
}

/// The tags at the end of a file.
#[derive(Clone, Debug)]
struct FileEnd {
    /// The position of the first tag, or the end of the file.
    start: u64,
    id3: Id3Positions,
}

/// The reason why there are no more frames.
#[derive(Clone, Copy, Debug)]
pub(crate) enum IndexError {
    UnexpectedEnd,
    Invalid(&'static str),
}

/// An error returned when a file has no frames.
#[derive(Debug)]
pub(crate) enum StartError {
    Io(io::Error),
    NoFrames,
}

impl From<io::Error> for StartError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl FrameIndex {
    /// Finds all frames of the first part.
    pub(crate) fn new<R: Read + Seek>(reader: &mut ByteReader<R>) -> Result<Self, StartError> {
        let mut id3 = Id3Positions::default();
        let start = find_tags(reader, &mut id3)?;
        let file_end = FileEnd { start, id3 };
        let (tags_end, second_version) = find_first_id3v2(reader, 0, start)?;
        let start = find_start(reader, tags_end, start)?;
        Self::with_start(reader, start, second_version, file_end)
    }

    /// Finds all frames of the next part, or returns `None` if there is none.
    pub(crate) fn next_part<R: Read + Seek>(
        &self,
        reader: &mut ByteReader<R>,
    ) -> Result<Option<Self>, StartError> {
        let Some(NextPart { start, first_frame }) = self.next_part else {
            return Ok(None);
        };
        // There can be padding between the tags and the first frame.
        let (_, second_version) = find_first_id3v2(reader, start, first_frame)?;
        reader.seek(first_frame)?;
        let start = match Header::parse(reader.fill(HEADER_LEN)?) {
            // The position is known, so no other data has to be skipped.
            Some(header) if header.frame_len().is_some() => (first_frame, header, 0),
            _ => find_start(reader, first_frame, self.file_end.start)?,
        };
        Self::with_start(reader, start, second_version, self.file_end.clone()).map(Some)
    }

    /// Finds all frames of the part whose first frame has this position, header and size.
    fn with_start<R: Read + Seek>(
        reader: &mut ByteReader<R>,
        (start, header, free_len): (u64, Header, usize),
        second_version: Option<Range<u64>>,
        file_end: FileEnd,
    ) -> Result<Self, StartError> {
        let audio_end = file_end.start;
        let mut index = Self {
            header,
            encoder_tag: EncoderTag::default(),
            id3: Id3Positions {
                second_version: second_version.clone(),
                first_version: None,
            },
            offsets: vec![start],
            error: None,
            next_part: None,
            file_end,
        };
        let mut has_encoder_tag = false;
        let mut offset = start;
        while offset < audio_end {
            reader.seek(offset)?;
            let header = match Header::parse(reader.fill(HEADER_LEN)?) {
                Some(header) if header.is_compatible(&index.header) => header,
                Some(_) => {
                    index.check_next_part(reader, offset, offset)?;
                    break;
                }
                None => {
                    index.find_next_part(reader, offset)?;
                    break;
                }
            };
            let len = header.frame_len().unwrap_or(free_len + header.padding());
            let end = offset + len as u64;
            // The file can also have become smaller.
            let frame = reader.fill(len)?.get(..len);
            let Some(frame) = frame.filter(|_| end <= audio_end) else {
                index.error = Some(IndexError::UnexpectedEnd);
                break;
            };
            if len < header.data_start() {
                index.error = Some(IndexError::Invalid("a frame is too small"));
                break;
            }
            if let Some(tag) = EncoderTag::parse(frame, &header) {
                if has_encoder_tag || index.offsets.len() > 1 {
                    index.next_part = Some(NextPart::without_tags(offset));
                    break;
                }
                has_encoder_tag = true;
                index.encoder_tag = tag;
                index.offsets[0] = end;
            } else {
                index.offsets.push(end);
            }
            offset = end;
        }
        if index.len() == 0 && !has_encoder_tag {
            return Err(StartError::NoFrames);
        }
        if let Some(count) = index.encoder_tag.frame_count {
            let count = count as usize;
            if index.len() < count {
                index.error.get_or_insert(IndexError::UnexpectedEnd);
            } else if index.len() > count {
                index.offsets.truncate(count + 1);
                index.error = None;
                // The tags after the frames belong to another part.
                index.id3 = Id3Positions {
                    second_version,
                    first_version: None,
                };
                index.next_part = index.offsets.last().copied().map(NextPart::without_tags);
            }
        }
        // The tags at the end of the file belong to its last part.
        if index.next_part.is_none() {
            let id3 = &index.file_end.id3;
            index.id3.first_version = index.id3.first_version.or(id3.first_version);
            if index.id3.second_version.is_none() {
                index.id3.second_version.clone_from(&id3.second_version);
            }
        }
        Ok(index)
    }

    /// Finds what follows the last frame, which ends at `offset` where there is no other one.
    fn find_next_part<R: Read + Seek>(
        &mut self,
        reader: &mut ByteReader<R>,
        offset: u64,
    ) -> io::Result<()> {
        let audio_end = self.file_end.start;
        let after = skip_after_audio(reader, offset, audio_end)?;
        self.id3.first_version = after.id3v1;
        if self.id3.second_version.is_none() {
            self.id3.second_version = after.id3v2;
        }
        if after.end >= audio_end {
            return Ok(());
        }
        self.check_next_part(reader, after.next_part, after.end)
    }

    /// Checks whether a part starts at `start`, whose first frame is at `offset`.
    ///
    /// A damaged header can look like one of another format, but not at the right distance from the
    /// next one. Otherwise, the audio between them would be missing without an error.
    fn check_next_part<R: Read + Seek>(
        &mut self,
        reader: &mut ByteReader<R>,
        start: u64,
        offset: u64,
    ) -> io::Result<()> {
        let audio_end = self.file_end.start;
        reader.seek(offset)?;
        let bytes = reader.fill(HEADER_LEN)?;
        if audio_end - offset < HEADER_LEN as u64 || bytes.len() < HEADER_LEN {
            self.error = Some(IndexError::UnexpectedEnd);
            return Ok(());
        }
        if let Some(header) = Header::parse(bytes) {
            let len = header.frame_len().unwrap_or_default();
            if audio_end - offset < len as u64 {
                self.error = Some(IndexError::UnexpectedEnd);
                return Ok(());
            }
            match find_start(reader, offset, audio_end) {
                Ok((first, ..)) if first == offset => {
                    self.next_part = Some(NextPart {
                        start,
                        first_frame: offset,
                    });
                    return Ok(());
                }
                Err(StartError::Io(error)) => return Err(error),
                _ => {}
            }
        }
        self.error = Some(IndexError::Invalid("there is no frame after another one"));
        // The last frame can be incomplete, so that the next ones start within it.
        let start = self.offsets[self.len().saturating_sub(1)] + HEADER_LEN as u64;
        self.next_part = match find_start(reader, start, audio_end) {
            Ok((start, ..)) => Some(NextPart::without_tags(start)),
            Err(StartError::Io(error)) => return Err(error),
            Err(StartError::NoFrames) => None,
        };
        Ok(())
    }

    /// Returns whether another part follows.
    pub(crate) fn has_next_part(&self) -> bool {
        self.next_part.is_some()
    }

    /// Returns the number of frames.
    pub(crate) fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    /// Returns whether there are all frames until the end that the encoder intended.
    pub(crate) fn has_last_frame(&self) -> bool {
        let count = self.encoder_tag.frame_count;
        self.error.is_none() || count.is_some_and(|count| count as usize == self.len())
    }

    /// Returns the range of a frame in bytes.
    pub(crate) fn range(&self, frame: usize) -> Range<u64> {
        self.offsets[frame]..self.offsets[frame + 1]
    }
}

/// Returns the position and the header of the first frame, and the size without padding of the
/// frames if their headers do not state it.
///
/// A file that was cut from a longer one can start with the rest of a frame.
fn find_start<R: Read + Seek>(
    reader: &mut ByteReader<R>,
    tags_end: u64,
    end: u64,
) -> Result<(u64, Header, usize), StartError> {
    // The frame at the start, if no other one follows it.
    let mut single_frame = None;
    for offset in tags_end..end.min(tags_end + MAX_SEARCH_LEN) {
        reader.seek(offset)?;
        let Some(header) = Header::parse(reader.fill(HEADER_LEN)?) else {
            continue;
        };
        let rest_len = usize::try_from(end - offset).unwrap_or(usize::MAX);
        let bytes = reader.fill(2 * MAX_FREE_LEN + HEADER_LEN)?;
        let bytes = &bytes[..bytes.len().min(rest_len)];
        let can_be_single = offset == tags_end && !is_text(bytes, &header);
        // Other data can contain the bytes of a header, but not of two at the right distance.
        let next_header = |offset: usize| {
            Header::parse(bytes.get(offset..)?).filter(|next| next.is_compatible(&header))
        };
        if let Some(len) = header.frame_len() {
            if len < header.data_start() || len > rest_len {
                continue;
            }
            if len == rest_len || next_header(len).is_some() {
                return Ok((offset, header, 0));
            }
            if can_be_single {
                // The first part can have only one frame.
                if bytes
                    .get(len..)
                    .is_some_and(|next| Header::parse(next).is_some() || starts_with_tag(next))
                {
                    return Ok((offset, header, 0));
                }
                let frame = &bytes[..bytes.len().min(len)];
                if EncoderTag::parse(frame, &header).is_some() {
                    return Ok((offset, header, 0));
                }
                single_frame = Some((offset, header, 0));
            }
            continue;
        }
        // The rest of a frame at the start is smaller than a frame.
        if offset - tags_end > MAX_FREE_LEN as u64 {
            continue;
        }
        // All frames have the same size, so it is the distance to the next header.
        let len = (header.data_start()..MAX_FREE_LEN).find(|&len| {
            next_header(len).is_some_and(|next| {
                let third = 2 * len - header.padding() + next.padding();
                third == rest_len || next_header(third).is_some()
            })
        });
        if let Some(len) = len {
            return Ok((offset, header, len - header.padding()));
        }
        if can_be_single {
            // There can be only one or two frames.
            let mut lens = header.data_start()..MAX_FREE_LEN;
            let rest_len = Some(rest_len).filter(|len| lens.contains(len));
            let len = lens.find(|&len| next_header(len).is_some()).or(rest_len);
            single_frame = len.map(|len| (offset, header, len - header.padding()));
        }
    }
    single_frame.ok_or(StartError::NoFrames)
}

/// Returns whether `bytes` are probably a text in UTF-16, whose byte order mark is also the start
/// of a header of Layer I. Such a frame has a checksum.
fn is_text(bytes: &[u8], header: &Header) -> bool {
    if !bytes.starts_with(b"\xFF\xFE") {
        return false;
    }
    let mut parts = Default::default();
    bytes.len() < header.data_start() || read_subbands(bytes, header, &mut parts).is_err()
}
