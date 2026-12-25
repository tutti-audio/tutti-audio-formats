//! Tags, which contain descriptions of the audio before or after the frames.

use core::ops::Range;

use crate::id3v1::ID3V1_LEN;
use crate::id3v2::synchsafe;
use tutti_audio_file::ByteReader;
use tutti_audio_file::io::{self, Read, Seek};

/// The size of the header and of the footer of an ID3v2 tag.
pub(crate) const ID3V2_HEADER_LEN: usize = 10;
/// The flag of an ID3v2 tag with a footer.
const ID3V2_FOOTER_FLAG: u8 = 0x10;
/// The size of a tag that extends the ID3v1 tag after it.
const ID3V1_EXTENSION_LEN: usize = 227;
/// The size of the header and of the footer of an APE tag.
const APE_HEADER_LEN: usize = 32;
const APE_NAME: &[u8] = b"APETAGEX";
const LYRICS_NAME: &[u8] = b"LYRICSBEGIN";
/// The size of the end of a Lyrics3v2 tag: the size of the rest in 6 digits, and `LYRICS200`.
const LYRICS_END_LEN: usize = 15;
/// The maximum size of a Lyrics3v1 tag.
const MAX_LYRICS_LEN: usize = 5120;

/// Returns whether `bytes` are the start of a tag that can follow a frame.
pub(crate) fn starts_with_tag(bytes: &[u8]) -> bool {
    let names = [b"ID3", b"TAG", APE_NAME, LYRICS_NAME];
    names.iter().any(|name| bytes.starts_with(name))
}

/// What follows the last frame of a part.
pub(crate) struct AfterAudio {
    /// The position of the first byte that is not in a tag or padding.
    pub(crate) end: u64,
    /// The start of the ID3v1 tag, which belongs to the part.
    pub(crate) id3v1: Option<u64>,
    /// The first ID3v2 tag with a footer, which only tags after the audio have.
    pub(crate) id3v2: Option<Range<u64>>,
    /// The start of the first ID3v2 tag before the next part, or `end`.
    pub(crate) next_part: u64,
}

/// Skips the tags and the zeros used as padding at `offset`, before `end`.
pub(crate) fn skip_after_audio<R: Read + Seek>(
    reader: &mut ByteReader<R>,
    mut offset: u64,
    end: u64,
) -> io::Result<AfterAudio> {
    let mut id3v1 = None;
    let mut id3v2 = None;
    let mut next_part = None;
    while offset < end {
        if let Some(tag) = FirstTag::find(reader, offset, end)? {
            if tag.is_id3v2 {
                if tag.has_footer && next_part.is_none() {
                    id3v2.get_or_insert(offset..tag.end);
                } else {
                    next_part.get_or_insert(offset);
                }
            }
            offset = tag.end;
            continue;
        }
        reader.seek(offset)?;
        let bytes = reader.fill(ID3V1_EXTENSION_LEN)?;
        let len = if bytes.starts_with(b"TAG+") && bytes.len() >= ID3V1_EXTENSION_LEN {
            ID3V1_EXTENSION_LEN
        } else if bytes.starts_with(b"TAG") && bytes.len() >= ID3V1_LEN {
            id3v1.get_or_insert(offset);
            ID3V1_LEN
        } else {
            bytes.iter().take_while(|&&byte| byte == 0).count()
        };
        if len == 0 {
            break;
        }
        offset = end.min(offset + len as u64);
    }
    Ok(AfterAudio {
        end: offset,
        id3v1,
        id3v2,
        next_part: next_part.unwrap_or(offset),
    })
}

/// Returns the position after the tags at `offset`, and the first ID3v2 tag of them.
pub(crate) fn find_first_id3v2<R: Read + Seek>(
    reader: &mut ByteReader<R>,
    mut offset: u64,
    end: u64,
) -> io::Result<(u64, Option<Range<u64>>)> {
    let mut first = None;
    while let Some(tag) = FirstTag::find(reader, offset, end)? {
        if tag.is_id3v2 {
            first.get_or_insert(offset..tag.end);
        }
        offset = tag.end;
    }
    Ok((offset, first))
}

/// A tag that is found from its start.
struct FirstTag {
    end: u64,
    is_id3v2: bool,
    has_footer: bool,
}

impl FirstTag {
    /// Finds the ID3v2 or APE tag at `offset`.
    fn find<R: Read + Seek>(
        reader: &mut ByteReader<R>,
        offset: u64,
        end: u64,
    ) -> io::Result<Option<Self>> {
        reader.seek(offset)?;
        let bytes = reader.fill(APE_HEADER_LEN)?;
        let id3v2_len = id3v2_len(bytes);
        let len = id3v2_len.or_else(|| ape_len(bytes));
        let tag_end = len.and_then(|len| offset.checked_add(len));
        // An invalid tag can be empty.
        let tag_end = tag_end.filter(|&tag_end| offset < tag_end && tag_end <= end);
        Ok(tag_end.map(|end| Self {
            end,
            is_id3v2: id3v2_len.is_some(),
            has_footer: bytes[5] & ID3V2_FOOTER_FLAG != 0,
        }))
    }
}

/// The positions of the ID3 tags of a part.
#[derive(Clone, Debug, Default)]
pub(crate) struct Id3Positions {
    /// The first tag before the audio, or the last one after it.
    pub(crate) second_version: Option<Range<u64>>,
    /// The start of the last tag of the first version.
    pub(crate) first_version: Option<u64>,
}

