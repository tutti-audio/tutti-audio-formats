//! Options for encoding a file.

use alloc::string::String;
use alloc::vec::Vec;

use tutti_buffers::AudioBuf;

use crate::comment_header::is_valid_name;
use crate::{CommentField, EncodeError, Quality};

/// An error returned when a file cannot store a comment field.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MetadataError {
    /// The name of the field has a character that is `=`, `~` or not printable ASCII.
    #[error("the name {0:?} has a character that is `=`, `~` or not printable ASCII")]
    InvalidFieldName(String),
    /// The fields, or one of them, need a number that is larger than a file can store.
    #[error("the comment fields are too long")]
    TooLong,
}

/// The encoded comment fields.
#[derive(Clone, Debug, Default)]
pub(crate) struct EncodedFields {
    pub(crate) count: u32,
    /// The fields, each with its length.
    pub(crate) bytes: Vec<u8>,
}

/// Options for encoding an Ogg Vorbis file, such as its comments.
///
/// # Examples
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
    /// Returns an error if a name is invalid, or if there are 2^32 fields or more, or a field has
    /// 4 GiB or more. The options are then unchanged.
    pub fn comment_fields(&mut self, fields: &[CommentField]) -> Result<&mut Self, MetadataError> {
        let count = u32::try_from(fields.len()).map_err(|_| MetadataError::TooLong)?;
        let mut bytes = Vec::new();
        for CommentField { name, contents } in fields {
            if !is_valid_name(name) {
                return Err(MetadataError::InvalidFieldName(name.clone()));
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

    /// Encodes a buffer as an Ogg Vorbis file with these options.
    ///
    /// The samples are the same as those of a file that [`encode`](crate::encode) returns for the
    /// same quality.
    ///
    /// # Errors
    ///
    /// Returns an error if a Vorbis file cannot represent the channel map or sample rate of `audio`,
    /// or if a sample is not a number from -1024 to 1024.
    pub fn encode(&self, audio: &AudioBuf<f32>) -> Result<Vec<u8>, EncodeError> {
        crate::encoder::encode_with(audio, self.quality, &self.fields)
    }
}
