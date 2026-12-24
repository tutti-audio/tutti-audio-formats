//! Tags, which contain descriptions of the audio before or after the frames.

use crate::byte_reader::ByteReader;
use crate::io::{self, Read, Seek};

const ID3V2_HEADER_LEN: usize = 10;
const ID3V1_LEN: usize = 128;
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

/// Returns the position after the tags at `offset`.
pub(crate) fn skip_tags<R: Read + Seek>(
    reader: &mut ByteReader<R>,
    mut offset: u64,
    end: u64,
) -> io::Result<u64> {
    loop {
        reader.seek(offset)?;
        let bytes = reader.fill(APE_HEADER_LEN)?;
        let len = id3v2_len(bytes).or_else(|| ape_len(bytes));
        match len.and_then(|len| offset.checked_add(len)) {
            // An invalid tag can be empty.
            Some(tag_end) if offset < tag_end && tag_end <= end => offset = tag_end,
            _ => return Ok(offset),
        }
    }
}

/// Returns the position before the tags at the end of a file, which are found from their ends.
pub(crate) fn find_tags<R: Read + Seek>(reader: &mut ByteReader<R>) -> io::Result<u64> {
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
    // Each byte contains seven bits.
    let size = rest.first_chunk::<4>()?;
    if size.iter().any(|&byte| byte >= 0x80) {
        return None;
    }
    let size = size
        .iter()
        .fold(0, |size, &byte| size << 7 | u64::from(byte));
    let footer_len = if flags & 0x10 != 0 {
        ID3V2_HEADER_LEN
    } else {
        0
    };
    Some(size + (ID3V2_HEADER_LEN + footer_len) as u64)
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
