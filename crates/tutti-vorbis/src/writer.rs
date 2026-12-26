//! Writing of a file in blocks.

use alloc::vec::Vec;
use std::io::{self, Write};

use tutti_buffers::{Interleaved, SignalSpec};
use tutti_units::Frame;

use crate::{EncodeError, Encoder, Quality, SpecError};

/// An error returned when an Ogg Vorbis file cannot be written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// Writing the file failed.
    #[error("writing the file failed")]
    Io(#[from] io::Error),
    /// The samples cannot be encoded.
    #[error(transparent)]
    Encode(#[from] EncodeError),
}

impl From<SpecError> for WriteError {
    fn from(error: SpecError) -> Self {
        Self::Encode(error.into())
    }
}

/// Writes an Ogg Vorbis file block by block.
///
/// Use it while recording, or when the audio is too long to hold in memory. For a whole buffer,
/// [`encode`](crate::encode) is simpler.
///
/// The bytes are written in order, so the writer does not have to be seekable.
///
/// Call [`finish`](Self::finish) at the end. Without it, the end of the audio is missing, or all of
/// it if the file is short: nothing is written until the [`Encoder`] can make the codebooks.
///
/// # Examples
///
/// Writing two blocks of stereo, then finishing:
///
/// ```
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_vorbis::{Quality, Writer};
///
/// let file = Vec::new(); // or a `std::fs::File`
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut writer = Writer::new(file, spec, Quality::default())?;
/// for block in [[0.1, -0.1, 0.2, -0.2], [0.3, -0.3, 0.4, -0.4]] {
///     writer.encode(Interleaved::new(&block, ChannelCount::STEREO)?)?;
/// }
/// let file = writer.finish()?;
/// assert_eq!(tutti_vorbis::decode(&file)?.frames().get(), 4);
/// assert!(file.starts_with(b"OggS"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Writer<W> {
    writer: W,
    encoder: Encoder,
    /// The bytes that are not yet written.
    buffer: Vec<u8>,
}

impl<W: Write> Writer<W> {
    /// Creates a writer for a file without comments.
    ///
    /// [`EncoderOptions::writer`](crate::EncoderOptions::writer) creates one with comments.
    ///
    /// # Errors
    ///
    /// Returns an error if a Vorbis file cannot represent `spec`.
    ///
    /// See [`Writer`](Self#examples) for an example.
    pub fn new(writer: W, spec: SignalSpec, quality: Quality) -> Result<Self, SpecError> {
        Ok(Self::with_encoder(writer, Encoder::new(spec, quality)?))
    }

    pub(crate) fn with_encoder(writer: W, encoder: Encoder) -> Self {
        Self {
            writer,
            encoder,
            buffer: Vec::new(),
        }
    }

    /// Encodes `block` and writes the pages that are complete.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if `block` cannot be encoded. It is then not part of the
    /// file.
    ///
    /// Returns [`WriteError::Io`] if the file cannot be written. The block is then part of the
    /// file, and the next call tries to write the missing bytes again.
    ///
    /// # Examples
    ///
    /// A block with the wrong number of channels is refused, and is not part of the file:
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_vorbis::{EncodeError, Quality, WriteError, Writer};
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// let mut writer = Writer::new(Vec::new(), spec, Quality::default())?;
    /// let error = writer.encode(Interleaved::mono(&[0.1, 0.2])).unwrap_err();
    /// assert!(matches!(error, WriteError::Encode(EncodeError::ChannelCountMismatch { .. })));
    /// assert_eq!(writer.position(), Frame::new(0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn encode(&mut self, block: Interleaved<'_, f32>) -> Result<(), WriteError> {
        self.encoder.encode(block, &mut self.buffer)?;
        Ok(write_buffer(&mut self.writer, &mut self.buffer)?)
    }

    /// Writes the rest of the file, flushes the writer and returns it.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Io`] if the file cannot be written. The audio that was not written is
    /// lost, and the file is incomplete.
    ///
    /// See [`Writer`](Self#examples) for an example.
    pub fn finish(mut self) -> Result<W, WriteError> {
        self.encoder.finish(&mut self.buffer);
        write_buffer(&mut self.writer, &mut self.buffer)?;
        self.writer.flush()?;
        Ok(self.writer)
    }
}

impl<W> Writer<W> {
    /// Returns the position of the next frame, which is the number of frames passed to
    /// [`encode`](Self::encode) so far.
    #[must_use]
    pub fn position(&self) -> Frame {
        self.encoder.position()
    }
}

/// Writes `buffer`, and removes the bytes that were written, also if there is an error.
fn write_buffer(writer: &mut impl Write, buffer: &mut Vec<u8>) -> io::Result<()> {
    let mut written = 0;
    let result = loop {
        if written == buffer.len() {
            break Ok(());
        }
        match writer.write(&buffer[written..]) {
            Ok(0) => break Err(io::ErrorKind::WriteZero.into()),
            Ok(len) => written += len,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => break Err(error),
        }
    };
    buffer.drain(..written);
    result
}
