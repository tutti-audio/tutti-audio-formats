//! Encoding of ID3v2 tags of version 2.4.

use alloc::string::String;
use alloc::vec::Vec;

use crate::picture::{PictureSource, URI_MEDIA_TYPE};
use crate::tags::ID3V2_HEADER_LEN;
use crate::{Id3v2Contents, Id3v2Frame, Picture, PictureKind};

/// The identifiers of earlier versions that version 2.4 replaced by others.
const REPLACED_IDS: [&[u8; 4]; 9] = [
    b"EQUA", b"IPLS", b"RVAD", b"TDAT", b"TIME", b"TORY", b"TRDA", b"TSIZ", b"TYER",
];
/// The identifiers of frames without text that a tag can only have once.
const UNIQUE_IDS: [&[u8; 4]; 11] = [
    b"ASPI", b"ETCO", b"MCDI", b"MLLT", b"OWNE", b"PCNT", b"POSS", b"RBUF", b"RVRB", b"SEEK",
    b"SYTC",
];
/// The size that a frame, or all frames together, cannot have.
const SIZE_LIMIT: usize = 1 << 28;

/// An error returned when an MP3 file cannot store an [`Id3v2Frame`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MetadataError {
    /// The identifier has a character that is not an uppercase letter or a digit.
    #[error("the identifier `{}` has a character that is not an uppercase letter or a digit", .0.escape_ascii())]
    InvalidId([u8; 4]),
    /// Version 2.4 of the format, which is the one that is written, does not have this frame of
    /// earlier versions.
    ///
    /// For example, `TDRC` replaces `TYER`, `TDAT` and `TIME`.
    #[error("the frame `{}` is not part of version 2.4 of ID3v2", .0.escape_ascii())]
    ReplacedFrame([u8; 4]),
    /// A frame with this identifier has other contents, such as a text for a picture.
    ///
    /// There is also no list of texts, and no frame of another kind, that is empty.
    #[error("a frame `{}` cannot have these contents", .0.escape_ascii())]
    InvalidContents([u8; 4]),
    /// A text has a character before U+0020, such as a tab.
    ///
    /// Only the text of comments and lyrics can have several lines, with `\n` between them.
    #[error("the text {0:?} has a control character")]
    ControlCharacter(String),
    /// A URL or URI has a character before U+0020 or after U+00FF.
    #[error("the URL {0:?} has a character before U+0020 or after U+00FF")]
    InvalidUrl(String),
    /// The language is not three ASCII letters. `*b"XXX"` stands for an unknown one.
    #[error("the language `{}` is not three letters", .0.escape_ascii())]
    InvalidLanguage([u8; 3]),
    /// The media type of a picture has a character that is not printable ASCII, or is `-->`, which
    /// stands for a URI.
    #[error("{0:?} is not a media type")]
    InvalidMediaType(String),
    /// A [`PngFileIcon`](PictureKind::PngFileIcon) has this media type, instead of `image/png`.
    #[error("the icon has the media type {0:?} instead of `image/png`")]
    IconNotPng(String),
    /// A picture has the kind [`Reserved`](PictureKind::Reserved) with this number.
    #[error("a picture of the kind `Reserved({0})` cannot be encoded")]
    ReservedPictureKind(u8),
    /// There are several icons of this kind.
    #[error("there are several pictures of the kind {0:?}")]
    RepeatedIcon(PictureKind),
    /// There are several frames with this identifier that the format does not allow together.
    ///
    /// Most texts and URLs can only be there once. Several texts can be in the same frame. Comments
    /// and lyrics need different languages or descriptions, and other frames with a description,
    /// such as pictures, different descriptions. The description of a `GEOB` frame and the fields of a
    /// `SYLT` frame are not compared.
    #[error("the frame `{}` is repeated", .0.escape_ascii())]
    RepeatedFrame([u8; 4]),
    /// A frame, or all of them together, has 256 MiB or more.
    #[error("the metadata is too long")]
    TooLong,
}

