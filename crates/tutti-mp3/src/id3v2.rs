//! Parsing of ID3v2 tags, whose versions 2.2, 2.3 and 2.4 differ in their structure.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::tags::ID3V2_HEADER_LEN;
use crate::{Picture, PictureKind, PictureSource};

/// The identifiers of version 2.2, and those of version 2.3 with the same meaning.
const SHORT_IDS: &[(&[u8; 3], &[u8; 4])] = &[
    (b"BUF", b"RBUF"),
    (b"CNT", b"PCNT"),
    (b"COM", b"COMM"),
    (b"CRA", b"AENC"),
    (b"EQU", b"EQUA"),
    (b"ETC", b"ETCO"),
    (b"GEO", b"GEOB"),
    (b"IPL", b"IPLS"),
    (b"LNK", b"LINK"),
    (b"MCI", b"MCDI"),
    (b"MLL", b"MLLT"),
    (b"PIC", b"APIC"),
    (b"POP", b"POPM"),
    (b"REV", b"RVRB"),
    (b"RVA", b"RVAD"),
    (b"SLT", b"SYLT"),
    (b"STC", b"SYTC"),
    (b"TAL", b"TALB"),
    (b"TBP", b"TBPM"),
    (b"TCM", b"TCOM"),
    (b"TCO", b"TCON"),
    (b"TCR", b"TCOP"),
    (b"TDA", b"TDAT"),
    (b"TDY", b"TDLY"),
    (b"TEN", b"TENC"),
    (b"TFT", b"TFLT"),
    (b"TIM", b"TIME"),
    (b"TKE", b"TKEY"),
    (b"TLA", b"TLAN"),
    (b"TLE", b"TLEN"),
    (b"TMT", b"TMED"),
    (b"TOA", b"TOPE"),
    (b"TOF", b"TOFN"),
    (b"TOL", b"TOLY"),
    (b"TOR", b"TORY"),
    (b"TOT", b"TOAL"),
    (b"TP1", b"TPE1"),
    (b"TP2", b"TPE2"),
    (b"TP3", b"TPE3"),
    (b"TP4", b"TPE4"),
    (b"TPA", b"TPOS"),
    (b"TPB", b"TPUB"),
    (b"TRC", b"TSRC"),
    (b"TRD", b"TRDA"),
    (b"TRK", b"TRCK"),
    (b"TSI", b"TSIZ"),
    (b"TSS", b"TSSE"),
    (b"TT1", b"TIT1"),
    (b"TT2", b"TIT2"),
    (b"TT3", b"TIT3"),
    (b"TXT", b"TEXT"),
    (b"TXX", b"TXXX"),
    (b"TYE", b"TYER"),
    (b"UFI", b"UFID"),
    (b"ULT", b"USLT"),
    (b"WAF", b"WOAF"),
    (b"WAR", b"WOAR"),
    (b"WAS", b"WOAS"),
    (b"WCM", b"WCOM"),
    (b"WCP", b"WCOP"),
    (b"WPB", b"WPUB"),
    (b"WXX", b"WXXX"),
];

/// The texts and pictures that describe an MP3 file, from its ID3v2 tag.
///
/// The tag is a list of items with four-letter names, such as `TIT2` for the title. The format
/// calls these items *frames*; they are not the frames of the audio.
///
/// [`Decoder::id3v2_tag`](crate::Decoder::id3v2_tag) returns the tag of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Id3v2Tag {
    /// The version of the format after the 2, which is 2, 3 or 4.
    pub version: u8,
    /// The frames of the tag, in the order of the file.
    pub frames: Vec<Id3v2Frame>,
    /// The problems that were found.
    pub faults: Vec<Id3v2Fault>,
}

/// One item of an [`Id3v2Tag`], such as the title.
///
/// The format calls it a frame. It is not related to the frames of the audio.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a frame only has an identifier and contents"
)]
pub struct Id3v2Frame {
    /// The identifier, such as `*b"TIT2"` for the title.
    ///
    /// Version 2.2 of the format has shorter identifiers, which are replaced by those of version
    /// 2.3 with the same meaning. Others of version 2.2 end with a space.
    ///
    /// Some identifiers differ between versions. For example, the year of the recording is `TYER`
    /// in version 2.3, and a part of `TDRC` in version 2.4.
    pub id: [u8; 4],
    /// The contents.
    pub contents: Id3v2Contents,
}

