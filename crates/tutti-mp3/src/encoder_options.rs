//! Options for encoding a file.

use alloc::vec::Vec;
#[cfg(feature = "std")]
use std::io::{Seek, Write};

use tutti_buffers::{AudioBuf, SignalSpec};

use crate::id3v2_writer::encode_tag;
use crate::{BitRate, EncodeError, Encoder, Id3v2Frame, MetadataError, SpecError};
#[cfg(feature = "std")]
use crate::{WriteError, Writer};

/// Settings for a new MP3 file: its size for each second, and what to store beside the audio.
///
/// # Examples
///
/// Writing a file with a title and an artist, and reading the title back:
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_mp3::{BitRate, Decoder, EncoderOptions, Id3v2Frame, SliceReader};
/// use tutti_units::SampleRate;
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
/// let file = EncoderOptions::new()
///     .bit_rate(BitRate::Constant(192_000))
///     .id3v2_frames(&[
///         Id3v2Frame::text(*b"TIT2", "Morning"),
///         Id3v2Frame::text(*b"TPE1", "Ada"),
///     ])?
///     .encode(&audio)?;
///
/// let mut decoder = Decoder::new(SliceReader::new(&file))?;
/// let tag = decoder.id3v2_tag()?.unwrap();
/// assert_eq!(tag.text(*b"TIT2"), Some("Morning"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct EncoderOptions {
    bit_rate: Option<BitRate>,
    tag: Vec<u8>,
}

impl EncoderOptions {
    /// Creates options with the default bit rate and no tag.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the bit rate, the number of bits of file for each second of audio.
    ///
    /// The default is a constant 256000, or 160000 for sample rates below 32 kHz.
    ///
    /// # Examples
    ///
    /// Half the bit rate gives a smaller file of the same length:
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_mp3::{BitRate, EncoderOptions};
    /// use tutti_units::SampleRate;
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 48_000]);
    /// let small = EncoderOptions::new()
    ///     .bit_rate(BitRate::Constant(128_000))
    ///     .encode(&audio)?;
    /// // One second at 128 000 bits is 16 000 bytes, plus the header and the padding.
    /// assert!((16_000..18_000).contains(&small.len()));
    /// assert!(small.len() < tutti_mp3::encode(&audio)?.len());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn bit_rate(&mut self, bit_rate: BitRate) -> &mut Self {
        self.bit_rate = Some(bit_rate);
        self
    }

    /// Sets the frames of the ID3v2 tag, replacing those of an earlier call.
    ///
    /// The tag has the version 2.4. Without frames, the file has no tag.
    ///
    /// # Errors
    ///
    /// Returns an error if version 2.4 cannot store a frame, or two of them together. The options
    /// are then unchanged.
    ///
    /// # Examples
    ///
    /// Frames that version 2.4 replaced are refused:
    ///
    /// ```
    /// use tutti_mp3::{EncoderOptions, Id3v2Frame, MetadataError};
    ///
    /// let year = Id3v2Frame::text(*b"TYER", "1999"); // `TDRC` in version 2.4
    /// let error = EncoderOptions::new().id3v2_frames(&[year]).unwrap_err();
    /// assert_eq!(error, MetadataError::ReplacedFrame(*b"TYER"));
    /// ```
    pub fn id3v2_frames(&mut self, frames: &[Id3v2Frame]) -> Result<&mut Self, MetadataError> {
        self.tag = encode_tag(frames)?;
        Ok(self)
    }

    /// Creates an encoder with these options.
    ///
    /// # Errors
    ///
    /// Returns an error if an MP3 file cannot represent `spec`, or have the bit rate.
    ///
    /// # Examples
    ///
    /// Not every bit rate exists at every sample rate:
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_mp3::{BitRate, EncoderOptions, SpecError};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_22050);
    /// let error = EncoderOptions::new()
    ///     .bit_rate(BitRate::Constant(320_000))
    ///     .encoder(spec)
    ///     .unwrap_err();
    /// assert!(matches!(error, SpecError::UnsupportedBitRate { .. }));
    /// ```
    pub fn encoder(&self, spec: SignalSpec) -> Result<Encoder, SpecError> {
        Encoder::with_options(spec, self.bit_rate, self.tag.clone())
    }

    /// Creates a writer for a new file with these options, and writes the initial header.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if an MP3 file cannot represent `spec` or have the bit rate,
    /// or [`WriteError::Io`] if the header cannot be written.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_mp3::{BitRate, EncoderOptions, Quality};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let file = Cursor::new(Vec::new()); // or a `std::fs::File`
    /// let writer = EncoderOptions::new()
    ///     .bit_rate(BitRate::Variable(Quality::MAX))
    ///     .writer(file, spec)?;
    /// writer.finish()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn writer<W: Write + Seek>(
        &self,
        writer: W,
        spec: SignalSpec,
    ) -> Result<Writer<W>, WriteError> {
        Writer::with_encoder(writer, self.encoder(spec)?)
    }

    /// Encodes a buffer as an MP3 file with these options.
    ///
    /// # Errors
    ///
    /// Returns an error if an MP3 file cannot represent `audio` or have the bit rate, or if a
    /// sample is not a number from -1024 to 1024.
    ///
    /// See [`EncoderOptions`](Self#examples) for an example.
    pub fn encode(&self, audio: &AudioBuf<f32>) -> Result<Vec<u8>, EncodeError> {
        crate::encoder::encode_with(self.encoder(audio.spec())?, audio)
    }
}