/// Encodes a tag, or returns no bytes if there are no frames.
pub(crate) fn encode_tag(frames: &[Id3v2Frame]) -> Result<Vec<u8>, MetadataError> {
    if frames.is_empty() {
        return Ok(Vec::new());
    }
    // The size in the header is known at the end.
    let mut tag = b"ID3\x04\0\0\0\0\0\0".to_vec();
    for (index, frame) in frames.iter().enumerate() {
        let id = frame.id;
        let is_valid = |byte: &u8| byte.is_ascii_uppercase() || byte.is_ascii_digit();
        if !id.iter().all(is_valid) {
            return Err(MetadataError::InvalidId(id));
        }
        if REPLACED_IDS.contains(&&id) {
            return Err(MetadataError::ReplacedFrame(id));
        }
        let contents = encode_contents(frame)?;
        for other in &frames[..index] {
            if other.id == id && !can_be_together(&frame.contents, &other.contents, id) {
                return Err(MetadataError::RepeatedFrame(id));
            }
            if let (Id3v2Contents::Picture(picture), Id3v2Contents::Picture(other)) =
                (&frame.contents, &other.contents)
                && picture.kind == other.kind
                && matches!(
                    picture.kind,
                    PictureKind::PngFileIcon | PictureKind::FileIcon
                )
            {
                return Err(MetadataError::RepeatedIcon(picture.kind));
            }
        }
        tag.extend_from_slice(&id);
        tag.extend_from_slice(&synchsafe_bytes(contents.len())?);
        tag.extend_from_slice(&[0; 2]);
        tag.extend_from_slice(&contents);
    }
    let size = synchsafe_bytes(tag.len() - ID3V2_HEADER_LEN)?;
    tag[ID3V2_HEADER_LEN - size.len()..ID3V2_HEADER_LEN].copy_from_slice(&size);
    Ok(tag)
}

/// Returns whether a tag can have two frames with these contents and the same identifier.
fn can_be_together(contents: &Id3v2Contents, other: &Id3v2Contents, id: [u8; 4]) -> bool {
    use Id3v2Contents::{DescribedText, DescribedUrl, LongText, Other, Text, Url};
    match (contents, other) {
        (Text(_), Text(_)) => false,
        (Url(url), Url(other)) => matches!(&id, b"WCOM" | b"WOAR") && url != other,
        (
            DescribedText { description, .. },
            DescribedText {
                description: other, ..
            },
        )
        | (
            DescribedUrl { description, .. },
            DescribedUrl {
                description: other, ..
            },
        )
        | (
            Id3v2Contents::Picture(Picture { description, .. }),
            Id3v2Contents::Picture(Picture {
                description: other, ..
            }),
        ) => description != other,
        (
            LongText {
                language,
                description,
                ..
            },
            LongText {
                language: other_language,
                description: other,
                ..
            },
        ) => (language, description) != (other_language, other),
        (Other(contents), Other(other)) => {
            contents != other
                && !UNIQUE_IDS.contains(&&id)
                && key(id, contents).is_none_or(|bytes| Some(bytes) != key(id, other))
        }
        // Frames with the same identifier have the same kind of contents.
        _ => false,
    }
}

/// Returns the part of the contents of a frame that must be different in others, or `None` if this is
/// unknown.
fn key(id: [u8; 4], contents: &[u8]) -> Option<&[u8]> {
    let until_null = |bytes: &'_ [u8]| bytes.iter().position(|&byte| byte == 0);
    match &id {
        // The owner, the email address or the name.
        b"AENC" | b"ENCR" | b"GRID" | b"POPM" | b"RVA2" | b"UFID" => {
            contents.get(..until_null(contents)?)
        }
        // The first byte is the method.
        b"EQU2" => {
            let name = contents.get(1..)?;
            name.get(..until_null(name)?)
        }
        // The language is after the encoding.
        b"USER" => contents.get(1..4),
        _ => None,
    }
}