/// Returns the position before the tags at the end of a file, which are found from their ends.
///
/// Adds the ID3 tags to `id3`.
pub(crate) fn find_tags<R: Read + Seek>(
    reader: &mut ByteReader<R>,
    id3: &mut Id3Positions,
) -> io::Result<u64> {
    let mut end = reader.len();
    loop {
        let len = MAX_LYRICS_LEN.min(usize::try_from(end).unwrap_or(usize::MAX));
        reader.seek(end - len as u64)?;
        let Some(bytes) = reader.fill(len)?.get(..len) else {
            return Ok(end);
        };
        let mut tag_start = None;
        for tag in LastTag::find(bytes).into_iter().flatten() {
            let Some(start) = end.checked_sub(tag.len).filter(|&start| start < end) else {
                continue;
            };
            // Other data can contain the end of a tag.
            reader.seek(start)?;
            if reader.fill(tag.name.len())?.starts_with(tag.name) {
                tag_start = Some(start);
                match tag.name {
                    b"ID3" => _ = id3.second_version.get_or_insert(start..end),
                    b"TAG" => _ = id3.first_version.get_or_insert(start),
                    _ => {}
                }
                break;
            }
        }
        match tag_start {
            Some(start) => end = start,
            None => return Ok(end),
        }
    }
}

/// A tag at the end of a file.
struct LastTag {
    len: u64,
    /// The bytes at the start of the tag, or none if it has no header.
    name: &'static [u8],
}

impl LastTag {
    /// Finds the tags that `bytes` can end with, which can start before them.
    ///
    /// Text in a tag can look like the end of another one, so the most specific ones are first.
    fn find(bytes: &[u8]) -> [Option<Self>; 6] {
        [
            Self::find_second_lyrics(bytes),
            Self::find_first_lyrics(bytes),
            Self::find_ape(bytes),
            Self::find_id3v2(bytes),
            Self::find_with_len(bytes, ID3V1_LEN, b"TAG"),
            Self::find_with_len(bytes, ID3V1_EXTENSION_LEN, b"TAG+"),
        ]
    }

    fn find_ape(bytes: &[u8]) -> Option<Self> {
        let footer = bytes.last_chunk::<APE_HEADER_LEN>()?;
        let has_header = footer[23] & 0x80 != 0;
        Some(Self {
            len: ape_len(footer)?,
            name: if has_header { APE_NAME } else { b"" },
        })
    }

    fn find_id3v2(bytes: &[u8]) -> Option<Self> {
        let mut header = *bytes.last_chunk::<ID3V2_HEADER_LEN>()?;
        if !header.starts_with(b"3DI") {
            return None;
        }
        header[..3].copy_from_slice(b"ID3");
        Some(Self {
            len: id3v2_len(&header)?,
            name: b"ID3",
        })
    }

    /// Finds a tag of the second version of Lyrics3.
    fn find_second_lyrics(bytes: &[u8]) -> Option<Self> {
        let digits = bytes
            .last_chunk::<LYRICS_END_LEN>()?
            .strip_suffix(b"LYRICS200")?;
        let len = str::from_utf8(digits).ok()?.parse::<u64>().ok()?;
        Some(Self {
            len: len + LYRICS_END_LEN as u64,
            name: LYRICS_NAME,
        })
    }

    /// Finds a tag of the first version of Lyrics3, which does not state its size.
    fn find_first_lyrics(bytes: &[u8]) -> Option<Self> {
        let contents = bytes.strip_suffix(b"LYRICSEND")?;
        let mut names = contents.windows(LYRICS_NAME.len());
        let start = names.rposition(|bytes| bytes == LYRICS_NAME)?;
        Some(Self {
            len: (bytes.len() - start) as u64,
            name: LYRICS_NAME,
        })
    }

    fn find_with_len(bytes: &[u8], len: usize, name: &'static [u8]) -> Option<Self> {
        let start = bytes.len().checked_sub(len)?;
        bytes[start..].starts_with(name).then_some(Self {
            len: len as u64,
            name,
        })
    }
}

/// Returns the size of the ID3v2 tag at the start of `bytes`.
fn id3v2_len(bytes: &[u8]) -> Option<u64> {
    let [b'I', b'D', b'3', 2..=4, _, flags, rest @ ..] = bytes else {
        return None;
    };
    let size = synchsafe(*rest.first_chunk()?)?;
    let footer_len = if flags & ID3V2_FOOTER_FLAG != 0 {
        ID3V2_HEADER_LEN
    } else {
        0
    };
    Some(u64::from(size) + (ID3V2_HEADER_LEN + footer_len) as u64)
}

/// Returns the size of the APE tag whose header or footer is at the start of `bytes`.
fn ape_len(bytes: &[u8]) -> Option<u64> {
    if !bytes.starts_with(APE_NAME) {
        return None;
    }
    // The size contains the footer, but not the header, which not all tags have.
    let size = u32::from_le_bytes(*bytes.get(12..)?.first_chunk()?);
    let flags = u32::from_le_bytes(*bytes.get(20..)?.first_chunk()?);
    let has_header = flags >> 31 == 1 || flags >> 29 & 1 == 1;
    let header_len = if has_header { APE_HEADER_LEN } else { 0 };
    Some(u64::from(size) + header_len as u64)
}