impl Id3v2Frame {
    /// Creates a frame with one text, such as `*b"TIT2"` for the title.
    ///
    /// Other common identifiers are `TPE1` for the artist, `TALB` for the album, `TRCK` for the
    /// number of the track and `TDRC` for the date of the recording.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_mp3::{Id3v2Contents, Id3v2Frame};
    ///
    /// let title = Id3v2Frame::text(*b"TIT2", "Morning");
    /// assert_eq!(title.contents, Id3v2Contents::Text(vec!["Morning".into()]));
    /// ```
    #[must_use]
    pub fn text(id: [u8; 4], text: impl Into<String>) -> Self {
        Self {
            id,
            contents: Id3v2Contents::Text(vec![text.into()]),
        }
    }

    /// Creates a frame with a picture, such as the cover of an album.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_mp3::{Id3v2Frame, Picture, PictureKind};
    ///
    /// # let image = [0u8; 10];
    /// let cover = Picture::new(PictureKind::FrontCover, "image/png", image);
    /// assert_eq!(Id3v2Frame::picture(cover).id, *b"APIC");
    /// ```
    #[must_use]
    pub fn picture(picture: Picture) -> Self {
        Self {
            id: *b"APIC",
            contents: Id3v2Contents::Picture(picture),
        }
    }
}

/// The contents of an [`Id3v2Frame`].
///
/// Texts can have invalid characters, which are replaced by U+FFFD.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Id3v2Contents {
    /// The texts of a frame whose identifier starts with `T`, except `TXXX`.
    ///
    /// There is at least one. Only version 2.4 of the format allows more.
    Text(Vec<String>),
    /// The texts of a `TXXX` frame, whose meaning is in the description.
    DescribedText {
        /// The description.
        description: String,
        /// The texts. There is at least one. Only version 2.4 of the format allows more.
        texts: Vec<String>,
    },
    /// The address of a frame whose identifier starts with `W`, except `WXXX`.
    Url(String),
    /// The address of a `WXXX` frame, whose meaning is in the description.
    DescribedUrl {
        /// The description.
        description: String,
        /// The address.
        url: String,
    },
    /// The text of a `COMM` frame, which is a comment, or of a `USLT` frame, which is the lyrics.
    LongText {
        /// The language as an ISO 639-2 code, such as `*b"eng"`. It can be invalid.
        language: [u8; 3],
        /// The description, which is often empty.
        description: String,
        /// The text, which can have several lines.
        text: String,
    },
    /// The picture of an `APIC` frame.
    Picture(Picture),
    /// The bytes of another frame, or of one whose contents are invalid.
    ///
    /// They have the format of the [version](Id3v2Tag::version) of the tag.
    Other(Vec<u8>),
}

/// A problem of an [`Id3v2Tag`] that does not prevent using the other frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Id3v2Fault {
    /// The tag has data that is not a frame, or ends inside a frame.
    ///
    /// The frames before that are used.
    #[error("the ID3v2 tag is invalid after {found} frames")]
    InvalidFrame {
        /// The number of frames before the invalid data, including unsupported ones.
        found: usize,
    },
    /// The frame with this identifier is compressed, encrypted, too short for its flags, or has
    /// unknown flags.
    ///
    /// It is left out.
    #[error("the ID3v2 frame `{}` is compressed, encrypted, too short or has unknown flags", .0.escape_ascii())]
    UnsupportedFrame([u8; 4]),
}

impl Id3v2Tag {
    /// Parses a whole tag, including its header.
    ///
    /// Returns `None` if it is not a tag of a known version, or if it is compressed as a whole. The
    /// specification of version 2.2 requires to ignore such a tag.
    pub(crate) fn parse(tag: &[u8]) -> Option<Self> {
        let (header, body) = tag.split_first_chunk::<ID3V2_HEADER_LEN>()?;
        let [b'I', b'D', b'3', version @ 2..=4, _, flags, ..] = *header else {
            return None;
        };
        let has_footer = flags & 0x10 != 0;
        let body_len = body
            .len()
            .checked_sub(if has_footer { ID3V2_HEADER_LEN } else { 0 })?;
        let body = &body[..body_len];
        let is_unsynchronized = flags & 0x80 != 0;
        if version == 2 && flags & 0x40 != 0 {
            return None;
        }
        // Since version 2.4, each frame is unsynchronized on its own.
        let body = if is_unsynchronized && version < 4 {
            synchronize(body)
        } else {
            Cow::Borrowed(body)
        };

        let mut tag = Self {
            version,
            frames: Vec::new(),
            faults: Vec::new(),
        };
        let has_extended_header = version > 2 && flags & 0x40 != 0;
        let frames = if has_extended_header {
            skip_extended_header(&body, version)
        } else {
            Some(&*body)
        };
        let mut found = 0;
        if frames
            .and_then(|frames| tag.parse_frames(frames, is_unsynchronized, &mut found))
            .is_none()
        {
            tag.faults.push(Id3v2Fault::InvalidFrame { found });
        }
        Some(tag)
    }

