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
    ///
    /// # Examples
    ///
    /// Storing a cover in a file and reading it back:
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_mp3::{Decoder, EncoderOptions, Id3v2Frame, Picture, PictureKind, SliceReader};
    /// use tutti_units::SampleRate;
    ///
    /// # let image = b"\x89PNG\r\n\x1A\n";
    /// let cover = Picture::new(PictureKind::FrontCover, "image/png", image);
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    /// let file = EncoderOptions::new()
    ///     .id3v2_frames(&[Id3v2Frame::picture(cover.clone())])?
    ///     .encode(&audio)?;
    ///
    /// let tag = Decoder::new(SliceReader::new(&file))?.id3v2_tag()?.ok_or("no tag")?;
    /// assert!(tag.pictures().eq([&cover]));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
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
