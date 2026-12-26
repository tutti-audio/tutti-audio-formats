//! Writing of a file in blocks.

use alloc::vec::Vec;
use std::io::{self, Seek, SeekFrom, Write};

use tutti_buffers::{Interleaved, SignalSpec};
use tutti_units::{Frame, Samples};

use crate::{CompressionLevel, EncodeError, Encoder, FlacSample, SpecError};

/// An error returned when a FLAC file cannot be written.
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

/// Writes a FLAC file block by block.
///
/// Use it while recording, or when the audio is too long to hold in memory. For a whole buffer,
/// [`encode`](crate::encode) is simpler.
///
/// The file can be any seekable writer, such as a [`File`](std::fs::File). It starts at the first
/// byte of the writer, which should be empty: bytes after the end of the new file are not removed.
///
/// Call [`finish`](Self::finish) at the end. A file without it can still be decoded, except
/// for the last frames, which may be missing, and its length is unknown.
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
/// use tutti_flac::Writer;
///
/// let file = Cursor::new(Vec::new()); // or a `std::fs::File`
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut writer = Writer::<_, i16>::new(file, spec)?;
/// for block in [[1, -1, 2, -2], [3, -3, 4, -4]] {
///     writer.encode(Interleaved::new(&block, ChannelCount::STEREO)?)?;
/// }
/// let file = writer.finish()?.into_inner();
/// assert_eq!(tutti_flac::decode(&file)?.frames().get(), 4);
/// assert!(file.starts_with(b"fLaC"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Writer<W, S: FlacSample> {
    output: Output<W>,
    encoder: Encoder<S>,
}

impl<W: Write + Seek, S: FlacSample> Writer<W, S> {
    /// Creates a writer for a new file, and writes the initial header.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if a FLAC file cannot represent `spec` exactly, or
    /// [`WriteError::Io`] if the header cannot be written.
    ///
    /// See [`Writer`](Self#examples) for an example.
    pub fn new(writer: W, spec: SignalSpec) -> Result<Self, WriteError> {
        Self::with_encoder(writer, Encoder::new(spec)?)
    }

    /// Creates a writer for a new file with the given compression level, and writes the initial
    /// header.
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
    /// use tutti_flac::{CompressionLevel, Writer};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let file = Cursor::new(Vec::new());
    /// let writer =
    ///     Writer::<_, i16>::with_compression_level(file, spec, CompressionLevel::Fast)?;
    /// writer.finish()?;
    /// # Ok::<(), tutti_flac::WriteError>(())
    /// ```
    pub fn with_compression_level(
        writer: W,
        spec: SignalSpec,
        level: CompressionLevel,
    ) -> Result<Self, WriteError> {
        Self::with_encoder(writer, Encoder::with_compression_level(spec, level)?)
    }

    pub(crate) fn with_encoder(writer: W, encoder: Encoder<S>) -> Result<Self, WriteError> {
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
    /// FLAC compresses 4096 frames at a time. The writer keeps any remaining frames until the next
    /// call, so a call with a short block may not write anything.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if `block` and the file have different channel counts, or if
    /// `block` has more than [`remaining_frames`](Self::remaining_frames) frames. The file is then
    /// unchanged.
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
    /// use tutti_flac::{EncodeError, WriteError, Writer};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
    /// let mut writer = Writer::<_, i16>::new(Cursor::new(Vec::new()), spec)?;
    /// let error = writer.encode(Interleaved::mono(&[1, 2])).unwrap_err();
    /// assert!(matches!(error, WriteError::Encode(EncodeError::ChannelCountMismatch { .. })));
    /// assert_eq!(writer.position(), Frame::new(0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn encode(&mut self, block: Interleaved<'_, S>) -> Result<(), WriteError> {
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

    /// Returns the number of frames that can still be added to the file.
    #[must_use]
    pub fn remaining_frames(&self) -> Samples {
        self.encoder.remaining_frames()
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