    /// Returns the first text of the first frame with this identifier, such as `*b"TIT2"` for the
    /// title.
    ///
    /// Other common identifiers are `TPE1` for the artist, `TALB` for the album and `TRCK` for the
    /// number of the track. Returns `None` for frames that are not
    /// [`Id3v2Contents::Text`].
    ///
    /// See [`Decoder::id3v2_tag`](crate::Decoder::id3v2_tag) for an example.
    #[must_use]
    pub fn text(&self, id: [u8; 4]) -> Option<&str> {
        self.frames.iter().find_map(|frame| match &frame.contents {
            Id3v2Contents::Text(texts) if frame.id == id => texts.first().map(String::as_str),
            _ => None,
        })
    }

    /// Returns the pictures, in the order of the file.
    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        self.frames
            .iter()
            .filter_map(|frame| match &frame.contents {
                Id3v2Contents::Picture(picture) => Some(picture),
                _ => None,
            })
    }

    /// Adds the frames of `bytes` and counts them, or returns `None` at data that is not a frame.
    fn parse_frames(
        &mut self,
        mut bytes: &[u8],
        is_unsynchronized: bool,
        found: &mut usize,
    ) -> Option<()> {
        // Zeros after the last frame are padding.
        while bytes.first().is_some_and(|&byte| byte != 0) {
            let (id, len, flags) = if self.version == 2 {
                let (id, len) = bytes.split_off(..6)?.split_first_chunk::<3>()?;
                let len = u32::from_be_bytes([0, len[0], len[1], len[2]]);
                (is_id(id).then(|| long_id(*id))?, len, 0)
            } else {
                let (id, header) = bytes.split_off(..10)?.split_first_chunk::<4>()?;
                let (len, flags) = header.split_first_chunk()?;
                let len = if self.version == 3 {
                    u32::from_be_bytes(*len)
                } else {
                    synchsafe(*len)?
                };
                // The first flags are about what to do when changing the tag.
                (is_id(id).then_some(*id)?, len, flags[1])
            };
            let contents = bytes.split_off(..usize::try_from(len).ok()?)?;
            *found += 1;
            let contents = match self.version {
                2 => Some(Cow::Borrowed(contents)),
                3 => remove_additions(contents, flags),
                _ => {
                    let is_unsynchronized = is_unsynchronized || flags & 0x02 != 0;
                    remove_new_additions(contents, flags, is_unsynchronized)
                }
            };
            match contents {
                Some(contents) => self.frames.push(Id3v2Frame {
                    id,
                    contents: Id3v2Contents::parse(id, &contents, self.version),
                }),
                None => self.faults.push(Id3v2Fault::UnsupportedFrame(id)),
            }
        }
        Some(())
    }
}

impl Id3v2Contents {
    fn parse(id: [u8; 4], bytes: &[u8], version: u8) -> Self {
        let contents = match &id {
            b"TXXX" => Self::parse_described_text(bytes, version),
            [b'T', ..] => TextReader::new(bytes).map(|reader| Self::Text(reader.list(version))),
            b"WXXX" => Self::parse_described_url(bytes),
            [b'W', ..] => Some(Self::Url(latin1_until_null(bytes))),
            b"COMM" | b"USLT" => Self::parse_long_text(bytes),
            b"APIC" => Self::parse_picture(bytes, version),
            _ => None,
        };
        contents.unwrap_or_else(|| Self::Other(bytes.to_vec()))
    }

