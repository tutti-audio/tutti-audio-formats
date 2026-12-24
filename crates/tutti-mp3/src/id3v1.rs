//! Parsing of ID3v1 tags, which have a fixed size and are at the end of a file.

use alloc::vec::Vec;

/// The size of a tag, in bytes.
pub(crate) const ID3V1_LEN: usize = 128;

/// The texts that describe an MP3 file, from its ID3v1 tag.
///
/// [`Decoder::id3v1_tag`](crate::Decoder::id3v1_tag) returns that of a file. Most files with this tag
/// also have an [`Id3v2Tag`](crate::Id3v2Tag), whose texts are not limited to 30 characters.
///
/// The texts are the bytes in the file, without the padding at their end. They are
/// intended to be ISO-8859-1, but programs also store other encodings. [`String::from_utf8_lossy`](alloc::string::String::from_utf8_lossy) converts ASCII
/// and UTF-8.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct Id3v1Tag {
    /// The title.
    pub title: Vec<u8>,
    /// The artist.
    pub artist: Vec<u8>,
    /// The title of the album.
    pub album: Vec<u8>,
    /// The year, which has at most four characters.
    pub year: Vec<u8>,
    /// A comment.
    pub comment: Vec<u8>,
    /// The number of the track on its album, which only version 1.1 of the format has.
    pub track: Option<u8>,
    /// The number of the genre in the list of the format, or 255 if there is none.
    pub genre: u8,
}

impl Id3v1Tag {
    /// Parses a whole tag, or returns `None` if it is not one.
    pub(crate) fn parse(tag: &[u8; ID3V1_LEN]) -> Option<Self> {
        let mut fields = tag.strip_prefix(b"TAG")?;
        let mut text = |len| fields.split_off(..len).map(until_padding);
        let (title, artist, album, year) = (text(30)?, text(30)?, text(30)?, text(4)?);
        let (comment, genre) = fields.split_first_chunk::<30>()?;
        // In version 1.1, the number of the track is after a zero at the end of the comment.
        let track = match comment {
            [.., 0, track] if *track != 0 => Some(*track),
            _ => None,
        };
        Some(Self {
            title,
            artist,
            album,
            year,
            comment: until_padding(comment),
            track,
            genre: *genre.first()?,
        })
    }
}

/// Returns the bytes before the first zero, without spaces at the end, which some programs use as
/// padding.
fn until_padding(field: &[u8]) -> Vec<u8> {
    let text = field.split(|&byte| byte == 0).next().unwrap_or_default();
    let len = text.iter().rposition(|&byte| byte != b' ');
    text[..len.map_or(0, |last| last + 1)].to_vec()
}
