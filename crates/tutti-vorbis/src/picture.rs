//! The pictures in a comment header.
//!
//! The format is described in <https://wiki.xiph.org/VorbisComment#METADATA_BLOCK_PICTURE>. It is
//! that of a FLAC file (RFC 9639, section 8.8), encoded as Base64 (RFC 4648, section 4).

use alloc::vec::Vec;

use crate::{
    CommentField, DecodeError, MetadataError, Picture, PictureKind, PictureSource, base64,
};

/// The name of the comment fields that contain pictures.
pub(crate) const PICTURE_FIELD: &str = "METADATA_BLOCK_PICTURE";
/// Parses the contents of a comment field.
pub(crate) fn parse(contents: &str) -> Result<Picture, DecodeError> {
    let block = base64::decode(contents)
        .ok_or(DecodeError::InvalidData("a picture is not valid Base64"))?;
    // The URI is encoded as ISO-8859-1, whose bytes are the first characters of Unicode.
    Picture::parse(&block, |uri| uri.iter().copied().map(char::from).collect())
        .ok_or(DecodeError::InvalidData("a picture is incomplete"))
}

/// Returns the contents of the block that a comment field stores.
fn to_block(picture: &Picture) -> Result<Vec<u8>, MetadataError> {
    if let PictureKind::Reserved(number) = picture.kind {
        return Err(MetadataError::ReservedPictureKind(number));
    }
    let block = match &picture.source {
        PictureSource::Image { media_type, data } => {
            if !matches!(
                media_type.as_str(),
                "" | "image/" | "image/png" | "image/jpeg"
            ) {
                return Err(MetadataError::InvalidMediaType(media_type.clone()));
            }
            if picture.kind == PictureKind::PngFileIcon && media_type != "image/png" {
                return Err(MetadataError::IconNotPng(media_type.clone()));
            }
            picture.to_block(data)
        }
        PictureSource::Uri(uri) => {
            let bytes: Result<Vec<u8>, _> = uri.chars().map(u8::try_from).collect();
            picture.to_block(&bytes.map_err(|_| MetadataError::InvalidUri(uri.clone()))?)
        }
    };
    block.ok_or(MetadataError::TooLong)
}

impl CommentField {
    /// Creates a field that contains a picture.
    ///
    /// The image is not read, so its size and other properties are not checked. The format requires
    /// them to be all correct, or all zero, and it allows only the media types `image/png`,
    /// `image/jpeg`, `image/` and an empty one. The last two mean that the type is not stated.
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
        let block = to_block(picture)?;
        Ok(Self::new(PICTURE_FIELD, base64::encode(&block)))
    }
}
