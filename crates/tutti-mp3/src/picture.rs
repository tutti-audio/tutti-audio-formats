//! The pictures in an ID3v2 tag.

use alloc::string::String;
use alloc::vec::Vec;

use tutti_audio_file::{PictureKind, PictureSource};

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

impl Picture {
    /// Creates a picture from an image file, without a description.
    ///
    /// `media_type` is the type of the image, such as `image/png`.
    #[must_use]
    pub fn new(kind: PictureKind, media_type: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            kind,
            description: String::new(),
            source: PictureSource::Image {
                media_type: media_type.into(),
                data: data.into(),
            },
        }
    }
}