    fn parse_described_text(bytes: &[u8], version: u8) -> Option<Self> {
        let mut reader = TextReader::new(bytes)?;
        Some(Self::DescribedText {
            description: reader.terminated()?,
            texts: reader.list(version),
        })
    }

    fn parse_described_url(bytes: &[u8]) -> Option<Self> {
        let mut reader = TextReader::new(bytes)?;
        Some(Self::DescribedUrl {
            description: reader.terminated()?,
            // The encoding is only the one of the description.
            url: latin1_until_null(reader.bytes),
        })
    }

    fn parse_long_text(bytes: &[u8]) -> Option<Self> {
        let mut reader = TextReader::new(bytes)?;
        Some(Self::LongText {
            language: *reader.bytes.split_off(..3)?.as_array()?,
            description: reader.terminated()?,
            text: reader.last(),
        })
    }

    fn parse_picture(bytes: &[u8], version: u8) -> Option<Self> {
        let mut reader = TextReader::new(bytes)?;
        let media_type = if version == 2 {
            match reader.bytes.split_off(..3)? {
                b"PNG" => "image/png".into(),
                b"JPG" => "image/jpeg".into(),
                other => latin1(other),
            }
        } else {
            let len = reader.bytes.iter().position(|&byte| byte == 0)?;
            let media_type = latin1(reader.bytes.split_off(..len)?);
            reader.bytes.split_off_first()?;
            media_type
        };
        let kind = PictureKind::from(u32::from(*reader.bytes.split_off_first()?));
        let description = reader.terminated()?;
        let source = if media_type == PictureSource::URI_MEDIA_TYPE {
            PictureSource::Uri(latin1_until_null(reader.bytes))
        } else {
            PictureSource::Image {
                media_type,
                data: reader.bytes.to_vec(),
            }
        };
        Some(Self::Picture(Picture {
            kind,
            description,
            source,
        }))
    }
}

/// How the texts of a frame are encoded.
#[derive(Clone, Copy)]
enum Encoding {
    Latin1,
    /// UTF-16, which starts with a byte order mark.
    Utf16,
    Utf16BigEndian,
    Utf8,
}

/// Reads the texts of a frame, which have the same encoding.
struct TextReader<'a> {
    encoding: Encoding,
    /// Whether the last byte order mark was that of little endian.
    is_little_endian: bool,
    /// The bytes after the last text.
    bytes: &'a [u8],
}

impl<'a> TextReader<'a> {
    /// Creates a reader for the contents of a frame, whose first byte is the encoding.
    fn new(mut bytes: &'a [u8]) -> Option<Self> {
        // Versions 2.2 and 2.3 only define the first two, but some programs use the others there.
        let encoding = match bytes.split_off_first()? {
            0 => Encoding::Latin1,
            1 => Encoding::Utf16,
            2 => Encoding::Utf16BigEndian,
            3 => Encoding::Utf8,
            _ => return None,
        };
        Some(Self {
            encoding,
            is_little_endian: false,
            bytes,
        })
    }

    /// Reads the text before the next null character, or returns `None` if there is none.
    fn terminated(&mut self) -> Option<String> {
        let (len, terminator_len) = match self.encoding {
            Encoding::Latin1 | Encoding::Utf8 => {
                (self.bytes.iter().position(|&byte| byte == 0)?, 1)
            }
            Encoding::Utf16 | Encoding::Utf16BigEndian => {
                let mut units = self.bytes.as_chunks::<2>().0.iter();
                (units.position(|unit| unit == &[0, 0])? * 2, 2)
            }
        };
        let text = self.bytes.split_off(..len)?;
        self.bytes.split_off(..terminator_len)?;
        Some(self.decode(text))
    }

    /// Reads the text up to the next null character or the end.
    fn last(&mut self) -> String {
        self.terminated().unwrap_or_else(|| self.decode(self.bytes))
    }

    /// Reads all texts, or only the first one if the version of the tag does not allow more.
    fn list(mut self, version: u8) -> Vec<String> {
        if version < 4 {
            return vec![self.last()];
        }
        let mut texts = Vec::new();
        while let Some(text) = self.terminated() {
            texts.push(text);
        }
        let last = self.decode(self.bytes);
        // Some programs also write a null character after the last text.
        if texts.is_empty() || !last.is_empty() {
            texts.push(last);
        }
        texts
    }

