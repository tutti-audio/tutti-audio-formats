//! Options for encoding a FLAC file.

use alloc::string::String;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use std::io::{Seek, Write};

use tutti_buffers::{AudioBuf, SignalSpec};

use crate::metadata::SPEAKER_MASK_FIELD;
use crate::vorbis_comment::is_valid_name;
use crate::{
    CommentField, CompressionLevel, CueSheet, EncodeError, Encoder, FlacSample, Picture,
    PictureKind, PictureSource, SpecError,
};
#[cfg(feature = "std")]
use crate::{WriteError, Writer};

/// The maximum size of the contents of a metadata block, which is stored in 24 bits.
const MAX_BLOCK_LEN: usize = (1 << 24) - 1;
/// The space in a Vorbis comment for the name of the encoder, the number of fields and the speaker
/// mask, in bytes.
const RESERVED_COMMENT_LEN: usize = 256;

/// An error returned when a FLAC file cannot store metadata, such as a comment field or a picture.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MetadataError {
    /// The name of a comment field has a character that is `=` or not printable ASCII.
    #[error("the name {0:?} has a character that is `=` or not printable ASCII")]
    InvalidFieldName(String),
    /// The field is reserved for the speakers, which the encoder stores itself.
    #[error("the field `{SPEAKER_MASK_FIELD}` is reserved for the channel map")]
    ReservedField,
    /// The media type of a picture is empty, has a character that is not printable ASCII, or is
    /// `-->`, which stands for a URI.
    #[error("{0:?} is not a media type")]
    InvalidMediaType(String),
    /// A [`PngFileIcon`](PictureKind::PngFileIcon) has this media type, instead of `image/png`.
    #[error("the icon has the media type {0:?} instead of `image/png`")]
    IconNotPng(String),
    /// A picture has the kind [`Reserved`](PictureKind::Reserved) with this number.
    #[error("a picture of the kind `Reserved({0})` cannot be encoded")]
    ReservedPictureKind(u32),
    /// The file already has an icon of this kind.
    #[error("the file already has a picture of the kind {0:?}")]
    RepeatedIcon(PictureKind),
    /// The specification does not allow this cue sheet, for the given reason.
    #[error("the cue sheet is invalid: {0}")]
    InvalidCueSheet(&'static str),
    /// The comment fields or the picture are larger than a metadata block can be.
    #[error("the metadata has {len} bytes, but the maximum is {max_len}")]
    TooLong {
        /// The size of the metadata, in bytes.
        len: usize,
        /// The maximum size, in bytes.
        max_len: usize,
    },
}

/// The encoded metadata for a file, without the block headers.
#[derive(Clone, Debug, Default)]
pub(crate) struct EncodedMetadata {
    pub(crate) field_count: u32,
    /// The comment fields, each with its length.
    pub(crate) fields: Vec<u8>,
    /// The contents of the cue sheet blocks.
    pub(crate) cue_sheets: Vec<Vec<u8>>,
    /// The contents of the picture blocks.
    pub(crate) pictures: Vec<Vec<u8>>,
}

/// Settings for a new FLAC file: how hard to compress, and what to store beside the audio.
///
/// The texts and pictures (the *metadata*) come before the samples in the file, so set them before
/// encoding starts.
///
/// # Examples
///
/// Storing a title, an artist and a cover, and reading them back:
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_flac::{CommentField, Decoder, EncoderOptions, Picture, PictureKind, SliceReader};
/// use tutti_units::SampleRate;
///
/// # let image = [0u8; 10];
/// let mut options = EncoderOptions::new();
/// options
///     .comment_fields(&[
///         CommentField::new("TITLE", "Morning"),
///         CommentField::new("ARTIST", "Ada"),
///     ])?
///     .picture(&Picture::new(PictureKind::FrontCover, "image/png", image))?;
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[100i16, -200, 300]);
/// let file = options.encode(&audio)?;
///
/// let mut decoder = Decoder::new(SliceReader::new(&file))?;
/// let comment = decoder.vorbis_comment()?.ok_or("the file has no comment")?;
/// assert_eq!(comment.get("title"), Some("Morning"));
/// assert_eq!(decoder.pictures()?.len(), 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct EncoderOptions {
    level: CompressionLevel,
    metadata: EncodedMetadata,
    /// The icons that a file can have only once.
    icons: Vec<PictureKind>,
}

