//! Writing of a file in blocks.

use alloc::vec::Vec;
use std::io::{self, Seek, SeekFrom, Write};

use tutti_buffers::{Interleaved, SignalSpec};
use tutti_units::Frame;

use crate::{EncodeError, Encoder, SpecError};

/// An error returned when an MP3 file cannot be written.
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

/// Writes an MP3 file block by block.
///
/// Use it while recording, or when the audio is too long to hold in memory. For a whole buffer,
/// [`encode`](crate::encode) is simpler.
///
/// The file can be any seekable writer, such as a [`File`](std::fs::File). It starts at the first
/// byte of the writer, which should be empty: bytes after the end of the new file are not removed.
///
/// Call [`finish`](Self::finish) at the end. Without it, the last frames are missing, and the file
/// does not state its length, so that it also has silence at the start.
///
/// Each call to [`encode`](Self::encode) writes to the file. If the blocks are short, a
/// [`BufWriter`](std::io::BufWriter) can make this faster.
///
/// Use [`Encoder`] to write the bytes in another way, for example without seeking.
///
/// # Examples
///
/// Writing two blocks of stereo, then finishing:
///
/// ```
/// use std::io::Cursor;
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_mp3::Writer;
///
/// let file = Cursor::new(Vec::new()); // or a `std::fs::File`
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut writer = Writer::new(file, spec)?;
/// for block in [[0.1, -0.1, 0.2, -0.2], [0.3, -0.3, 0.4, -0.4]] {
///     writer.encode(Interleaved::new(&block, ChannelCount::STEREO)?)?;
/// }
/// let file = writer.finish()?.into_inner();
/// assert_eq!(tutti_mp3::decode(&file)?.frames().get(), 4);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Writer<W> {
    output: Output<W>,
    encoder: Encoder,
}

impl<W: Write + Seek> Writer<W> {
    /// Creates a writer for a new file with the default bit rate and no tag, and writes the initial
    /// header.
    ///
    /// [`EncoderOptions::writer`](crate::EncoderOptions::writer) creates one with others.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if an MP3 file cannot represent `spec`, or
    /// [`WriteError::Io`] if the header cannot be written.
    ///
    /// See [`Writer`](Self#examples) for an example.
    pub fn new(writer: W, spec: SignalSpec) -> Result<Self, WriteError> {
        Self::with_encoder(writer, Encoder::new(spec)?)
    }

    pub(crate) fn with_encoder(writer: W, encoder: Encoder) -> Result<Self, WriteError> {
        let header = encoder.header();
        let mut output = Output {
            writer,
            buffer: Vec::new(),
            offset: header.as_bytes().len() as u64,
            needs_seek: true,
        };
        output.write_header(header.as_bytes())?;
        Ok(Self { output, encoder })
    }

    /// Encodes `block` and writes it to the file.
    ///
    /// The encoder needs the samples after a frame before it can encode it, so a call with a short
    /// block may not write anything.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if `block` and the file have different channel counts, if a
    /// sample is not a number from -1024 to 1024, or if the file would be too long. The file is
    /// then unchanged.
    ///
    /// Returns [`WriteError::Io`] if writing fails. The writer then keeps the bytes of `block` in
    /// memory, and the next call of any method that writes tries to write them again. Do not encode
    /// the same block again.
    ///
    /// # Examples
    ///
    /// A block with the wrong number of channels is refused, and the file stays as it was:
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
    /// use tutti_mp3::{EncodeError, WriteError, Writer};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// let mut writer = Writer::new(Cursor::new(Vec::new()), spec)?;
    /// let error = writer.encode(Interleaved::mono(&[0.1, 0.2])).unwrap_err();
    /// assert!(matches!(error, WriteError::Encode(EncodeError::ChannelCountMismatch { .. })));
    /// assert_eq!(writer.position(), Frame::new(0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn encode(&mut self, block: Interleaved<'_, f32>) -> Result<(), WriteError> {
        self.encoder.encode(block, &mut self.output.buffer)?;
        self.output.write_buffer()?;
        Ok(())
    }

    /// Finishes the file, and returns the writer that contains it.
    ///
    /// This writes the final header and flushes the file. The position of the returned writer is
    /// not the end of the file.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Io`] if writing fails. The frames that were not written are lost.
    /// The others can still be decoded, unless the header was partly overwritten.
    ///
    /// See [`Writer`](Self#examples) for an example.
    pub fn finish(mut self) -> Result<W, WriteError> {
        let header = self.encoder.finish(&mut self.output.buffer);
        self.output.write_buffer()?;
        self.output.write_header(header.as_bytes())?;
        Ok(self.output.writer)
    }

    /// Returns the position of the next frame, which is the number of frames passed to
    /// [`encode`](Self::encode) so far.
    #[must_use]
    pub fn position(&self) -> Frame {
        self.encoder.position()
    }
}

/// The file and the bytes to write to it.
#[derive(Debug)]
struct Output<W> {
    writer: W,
    /// The bytes that are not written yet. They are kept if writing fails.
    buffer: Vec<u8>,
    /// The position of `buffer` in the file, in bytes.
    offset: u64,
    /// Whether `writer` may not be at `offset`.
    needs_seek: bool,
}

impl<W: Write + Seek> Output<W> {
    fn write_buffer(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        if self.needs_seek {
            self.writer.seek(SeekFrom::Start(self.offset))?;
        }
        // If writing fails, some of the bytes may be written.
        self.needs_seek = true;
        self.writer.write_all(&self.buffer)?;
        self.needs_seek = false;
        self.offset += self.buffer.len() as u64;
        self.buffer.clear();
        Ok(())
    }

    fn write_header(&mut self, header: &[u8]) -> io::Result<()> {
        self.needs_seek = true;
        self.writer.rewind()?;
        self.writer.write_all(header)?;
        self.writer.flush()
    }
}
