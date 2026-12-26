//! Options for encoding a file.

use alloc::string::String;
use alloc::vec::Vec;

#[cfg(feature = "std")]
use std::io::Write;

use tutti_buffers::{AudioBuf, SignalSpec};

#[cfg(feature = "std")]
use crate::Writer;
use crate::comment_header::is_valid_name;
use crate::picture::PICTURE_FIELD;
use crate::{
    CommentField, EncodeError, Encoder, Picture, PictureKind, Quality, SpecError, picture,
};

/// An error returned when a file cannot store a comment field or a picture.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MetadataError {
    /// The name of the field has a character that is `=`, `~` or not printable ASCII.
    #[error("the name {0:?} has a character that is `=`, `~` or not printable ASCII")]
    InvalidFieldName(String),
    /// A picture has a media type that the format does not allow.
    #[error("the media type {0:?} is not `image/png`, `image/jpeg`, `image/` or empty")]
    InvalidMediaType(String),
    /// A [`PngFileIcon`](PictureKind::PngFileIcon) has this media type, instead of `image/png`.
    #[error("the icon has the media type {0:?} instead of `image/png`")]
    IconNotPng(String),
    /// A picture has the kind [`Reserved`](PictureKind::Reserved) with this number.
    #[error("a picture of the kind `Reserved({0})` cannot be encoded")]
    ReservedPictureKind(u32),
    /// The URI of a picture has a character after U+00FF.
    #[error("the URI {0:?} has a character after U+00FF")]
    InvalidUri(String),
    /// The fields have several icons of this kind.
    #[error("there are several pictures of the kind {0:?}")]
    RepeatedIcon(PictureKind),
    /// The number of fields, or the size of a field, picture or description, is larger than a file
    /// can store.
    #[error("the metadata is too long")]
    TooLong,
}

/// The encoded comment fields.
#[derive(Clone, Debug, Default)]
pub(crate) struct EncodedFields {
    pub(crate) count: u32,
    /// The fields, each with its length.
    pub(crate) bytes: Vec<u8>,
}

/// Settings for a new Ogg Vorbis file: its quality, and the texts to store beside the audio.
///
/// # Examples
///
/// Writing a file with a title and an artist, and reading the title back:
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::SampleRate;
/// use tutti_vorbis::{CommentField, Decoder, EncoderOptions, Quality, SliceReader};
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
/// let file = EncoderOptions::new()
///     .quality(Quality::MAX)
///     .comment_fields(&[
///         CommentField::new("TITLE", "Morning"),
///         CommentField::new("ARTIST", "Ada"),
///     ])?
///     .encode(&audio)?;
///
/// let mut decoder = Decoder::new(SliceReader::new(&file))?;
/// assert_eq!(decoder.comment_header()?.get("title"), Some("Morning"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct EncoderOptions {
    quality: Quality,
    fields: EncodedFields,
}

impl EncoderOptions {
    /// Creates options with the default quality and no comments.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the quality.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vorbis::{EncoderOptions, Quality};
    ///
    /// let mut options = EncoderOptions::new();
    /// options.quality(Quality::MIN); // the smallest files
    /// ```
    pub fn quality(&mut self, quality: Quality) -> &mut Self {
        self.quality = quality;
        self
    }

    /// Sets the comment fields, replacing those of an earlier call.
    ///
    /// The file states this crate as the program that encoded it.
    ///
    /// # Errors
    ///
    /// Returns an error if a name is invalid, if two pictures have the kind
    /// [`PngFileIcon`](PictureKind::PngFileIcon) or two have [`FileIcon`](PictureKind::FileIcon),
    /// if there are 2^32 fields or more, or if a field has 4 GiB or more. The options are then
    /// unchanged.
    ///
    /// # Examples
    ///
    /// A name cannot contain `=`, which separates it from the text:
    ///
    /// ```
    /// use tutti_vorbis::{CommentField, EncoderOptions, MetadataError};
    ///
    /// let mut options = EncoderOptions::new();
    /// options.comment_fields(&[CommentField::new("TITLE", "A=B")])?; // `=` in the text is fine
    ///
    /// let error = options.comment_fields(&[CommentField::new("A=B", "x")]).unwrap_err();
    /// assert_eq!(error, MetadataError::InvalidFieldName("A=B".into()));
    /// # Ok::<(), MetadataError>(())
    /// ```
    pub fn comment_fields(&mut self, fields: &[CommentField]) -> Result<&mut Self, MetadataError> {
        let count = u32::try_from(fields.len()).map_err(|_| MetadataError::TooLong)?;
        let mut bytes = Vec::new();
        let mut icons = Vec::new();
        for CommentField { name, contents } in fields {
            if !is_valid_name(name) {
                return Err(MetadataError::InvalidFieldName(name.clone()));
            }
            if name.eq_ignore_ascii_case(PICTURE_FIELD)
                && let Ok(Picture { kind, .. }) = picture::parse(contents)
                && matches!(kind, PictureKind::PngFileIcon | PictureKind::FileIcon)
            {
                if icons.contains(&kind) {
                    return Err(MetadataError::RepeatedIcon(kind));
                }
                icons.push(kind);
            }
            let len = name.len() as u64 + 1 + contents.len() as u64;
            let len = u32::try_from(len).map_err(|_| MetadataError::TooLong)?;
            bytes.extend_from_slice(&len.to_le_bytes());
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(b'=');
            bytes.extend_from_slice(contents.as_bytes());
        }
        self.fields = EncodedFields { count, bytes };
        Ok(self)
    }

    /// Creates an encoder with these options.
    ///
    /// # Errors
    ///
    /// Returns an error if a Vorbis file cannot represent `spec`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_units::SampleRate;
    /// use tutti_vorbis::EncoderOptions;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let encoder = EncoderOptions::new().encoder(spec)?;
    /// # Ok::<(), tutti_vorbis::SpecError>(())
    /// ```
    pub fn encoder(&self, spec: SignalSpec) -> Result<Encoder, SpecError> {
        Encoder::with_fields(spec, self.quality, self.fields.clone())
    }

    /// Creates a writer with these options.
    ///
    /// # Errors
    ///
    /// Returns an error if a Vorbis file cannot represent `spec`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_units::SampleRate;
    /// use tutti_vorbis::{CommentField, EncoderOptions};
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut options = EncoderOptions::new();
    /// options.comment_fields(&[CommentField::new("TITLE", "Morning")])?;
    /// let file = Vec::new(); // or a `std::fs::File`
    /// options.writer(file, spec)?.finish()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn writer<W: Write>(&self, writer: W, spec: SignalSpec) -> Result<Writer<W>, SpecError> {
        Ok(Writer::with_encoder(writer, self.encoder(spec)?))
    }

    /// Encodes a buffer as an Ogg Vorbis file with these options.
    ///
    /// The samples are the same as those of a file that [`encode`](crate::encode) returns for the
    /// same quality.
    ///
    /// # Errors
    ///
    /// Returns an error if a Vorbis file cannot represent the channel map or sample rate of
    /// `audio`, or if a sample is not a number from -1024 to 1024.
    ///
    /// See [`EncoderOptions`](Self#examples) for an example.
    pub fn encode(&self, audio: &AudioBuf<f32>) -> Result<Vec<u8>, EncodeError> {
        crate::encoder::encode_with(audio, self.quality, self.fields.clone())
    }
}
