//! The pictures in an ID3v2 tag.

use alloc::string::String;
use alloc::vec::Vec;

/// The media type of a frame that contains a URI instead of an image.
pub(crate) const URI_MEDIA_TYPE: &str = "-->";

/// A picture that belongs to the audio in an MP3 file, such as the cover of an album.
///
/// [`Id3v2Tag::pictures`](crate::Id3v2Tag::pictures) returns those of a file.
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
        ///
        /// It is empty or `image/` if the program that wrote the tag did not know it. For a tag of
        /// version 2.2, it can also be a name with three characters.
        media_type: String,
        /// The image file.
        data: Vec<u8>,
    },
    /// The image is at this URI, which can be relative to that of the MP3 file.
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
    Reserved(u8),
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
    pub(crate) fn from_number(number: u8) -> Self {
        KINDS
            .get(usize::from(number))
            .copied()
            .unwrap_or(Self::Reserved(number))
    }
}
