//! The Vorbis comment of a FLAC file (RFC 9639, section 8.6).

use alloc::string::String;
use alloc::vec::Vec;

use crate::DecodeError;
use crate::metadata::SPEAKER_MASK_FIELD;

/// The texts that describe the audio in a FLAC file, such as its title and artist.
///
/// They are also known as FLAC tags. [`Decoder::vorbis_comment`](crate::Decoder::vorbis_comment)
/// returns those of a file, and `EncoderOptions::comment_fields` stores them in a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct VorbisComment {
    /// The name of the program that created the file.
    pub vendor: String,
    /// The fields, in the order of the file.
    pub fields: Vec<CommentField>,
}

/// A text in a [`VorbisComment`], with the name of its meaning.
///
/// The format does not define the names. Most programs use at least `TITLE`, `ARTIST` and `ALBUM`,
/// and MusicBrainz has a [longer list]. Several fields can have the same name, for example if there
/// are several artists.
///
/// [longer list]: https://picard-docs.musicbrainz.org/en/variables/variables.html
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct CommentField {
    /// The name, which has only printable ASCII characters other than `=`.
    ///
    /// Uppercase and lowercase letters are equivalent.
    pub name: String,
    /// The text.
    pub contents: String,
}

impl CommentField {
    /// Creates a field.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_flac::CommentField;
    ///
    /// let title = CommentField::new("TITLE", "Morning");
    /// assert_eq!(title.name, "TITLE");
    /// ```
    #[must_use]
    pub fn new(name: impl Into<String>, contents: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            contents: contents.into(),
        }
    }
}

impl VorbisComment {
    /// Returns the text of the first field with this name, ignoring upper and lower case.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_flac::{CommentField, VorbisComment};
    ///
    /// let comment = VorbisComment {
    ///     vendor: String::new(),
    ///     fields: vec![CommentField::new("ARTIST", "Ada"), CommentField::new("ARTIST", "Bo")],
    /// };
    /// assert_eq!(comment.get("artist"), Some("Ada"));
    /// assert_eq!(comment.get("title"), None);
    /// assert!(comment.get_all("artist").eq(["Ada", "Bo"]));
    /// ```
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.get_all(name).next()
    }

    /// Returns the text of every field with this name, in the order of the file.
    ///
    /// See [`get`](Self::get) for an example.
    pub fn get_all<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a str> {
        self.fields
            .iter()
            .filter(move |field| field.name.eq_ignore_ascii_case(name))
            .map(|field| field.contents.as_str())
    }

    /// Parses the contents of a metadata block.
    pub(crate) fn parse(mut block: &[u8]) -> Result<Self, DecodeError> {
        Self::parse_complete(&mut block)
            .ok_or(DecodeError::InvalidData("the Vorbis comment is incomplete"))
    }

    fn parse_complete(block: &mut &[u8]) -> Option<Self> {
        let vendor = String::from_utf8_lossy(read_string(block)?).into_owned();
        let field_count = read_u32(block)?;
        let mut fields = Vec::new();
        for _ in 0..field_count {
            let Some((name, contents)) = split_field(read_string(block)?) else {
                continue;
            };
            if name.eq_ignore_ascii_case(SPEAKER_MASK_FIELD) {
                continue;
            }
            fields.push(CommentField::new(name, String::from_utf8_lossy(contents)));
        }
        Some(Self { vendor, fields })
    }
}

/// Returns whether a field can have this name.
pub(crate) fn is_valid_name(name: &str) -> bool {
    name.bytes()
        .all(|byte| matches!(byte, b' '..=b'~') && byte != b'=')
}

/// Returns the name and contents of a field, or `None` if it has no valid name.
fn split_field(field: &[u8]) -> Option<(&str, &[u8])> {
    let separator = field.iter().position(|&byte| byte == b'=')?;
    let name = str::from_utf8(&field[..separator]).ok()?;
    is_valid_name(name).then_some((name, &field[separator + 1..]))
}

/// Returns the speaker mask in a Vorbis comment, if there is a valid one.
pub(crate) fn find_speaker_mask(mut block: &[u8]) -> Option<u32> {
    read_string(&mut block)?; // The name of the encoder.
    let field_count = read_u32(&mut block)?;
    for _ in 0..field_count {
        let Some((name, contents)) = split_field(read_string(&mut block)?) else {
            continue;
        };
        if name.eq_ignore_ascii_case(SPEAKER_MASK_FIELD) {
            let digits = str::from_utf8(contents).ok()?;
            let digits = digits
                .strip_prefix("0x")
                .or_else(|| digits.strip_prefix("0X"))?;
            return u32::from_str_radix(digits, 16).ok();
        }
    }
    None
}

fn read_string<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = read_u32(bytes)?;
    bytes.split_off(..usize::try_from(len).ok()?)
}

fn read_u32(bytes: &mut &[u8]) -> Option<u32> {
    let (value, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(u32::from_le_bytes(*value))
}
