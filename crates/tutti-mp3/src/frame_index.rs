//! The positions of the frames in a file.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::byte_reader::ByteReader;
use crate::encoder_tag::EncoderTag;
use crate::header::{HEADER_LEN, Header, HeaderError};
use crate::io::{self, Read, Seek};
use crate::tags::{Id3Positions, find_first_id3v2, find_tags, skip_tags};

/// The maximum size of a frame whose header does not state it.
const MAX_FREE_LEN: usize = 1 << 13;
/// The number of bytes in which to search for the first frame.
const MAX_SEARCH_LEN: u64 = 1 << 16;

const SEVERAL_PARTS: &str = "the file has more than one part";

/// The frames of a file.
#[derive(Debug)]
pub(crate) struct FrameIndex {
    /// The header of the first frame.
    pub(crate) header: Header,
    pub(crate) encoder_tag: EncoderTag,
    pub(crate) id3: Id3Positions,
    /// The positions of all frames with audio, and the end of the last one.
    offsets: Vec<u64>,
    /// The reason why the file ends after the last frame, if it is not complete.
    pub(crate) error: Option<IndexError>,
}

/// The reason why there are no more frames.
#[derive(Clone, Copy, Debug)]
pub(crate) enum IndexError {
    UnexpectedEnd,
    Unsupported(&'static str),
    Invalid(&'static str),
}

/// An error returned when a file has no frames.
#[derive(Debug)]
pub(crate) enum StartError {
    Io(io::Error),
    NoFrames,
    OtherLayer,
}

impl From<io::Error> for StartError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl FrameIndex {
    /// Finds all frames.
    pub(crate) fn new<R: Read + Seek>(reader: &mut ByteReader<R>) -> Result<Self, StartError> {
        let mut id3 = Id3Positions::default();
        let end = find_tags(reader, &mut id3)?;
        let (tags_end, first) = find_first_id3v2(reader, 0, end)?;
        if first.is_some() {
            id3.second_version = first;
        }
        let (start, header, free_len) = find_start(reader, tags_end, end)?;
        let audio_end = end;
        let mut index = Self {
            header,
            encoder_tag: EncoderTag::default(),
            id3,
            offsets: vec![start],
            error: None,
        };
        let mut has_encoder_tag = false;
        let mut offset = start;
        while offset < audio_end {
            reader.seek(offset)?;
            let header = match Header::parse(reader.fill(HEADER_LEN)?) {
                Ok(header) if header.is_compatible(&index.header) => header,
                Ok(_) => {
                    index.error = Some(IndexError::Unsupported(
                        "the sample rate, the channel count or the version changes",
                    ));
                    break;
                }
                Err(_) => {
                    index.error = find_end_error(reader, offset, audio_end)?;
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
                    index.error = Some(IndexError::Unsupported(SEVERAL_PARTS));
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
                index.error = Some(IndexError::Unsupported(SEVERAL_PARTS));
            }
        }
        Ok(index)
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

/// Returns the reason why there is no frame at `offset`, or `None` if it is the end of the audio.
fn find_end_error<R: Read + Seek>(
    reader: &mut ByteReader<R>,
    offset: u64,
    end: u64,
) -> io::Result<Option<IndexError>> {
    let mut offset = skip_tags(reader, offset, end)?;
    // Zeros are used as padding.
    while offset < end {
        reader.seek(offset)?;
        let bytes = reader.fill(1)?;
        if bytes.is_empty() {
            // The file became smaller.
            return Ok(Some(IndexError::UnexpectedEnd));
        }
        if let Some(index) = bytes.iter().position(|&byte| byte != 0) {
            offset += index as u64;
            break;
        }
        offset += bytes.len() as u64;
    }
    let offset = skip_tags(reader, offset, end)?;
    if offset >= end {
        return Ok(None);
    }
    reader.seek(offset)?;
    let bytes = reader.fill(HEADER_LEN)?;
    Ok(Some(
        if end - offset < HEADER_LEN as u64 || bytes.len() < HEADER_LEN {
            IndexError::UnexpectedEnd
        } else if Header::parse(bytes).is_ok() {
            IndexError::Unsupported(SEVERAL_PARTS)
        } else {
            IndexError::Invalid("there is no frame after another one")
        },
    ))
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
    let mut error = StartError::NoFrames;
    // The frame at the start, if no other one follows it.
    let mut single_frame = None;
    for offset in tags_end..end.min(tags_end + MAX_SEARCH_LEN) {
        reader.seek(offset)?;
        let header = match Header::parse(reader.fill(HEADER_LEN)?) {
            Ok(header) => header,
            Err(HeaderError::OtherLayer) if offset == tags_end => {
                error = StartError::OtherLayer;
                continue;
            }
            Err(_) => continue,
        };
        let rest_len = usize::try_from(end - offset).unwrap_or(usize::MAX);
        let bytes = reader.fill(2 * MAX_FREE_LEN + HEADER_LEN)?;
        let bytes = &bytes[..bytes.len().min(rest_len)];
        // Other data can contain the bytes of a header, but not of two at the right distance.
        let next_header = |offset: usize| {
            Header::parse(bytes.get(offset..)?)
                .ok()
                .filter(|next| next.is_compatible(&header))
        };
        if let Some(len) = header.frame_len() {
            if len == rest_len || next_header(len).is_some() {
                return Ok((offset, header, 0));
            }
            if offset == tags_end {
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
        if offset == tags_end {
            // There can be only one or two frames.
            let mut lens = header.data_start()..MAX_FREE_LEN;
            let rest_len = Some(rest_len).filter(|len| lens.contains(len));
            let len = lens.find(|&len| next_header(len).is_some()).or(rest_len);
            single_frame = len.map(|len| (offset, header, len - header.padding()));
        }
    }
    single_frame.ok_or(error)
}