    fn decode(&mut self, bytes: &[u8]) -> String {
        match self.encoding {
            Encoding::Latin1 => latin1(bytes),
            Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Encoding::Utf16 => {
                // A text without the mark has the byte order of the one before.
                let text = match bytes {
                    [0xFF, 0xFE, text @ ..] => {
                        self.is_little_endian = true;
                        text
                    }
                    [0xFE, 0xFF, text @ ..] => {
                        self.is_little_endian = false;
                        text
                    }
                    _ => bytes,
                };
                decode_utf16(text, self.is_little_endian)
            }
            Encoding::Utf16BigEndian => decode_utf16(bytes, false),
        }
    }
}

fn decode_utf16(bytes: &[u8], is_little_endian: bool) -> String {
    let from_bytes = if is_little_endian {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let units = bytes.as_chunks().0.iter().map(|unit| from_bytes(*unit));
    char::decode_utf16(units)
        .map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Decodes ISO 8859-1, whose characters have the same numbers in Unicode.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn latin1_until_null(bytes: &[u8]) -> String {
    latin1(bytes.split(|&byte| byte == 0).next().unwrap_or_default())
}

/// Returns whether an identifier only has the characters that the specification allows.
fn is_id(id: &[u8]) -> bool {
    id.iter()
        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// Returns the identifier of version 2.3 for one of version 2.2.
fn long_id(id: [u8; 3]) -> [u8; 4] {
    SHORT_IDS
        .iter()
        .find(|(short_id, _)| **short_id == id)
        .map_or([id[0], id[1], id[2], b' '], |(_, long_id)| **long_id)
}

/// Returns a number with seven bits in each byte, or `None` if a byte has eight.
pub(crate) fn synchsafe(bytes: [u8; 4]) -> Option<u32> {
    let is_valid = bytes.iter().all(|&byte| byte < 0x80);
    is_valid.then(|| {
        bytes
            .iter()
            .fold(0, |number, &byte| number << 7 | u32::from(byte))
    })
}

/// Returns the bytes after the extended header, or `None` if it is too long.
fn skip_extended_header(body: &[u8], version: u8) -> Option<&[u8]> {
    let size = *body.first_chunk()?;
    let len = if version == 3 {
        // The size does not include itself.
        u32::from_be_bytes(size).checked_add(4)?
    } else {
        synchsafe(size)?
    };
    body.get(usize::try_from(len).ok()?..)
}

/// Removes the zeros that were inserted after bytes of 0xFF, so that no decoder takes them for
/// audio.
fn synchronize(bytes: &[u8]) -> Cow<'_, [u8]> {
    if !bytes.windows(2).any(|pair| pair == [0xFF, 0]) {
        return Cow::Borrowed(bytes);
    }
    let mut synchronized = Vec::with_capacity(bytes.len());
    let mut previous = 0;
    for &byte in bytes {
        if (previous, byte) != (0xFF, 0) {
            synchronized.push(byte);
        }
        previous = byte;
    }
    Cow::Owned(synchronized)
}

/// Returns the contents of a frame of version 2.3 without the fields that `flags` announce, or
/// `None` if they cannot be read.
fn remove_additions(contents: &[u8], flags: u8) -> Option<Cow<'_, [u8]>> {
    match flags {
        0 => Some(Cow::Borrowed(contents)),
        // The number of a group of frames.
        0x20 => contents.get(1..).map(Cow::Borrowed),
        _ => None,
    }
}

/// Does the same as [`remove_additions`] for a frame of version 2.4.
fn remove_new_additions(
    contents: &[u8],
    flags: u8,
    is_unsynchronized: bool,
) -> Option<Cow<'_, [u8]>> {
    if flags & !(0x40 | 0x02 | 0x01) != 0 {
        return None;
    }
    let group_len = if flags & 0x40 != 0 { 1 } else { 0 };
    // The size of the contents before they were unsynchronized.
    let size_len = if flags & 0x01 != 0 { 4 } else { 0 };
    let contents = if is_unsynchronized {
        synchronize(contents)
    } else {
        Cow::Borrowed(contents)
    };
    let len = group_len + size_len;
    match contents {
        Cow::Borrowed(contents) => contents.get(len..).map(Cow::Borrowed),
        Cow::Owned(mut contents) => {
            (len <= contents.len()).then(|| Cow::Owned(contents.split_off(len)))
        }
    }
}
