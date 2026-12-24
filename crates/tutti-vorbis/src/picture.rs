//! The pictures in a comment header.
//!
//! The format is described in <https://wiki.xiph.org/VorbisComment#METADATA_BLOCK_PICTURE>. It is
//! that of a FLAC file (RFC 9639, section 8.8), encoded as Base64 (RFC 4648, section 4).

use alloc::string::String;
use alloc::vec::Vec;

use crate::{CommentField, DecodeError, MetadataError, base64};

/// The name of the comment fields that contain pictures.
pub(crate) const PICTURE_FIELD: &str = "METADATA_BLOCK_PICTURE";
/// The media type of a picture that contains a URI instead of an image.
const URI_MEDIA_TYPE: &str = "-->";

/// A picture that belongs to the audio in a Vorbis file, such as the cover of an album.
///
/// Pictures are stored as text in comment fields. [`CommentHeader::pictures`] returns those of a
/// file, and [`CommentField::from_picture`] creates a field for a new one.
///
/// [`CommentHeader::pictures`]: crate::CommentHeader::pictures
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct Picture {
    /// What the picture shows.
    pub kind: PictureKind,
    /// A description, which can be empty.
    pub description: String,
    /// The width in pixels, or zero if it is unknown.
    ///
    /// This and the other three properties are only informative. Use those of the image to display
    /// it. The specification requires them to be all correct, or all zero.
    pub width: u32,
    /// The height in pixels, or zero if it is unknown.
    pub height: u32,
    /// The number of bits per pixel, or zero if it is unknown.
    pub color_depth: u32,
    /// The number of colors in the palette, or zero if the image has none or it is unknown.
    pub color_count: u32,
    /// The image, or where it is.
    pub source: PictureSource,
}

/// The image of a [`Picture`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the format defines no other sources"
)]
pub enum PictureSource {
    /// The image is in the file.
    Image {
        /// The media type, which is `image/png`, `image/jpeg`, `image/`, or empty.
        ///
        /// The last two mean that the type of the image is not stated. Some files have other types,
        /// but they cannot be encoded.
        media_type: String,
        /// The image file.
        data: Vec<u8>,
    },
    /// The image is at this URI, which can be relative to that of the Vorbis file.
    ///
    /// A URI with characters after U+00FF cannot be encoded. The specification requires applications to get the
    /// approval of the user before they retrieve an image from the network.
    Uri(String),
}

/// What a [`Picture`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PictureKind {
    /// Something else.
    Other,
    /// A PNG icon of 32 × 32 pixels for the file. There can be only one.
    PngFileIcon,
    /// An icon for the file. There can be only one.
    FileIcon,
    /// The front cover.
    FrontCover,
    /// The back cover.
    BackCover,
    /// A page of the liner notes.
    LinerNotes,
    /// The label of the medium, such as a CD.
    MediaLabel,
    /// The lead artist, lead performer or soloist.
    LeadArtist,
    /// An artist or performer.
    Artist,
    /// The conductor.
    Conductor,
    /// The band or orchestra.
    Band,
    /// The composer.
    Composer,
    /// The lyricist.
    Lyricist,
    /// The location of the recording.
    RecordingLocation,
    /// A scene during the recording.
    DuringRecording,
    /// A scene during the performance.
    DuringPerformance,
    /// An image from a video.
    VideoCapture,
    /// A bright colored fish.
    ///
    /// The specification discourages applications from offering this kind to users.
    BrightColoredFish,
    /// An illustration.
    Illustration,
    /// The logo of the band or artist.
    ArtistLogo,
    /// The logo of the publisher or studio.
    PublisherLogo,
    /// A number that the specification does not define.
    ///
    /// Decoders return it, but it cannot be encoded.
    Reserved(u32),
}

/// The defined kinds, in the order of their numbers.
const KINDS: [PictureKind; 21] = [
    PictureKind::Other,
    PictureKind::PngFileIcon,
    PictureKind::FileIcon,
    PictureKind::FrontCover,
    PictureKind::BackCover,
    PictureKind::LinerNotes,
    PictureKind::MediaLabel,
    PictureKind::LeadArtist,
    PictureKind::Artist,
    PictureKind::Conductor,
    PictureKind::Band,
    PictureKind::Composer,
    PictureKind::Lyricist,
    PictureKind::RecordingLocation,
    PictureKind::DuringRecording,
    PictureKind::DuringPerformance,
    PictureKind::VideoCapture,
    PictureKind::BrightColoredFish,
    PictureKind::Illustration,
    PictureKind::ArtistLogo,
    PictureKind::PublisherLogo,
];

impl PictureKind {
    fn from_number(number: u32) -> Self {
        usize::try_from(number)
            .ok()
            .and_then(|index| KINDS.get(index).copied())
            .unwrap_or(Self::Reserved(number))
    }

    /// Returns the number of a kind that the specification defines.
    fn to_number(self) -> Result<u32, MetadataError> {
        if let Self::Reserved(number) = self {
            return Err(MetadataError::ReservedPictureKind(number));
        }
        Ok(KINDS.iter().take_while(|&&kind| kind != self).count() as u32)
    }
}