impl EncoderOptions {
    /// Creates options with the default compression level and no metadata.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets how hard the encoder compresses.
    ///
    /// # Examples
    ///
    /// The level changes the size of the file, never the samples:
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_flac::{CompressionLevel, EncoderOptions};
    /// use tutti_units::SampleRate;
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[100i16, -200, 300]);
    /// let file = EncoderOptions::new()
    ///     .compression_level(CompressionLevel::Best)
    ///     .encode(&audio)?;
    /// assert_eq!(tutti_flac::decode(&file)?, audio.into());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn compression_level(&mut self, level: CompressionLevel) -> &mut Self {
        self.level = level;
        self
    }

    /// Sets the comment fields, replacing those of an earlier call.
    ///
    /// The file states this crate as the program that created it.
    ///
    /// # Errors
    ///
    /// Returns an error if a name is invalid or reserved, or if the fields have more than about
    /// 16 MiB. The options are then unchanged.
    ///
    /// # Examples
    ///
    /// A name cannot contain `=`, which separates it from the text:
    ///
    /// ```
    /// use tutti_flac::{CommentField, EncoderOptions, MetadataError};
    ///
    /// let mut options = EncoderOptions::new();
    /// options.comment_fields(&[CommentField::new("TITLE", "A=B")])?; // `=` in the text is fine
    ///
    /// let error = options.comment_fields(&[CommentField::new("A=B", "x")]).unwrap_err();
    /// assert_eq!(error, MetadataError::InvalidFieldName("A=B".into()));
    /// # Ok::<(), MetadataError>(())
    /// ```
    pub fn comment_fields(&mut self, fields: &[CommentField]) -> Result<&mut Self, MetadataError> {
        let mut len = 0usize;
        for CommentField { name, contents } in fields {
            if !is_valid_name(name) {
                return Err(MetadataError::InvalidFieldName(name.clone()));
            }
            if name.eq_ignore_ascii_case(SPEAKER_MASK_FIELD) {
                return Err(MetadataError::ReservedField);
            }
            // The length of the field, the name, `=` and the contents.
            len = len.saturating_add(4 + name.len() + 1 + contents.len());
        }
        check_len(len, MAX_BLOCK_LEN - RESERVED_COMMENT_LEN)?;
        let mut encoded = Vec::with_capacity(len);
        for CommentField { name, contents } in fields {
            encoded.extend_from_slice(&((name.len() + 1 + contents.len()) as u32).to_le_bytes());
            encoded.extend_from_slice(name.as_bytes());
            encoded.push(b'=');
            encoded.extend_from_slice(contents.as_bytes());
        }
        // Each field has at least 4 bytes, so their number fits.
        self.metadata.field_count = fields.len() as u32;
        self.metadata.fields = encoded;
        Ok(self)
    }

    /// Adds a cue sheet (a list of tracks), after those of earlier calls.
    ///
    /// The positions are not compared with the length of the audio, which is not known yet.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::InvalidCueSheet`] if the specification does not allow the cue
    /// sheet. For a CD, for example, all positions must be multiples of 588 frames, and the lead-in
    /// must be at least two seconds long. The options are then unchanged.
    ///
    /// # Examples
    ///
    /// Marking two tracks in one file:
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_flac::{CueSheet, CueTrack, Decoder, EncoderOptions, SliceReader};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0i16; 1000]);
    /// let tracks = [CueTrack::new(1, Frame::ZERO), CueTrack::new(2, Frame::new(600))];
    /// let cue_sheet = CueSheet::new(tracks, Frame::new(1000));
    /// let file = EncoderOptions::new().cue_sheet(&cue_sheet)?.encode(&audio)?;
    ///
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// assert_eq!(decoder.cue_sheets()?, [cue_sheet]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn cue_sheet(&mut self, cue_sheet: &CueSheet) -> Result<&mut Self, MetadataError> {
        self.metadata.cue_sheets.push(cue_sheet.encode()?);
        Ok(self)
    }

    /// Adds a picture, after those of earlier calls.
    ///
    /// The image is not read, so its size and other properties are not checked.
    ///
    /// # Errors
    ///
    /// Returns an error if the media type is invalid or does not fit the kind, if the kind is
    /// reserved, if there is already an icon of the same kind, or if the picture has more than
    /// about 16 MiB. The options are then unchanged.
    ///
    /// # Examples
    ///
    /// The small icon of a file must be a PNG image:
    ///
    /// ```
    /// use tutti_flac::{EncoderOptions, MetadataError, Picture, PictureKind};
    ///
    /// # let image = [0u8; 10];
    /// let icon = Picture::new(PictureKind::PngFileIcon, "image/jpeg", image);
    /// let error = EncoderOptions::new().picture(&icon).unwrap_err();
    /// assert_eq!(error, MetadataError::IconNotPng("image/jpeg".into()));
    /// ```
    pub fn picture(&mut self, picture: &Picture) -> Result<&mut Self, MetadataError> {
        let kind = picture.kind;
        if let PictureKind::Reserved(number) = kind {
            return Err(MetadataError::ReservedPictureKind(number));
        }
        let data = match &picture.source {
            PictureSource::Image { media_type, data } => {
                let is_valid = media_type.bytes().all(|byte| matches!(byte, b' '..=b'~'));
                if !is_valid || media_type.is_empty() || media_type == PictureSource::URI_MEDIA_TYPE
                {
                    return Err(MetadataError::InvalidMediaType(media_type.clone()));
                }
                if kind == PictureKind::PngFileIcon && !media_type.eq_ignore_ascii_case("image/png")
                {
                    return Err(MetadataError::IconNotPng(media_type.clone()));
                }
                data.as_slice()
            }
            PictureSource::Uri(uri) => uri.as_bytes(),
        };
        let is_icon = matches!(kind, PictureKind::PngFileIcon | PictureKind::FileIcon);
        if self.icons.contains(&kind) {
            return Err(MetadataError::RepeatedIcon(kind));
        }
        // The kind, the properties, and three lengths.
        let len =
            8 * 4 + picture.source.media_type().len() + picture.description.len() + data.len();
        check_len(len, MAX_BLOCK_LEN)?;
        let encoded = picture.to_block(data).ok_or(MetadataError::TooLong {
            len,
            max_len: MAX_BLOCK_LEN,
        })?;
        self.metadata.pictures.push(encoded);
        if is_icon {
            self.icons.push(kind);
        }
        Ok(self)
    }

    /// Creates an encoder with these options.
    ///
    /// # Errors
    ///
    /// Returns an error if a FLAC file cannot represent `spec` exactly.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_flac::{CompressionLevel, Encoder, EncoderOptions};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut options = EncoderOptions::new();
    /// options.compression_level(CompressionLevel::Fast);
    /// let encoder: Encoder<i16> = options.encoder(spec)?;
    /// # Ok::<(), tutti_flac::SpecError>(())
    /// ```
    pub fn encoder<S: FlacSample>(&self, spec: SignalSpec) -> Result<Encoder<S>, SpecError> {
        Encoder::with_metadata(spec, self.level, self.metadata.clone())
    }

    /// Creates a writer for a new file with these options, and writes the initial header.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if a FLAC file cannot represent `spec` exactly, or
    /// [`WriteError::Io`] if the header cannot be written.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_flac::{CommentField, EncoderOptions, Writer};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut options = EncoderOptions::new();
    /// options.comment_fields(&[CommentField::new("TITLE", "Morning")])?;
    /// let file = Cursor::new(Vec::new()); // or a `std::fs::File`
    /// let writer: Writer<_, i16> = options.writer(file, spec)?;
    /// writer.finish()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "std")]
    pub fn writer<W: Write + Seek, S: FlacSample>(
        &self,
        writer: W,
        spec: SignalSpec,
    ) -> Result<Writer<W, S>, WriteError> {
        Writer::with_encoder(writer, self.encoder(spec)?)
    }

    /// Encodes a buffer as a FLAC file with these options.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::Spec`] if a FLAC file cannot represent the channel map or sample rate
    /// of `audio`.
    ///
    /// See [`EncoderOptions`](Self#examples) for an example.
    pub fn encode<S: FlacSample>(&self, audio: &AudioBuf<S>) -> Result<Vec<u8>, EncodeError> {
        crate::file::encode_with(self.encoder(audio.spec())?, audio)
    }
}

fn check_len(len: usize, max_len: usize) -> Result<(), MetadataError> {
    if len > max_len {
        return Err(MetadataError::TooLong { len, max_len });
    }
    Ok(())
}
