//! The comment header of a Vorbis stream (Vorbis I specification, section 5).

use alloc::string::String;
use alloc::vec::Vec;

use crate::picture::PICTURE_FIELD;
use crate::{DecodeError, Picture, picture};

/// The bytes that the comment header starts with.
pub(crate) const START: &[u8; 7] = b"\x03vorbis";

/// Texts that describe the audio in a file, such as its title and artist.
///
/// [`Decoder::comment_header`](crate::Decoder::comment_header) returns those of a file, and
/// [`EncoderOptions::comment_fields`](crate::EncoderOptions::comment_fields) stores them in a new
/// one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct CommentHeader {
    /// The name of the program that encoded the file.
    pub vendor: String,
    /// The fields, in the order of the file.
    pub fields: Vec<CommentField>,
}

/// A text in a [`CommentHeader`], with the name of its meaning.
///
/// The specification suggests the names `TITLE`, `VERSION`, `ALBUM`, `TRACKNUMBER`, `ARTIST`,
/// `PERFORMER`, `COPYRIGHT`, `LICENSE`, `ORGANIZATION`, `DESCRIPTION`, `GENRE`, `DATE`, `LOCATION`,
/// `CONTACT` and `ISRC`, but others are allowed. Several fields can have the same name, for example
/// if there are several artists. The name `METADATA_BLOCK_PICTURE` is for a [`Picture`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct CommentField {
    /// The name, which has only ASCII characters from the space to `}`, without `=`.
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
    /// use tutti_vorbis::CommentField;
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

impl CommentHeader {
    /// Returns the text of the first field with this name, ignoring upper and lower case.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vorbis::{CommentField, CommentHeader};
    ///
    /// let comments = CommentHeader {
    ///     vendor: String::new(),
    ///     fields: vec![CommentField::new("ARTIST", "Ada"), CommentField::new("ARTIST", "Bo")],
    /// };
    /// assert_eq!(comments.get("artist"), Some("Ada"));
    /// assert_eq!(comments.get("title"), None);
    /// assert!(comments.get_all("artist").eq(["Ada", "Bo"]));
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

    /// Returns the pictures in the fields named `METADATA_BLOCK_PICTURE`, in the order of the file.
    ///
    /// The item is [`DecodeError::InvalidData`] for a field that does not contain a complete
    /// picture. The others can still be used.
    ///
    /// See [`CommentField::from_picture`] for an example.
    pub fn pictures(&self) -> impl Iterator<Item = Result<Picture, DecodeError>> {
        self.get_all(PICTURE_FIELD).map(picture::parse)
    }

    /// Parses a packet.
    pub(crate) fn parse(packet: &[u8]) -> Result<Self, DecodeError> {
        packet
            .strip_prefix(START)
            .and_then(Self::parse_contents)
            .ok_or(DecodeError::InvalidData("the comments are incomplete"))
    }

    fn parse_contents(mut bytes: &[u8]) -> Option<Self> {
        let vendor = String::from_utf8_lossy(read_string(&mut bytes)?).into_owned();
        let field_count = read_u32(&mut bytes)?;
        let mut fields = Vec::new();
        for _ in 0..field_count {
            if let Some((name, contents)) = split_field(read_string(&mut bytes)?) {
                fields.push(CommentField::new(name, String::from_utf8_lossy(contents)));
            }
        }
        // The framing bit must be set.
        (bytes.first()? & 1 == 1).then_some(Self { vendor, fields })
    }
}

/// Returns whether a field can have this name.
pub(crate) fn is_valid_name(name: &str) -> bool {
    name.bytes()
        .all(|byte| matches!(byte, b' '..=b'}') && byte != b'=')
}

/// Returns the name and contents of a field, or `None` if it has no valid name.
fn split_field(field: &[u8]) -> Option<(&str, &[u8])> {
    let separator = field.iter().position(|&byte| byte == b'=')?;
    let name = str::from_utf8(&field[..separator]).ok()?;
    is_valid_name(name).then_some((name, &field[separator + 1..]))
}

/// Reads a length, and as many bytes.
fn read_string<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = read_u32(bytes)?;
    bytes.split_off(..usize::try_from(len).ok()?)
}

fn read_u32(bytes: &mut &[u8]) -> Option<u32> {
    let (value, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(u32::from_le_bytes(*value))
}