impl Picture {
    /// Creates a picture from an image file, without a description and properties.
    ///
    /// `media_type` is the type of the image, such as `image/png`.
    #[must_use]
    pub fn new(kind: PictureKind, media_type: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            kind,
            description: String::new(),
            width: 0,
            height: 0,
            color_depth: 0,
            color_count: 0,
            source: PictureSource::Image {
                media_type: media_type.into(),
                data: data.into(),
            },
        }
    }

    /// Parses the contents of a comment field.
    pub(crate) fn parse(contents: &str) -> Result<Self, DecodeError> {
        let bytes = base64::decode(contents)
            .ok_or(DecodeError::InvalidData("a picture is not valid Base64"))?;
        Self::parse_bytes(&bytes).ok_or(DecodeError::InvalidData("a picture is incomplete"))
    }

    fn parse_bytes(mut bytes: &[u8]) -> Option<Self> {
        let kind = PictureKind::from_number(read_u32(&mut bytes)?);
        let media_type = read_text(&mut bytes)?;
        let description = read_text(&mut bytes)?;
        let [width, height, color_depth, color_count] = [
            read_u32(&mut bytes)?,
            read_u32(&mut bytes)?,
            read_u32(&mut bytes)?,
            read_u32(&mut bytes)?,
        ];
        let data = read_bytes(&mut bytes)?;
        let source = if media_type == URI_MEDIA_TYPE {
            // The URI is encoded as ISO-8859-1, whose bytes are the first characters of Unicode.
            PictureSource::Uri(data.iter().copied().map(char::from).collect())
        } else {
            PictureSource::Image {
                media_type,
                data: data.to_vec(),
            }
        };
        Some(Self {
            kind,
            description,
            width,
            height,
            color_depth,
            color_count,
            source,
        })
    }

    fn to_bytes(&self) -> Result<Vec<u8>, MetadataError> {
        let number = self.kind.to_number()?;
        let uri;
        let (media_type, data) = match &self.source {
            PictureSource::Image { media_type, data } => {
                if !matches!(
                    media_type.as_str(),
                    "" | "image/" | "image/png" | "image/jpeg"
                ) {
                    return Err(MetadataError::InvalidMediaType(media_type.clone()));
                }
                if self.kind == PictureKind::PngFileIcon && media_type != "image/png" {
                    return Err(MetadataError::IconNotPng(media_type.clone()));
                }
                (media_type.as_str(), data.as_slice())
            }
            PictureSource::Uri(text) => {
                let bytes: Result<Vec<u8>, _> = text.chars().map(u8::try_from).collect();
                uri = bytes.map_err(|_| MetadataError::InvalidUri(text.clone()))?;
                (URI_MEDIA_TYPE, uri.as_slice())
            }
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&number.to_be_bytes());
        push_with_len(&mut bytes, media_type.as_bytes())?;
        push_with_len(&mut bytes, self.description.as_bytes())?;
        for property in [self.width, self.height, self.color_depth, self.color_count] {
            bytes.extend_from_slice(&property.to_be_bytes());
        }
        push_with_len(&mut bytes, data)?;
        Ok(bytes)
    }
}

impl CommentField {
    /// Creates a field that contains a picture.
    ///
    /// The image is not read, so its size and other properties are not checked.
    ///
    /// # Errors
    ///
    /// Returns an error if the media type is not one that the format allows or does not fit the
    /// kind, if the kind is reserved, if the URI has a character after U+00FF, or if the image or
    /// the description has 4 GiB or more.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_units::SampleRate;
    /// use tutti_vorbis::{CommentField, Decoder, EncoderOptions, Picture, PictureKind, SliceReader};
    ///
    /// # let image = b"\x89PNG\r\n\x1A\n";
    /// let picture = Picture::new(PictureKind::FrontCover, "image/png", image);
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    /// let file = EncoderOptions::new()
    ///     .comment_fields(&[
    ///         CommentField::new("TITLE", "Morning"),
    ///         CommentField::from_picture(&picture)?,
    ///     ])?
    ///     .encode(&audio)?;
    ///
    /// let comments = Decoder::new(SliceReader::new(&file))?.comment_header()?;
    /// assert_eq!(comments.pictures().next().unwrap()?, picture);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_picture(picture: &Picture) -> Result<Self, MetadataError> {
        let bytes = picture.to_bytes()?;
        Ok(Self::new(PICTURE_FIELD, base64::encode(&bytes)))
    }
}

fn push_with_len(bytes: &mut Vec<u8>, contents: &[u8]) -> Result<(), MetadataError> {
    let len = u32::try_from(contents.len()).map_err(|_| MetadataError::TooLong)?;
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(contents);
    Ok(())
}

fn read_text(bytes: &mut &[u8]) -> Option<String> {
    read_bytes(bytes).map(|text| String::from_utf8_lossy(text).into_owned())
}

/// Reads a length, and as many bytes.
fn read_bytes<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = read_u32(bytes)?;
    bytes.split_off(..usize::try_from(len).ok()?)
}

fn read_u32(bytes: &mut &[u8]) -> Option<u32> {
    let (value, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(u32::from_be_bytes(*value))
}
