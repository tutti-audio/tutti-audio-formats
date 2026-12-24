//! The pictures in a FLAC file (RFC 9639, section 8.8).

use alloc::string::String;
use alloc::vec::Vec;

use crate::DecodeError;

/// The media type of a block that contains a URI instead of an image.
pub(crate) const URI_MEDIA_TYPE: &str = "-->";

/// A picture that belongs to the audio in a FLAC file, such as the cover of an album.
///
/// [`Decoder::pictures`](crate::Decoder::pictures) returns those of a file, and
/// `EncoderOptions::picture` stores them in a new one.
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
    /// This and the other properties are only informative. Use those of the image to display it.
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
        /// The media type, such as `image/png`.
        media_type: String,
        /// The image file.
        data: Vec<u8>,
    },
    /// The image is at this URI, which can be relative to that of the FLAC file.
    ///
    /// The specification requires applications to get the approval of the user before they retrieve
    /// an image from the network, or from another directory than that of the FLAC file.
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
    #[cfg(feature = "std")]
    pub(crate) fn to_number(self) -> Result<u32, crate::MetadataError> {
        if let Self::Reserved(number) = self {
            return Err(crate::MetadataError::ReservedPictureKind(number));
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

    /// Parses the contents of a metadata block.
    pub(crate) fn parse(mut block: &[u8]) -> Result<Self, DecodeError> {
        Self::parse_complete(&mut block).ok_or(DecodeError::InvalidData("a picture is incomplete"))
    }

    fn parse_complete(block: &mut &[u8]) -> Option<Self> {
        let kind = PictureKind::from_number(read_u32(block)?);
        let media_type = read_text(block)?;
        let description = read_text(block)?;
        let [width, height, color_depth, color_count] = [
            read_u32(block)?,
            read_u32(block)?,
            read_u32(block)?,
            read_u32(block)?,
        ];
        let data = read_bytes(block)?;
        let source = if media_type == URI_MEDIA_TYPE {
            PictureSource::Uri(String::from_utf8_lossy(data).into_owned())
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