fn encode_contents(frame: &Id3v2Frame) -> Result<Vec<u8>, MetadataError> {
    let mut bytes = Vec::new();
    match (&frame.id, &frame.contents) {
        (b"TXXX", Id3v2Contents::DescribedText { description, texts }) if !texts.is_empty() => {
            let is_ascii = description.is_ascii() && texts.iter().all(|text| text.is_ascii());
            push_encoding(&mut bytes, is_ascii);
            push_terminated(&mut bytes, description)?;
            push_texts(&mut bytes, texts)?;
        }
        (b"WXXX", Id3v2Contents::DescribedUrl { description, url }) => {
            push_encoding(&mut bytes, description.is_ascii());
            push_terminated(&mut bytes, description)?;
            push_url(&mut bytes, url)?;
        }
        (
            b"COMM" | b"USLT",
            Id3v2Contents::LongText {
                language,
                description,
                text,
            },
        ) => {
            if !language.iter().all(u8::is_ascii_alphabetic) {
                return Err(MetadataError::InvalidLanguage(*language));
            }
            push_encoding(&mut bytes, description.is_ascii() && text.is_ascii());
            bytes.extend_from_slice(language);
            push_terminated(&mut bytes, description)?;
            for (index, line) in text.split('\n').enumerate() {
                if index > 0 {
                    bytes.push(b'\n');
                }
                push_text(&mut bytes, line)?;
            }
        }
        (b"APIC", Id3v2Contents::Picture(picture)) => push_picture(&mut bytes, picture)?,
        (b"TXXX" | b"WXXX" | b"COMM" | b"USLT" | b"APIC", _) => {
            return Err(MetadataError::InvalidContents(frame.id));
        }
        ([b'T', ..], Id3v2Contents::Text(texts)) if !texts.is_empty() => {
            push_encoding(&mut bytes, texts.iter().all(|text| text.is_ascii()));
            push_texts(&mut bytes, texts)?;
        }
        ([b'W', ..], Id3v2Contents::Url(url)) if !url.is_empty() => push_url(&mut bytes, url)?,
        ([b'T' | b'W', ..], _) => return Err(MetadataError::InvalidContents(frame.id)),
        (_, Id3v2Contents::Other(contents)) if !contents.is_empty() => {
            bytes.extend_from_slice(contents);
        }
        _ => return Err(MetadataError::InvalidContents(frame.id)),
    }
    Ok(bytes)
}

fn push_picture(bytes: &mut Vec<u8>, picture: &Picture) -> Result<(), MetadataError> {
    let kind = picture.kind.to_number()?;
    let media_type = match &picture.source {
        PictureSource::Image { media_type, .. } => {
            let is_printable = media_type.bytes().all(|byte| matches!(byte, b' '..=b'~'));
            if !is_printable || media_type == URI_MEDIA_TYPE {
                return Err(MetadataError::InvalidMediaType(media_type.clone()));
            }
            if picture.kind == PictureKind::PngFileIcon && media_type != "image/png" {
                return Err(MetadataError::IconNotPng(media_type.clone()));
            }
            media_type
        }
        PictureSource::Uri(_) => URI_MEDIA_TYPE,
    };
    push_encoding(bytes, picture.description.is_ascii());
    bytes.extend_from_slice(media_type.as_bytes());
    bytes.extend_from_slice(&[0, kind]);
    push_terminated(bytes, &picture.description)?;
    match &picture.source {
        PictureSource::Image { data, .. } => bytes.extend_from_slice(data),
        PictureSource::Uri(uri) => push_url(bytes, uri)?,
    }
    Ok(())
}

/// Adds the number of ISO 8859-1, which every program can read, or of UTF-8.
fn push_encoding(bytes: &mut Vec<u8>, is_ascii: bool) {
    bytes.push(if is_ascii { 0 } else { 3 });
}

fn push_text(bytes: &mut Vec<u8>, text: &str) -> Result<(), MetadataError> {
    if text.chars().any(|character| character < ' ') {
        return Err(MetadataError::ControlCharacter(text.into()));
    }
    bytes.extend_from_slice(text.as_bytes());
    Ok(())
}

fn push_terminated(bytes: &mut Vec<u8>, text: &str) -> Result<(), MetadataError> {
    push_text(bytes, text)?;
    bytes.push(0);
    Ok(())
}

/// Adds texts with null characters between them.
fn push_texts(bytes: &mut Vec<u8>, texts: &[String]) -> Result<(), MetadataError> {
    for (index, text) in texts.iter().enumerate() {
        if index > 0 {
            bytes.push(0);
        }
        push_text(bytes, text)?;
    }
    // Without its end, an empty text after others would look like the end of the one before.
    if texts.len() > 1 && texts.last().is_some_and(String::is_empty) {
        bytes.push(0);
    }
    Ok(())
}

/// Adds a URL, whose encoding is always ISO 8859-1.
fn push_url(bytes: &mut Vec<u8>, url: &str) -> Result<(), MetadataError> {
    for character in url.chars() {
        match u8::try_from(character) {
            Ok(byte) if byte >= b' ' => bytes.push(byte),
            _ => return Err(MetadataError::InvalidUrl(url.into())),
        }
    }
    Ok(())
}

/// Returns a size with seven bits in each byte.
fn synchsafe_bytes(size: usize) -> Result<[u8; 4], MetadataError> {
    if size >= SIZE_LIMIT {
        return Err(MetadataError::TooLong);
    }
    Ok([21, 14, 7, 0].map(|shift| (size >> shift) as u8 & 0x7F))
}
