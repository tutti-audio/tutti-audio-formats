//! Writing of a file in blocks.

use alloc::vec::Vec;
use std::io::{self, Seek, SeekFrom, Write};

use tutti_buffers::{Interleaved, SignalSpec};
use tutti_units::{Frame, Samples};

use crate::{
    BroadcastExtension, EncodeError, Encoder, InfoText, Instrument, Marker, MetadataError,
    SpecError, WavSample,
};

/// An error returned when a WAV file cannot be written.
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

/// Writes a WAV file in blocks.
///
/// The file can be any seekable writer, such as a [`File`](std::fs::File). It starts at the first
/// byte of the writer, which should be empty: bytes after the end of the new file are not removed.
///
/// Call [`finish`](Self::finish) at the end. Until then, the header states the number of frames at
/// the last call to [`update_header`](Self::update_header), or zero for a new file, so that other
/// programs may read the file as empty.
///
/// Each call to [`encode`](Self::encode) writes to the file. If the blocks are short, a
/// [`BufWriter`](std::io::BufWriter) can make this faster.
///
/// Use [`Encoder`] to write the bytes in another way, for example without seeking.
///
/// # Examples
///
/// ```
/// use std::io::Cursor;
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_wav::Writer;
///
/// let file = Cursor::new(Vec::new()); // or a `std::fs::File`
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut writer = Writer::<_, i16>::new(file, spec)?;
/// for block in [[1, -1, 2, -2], [3, -3, 4, -4]] {
///     writer.encode(Interleaved::new(&block, ChannelCount::STEREO)?)?;
/// }
/// let file = writer.finish()?.into_inner();
/// assert_eq!(file.len(), 44 + 4 * 2 * 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Writer<W, S: WavSample> {
    output: Output<W>,
    encoder: Encoder<S>,
}

impl<W: Write + Seek, S: WavSample> Writer<W, S> {
    /// Creates a writer for a new file, and writes the initial header.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if a WAV file cannot represent `spec` exactly, or
    /// [`WriteError::Io`] if the header cannot be written.
    ///
    /// # Examples
    ///
    /// See [`Writer`](Self#examples) for an example.
    pub fn new(writer: W, spec: SignalSpec) -> Result<Self, WriteError> {
        Self::with_encoder(writer, Encoder::new(spec)?)
    }

    /// Creates a writer for a new file that can become larger than 4 GiB, and writes the initial
    /// header.
    ///
    /// The file is a normal WAV file until it does not fit in 4 GiB, as described in
    /// [`Encoder::new_rf64`].
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if a WAV file cannot represent `spec` exactly, or
    /// [`WriteError::Io`] if the header cannot be written.
    ///
    /// # Examples
    ///
    /// See [`Encoder::new_rf64`] for an example of when the file changes to RF64.
    pub fn new_rf64(writer: W, spec: SignalSpec) -> Result<Self, WriteError> {
        Self::with_encoder(writer, Encoder::new_rf64(spec)?)
    }

    /// Creates a writer that continues an existing file at `position`, and updates its header.
    ///
    /// `position` is the number of frames to keep, which the file must contain. The writer replaces
    /// everything after them. If it does not write as much as there was, the rest of the old bytes
    /// stay at the end of the file, so shorten the file to prevent this.
    ///
    /// The file must have been written by this crate, with the same `spec` and sample format, as
    /// described in [`Encoder::resume`]. This is not checked. Set the instrument, markers,
    /// broadcast extension and texts again, because they are not kept.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if a WAV file cannot represent `spec` exactly or cannot hold
    /// `position` frames, or [`WriteError::Io`] if the header cannot be written.
    ///
    /// # Examples
    ///
    /// Keeping the first two frames of a file and replacing the third:
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap, Interleaved, SignalSpec};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::Writer;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let mut writer = Writer::<_, i16>::new(Cursor::new(Vec::new()), spec)?;
    /// writer.encode(Interleaved::mono(&[1, 2, 3]))?;
    /// let file = writer.finish()?;
    ///
    /// let mut writer = Writer::<_, i16>::resume(file, spec, Frame::new(2))?;
    /// writer.encode(Interleaved::mono(&[9]))?;
    /// let file = writer.finish()?.into_inner();
    ///
    /// let expected = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 9]);
    /// assert_eq!(tutti_wav::decode(&file)?, AnyAudioBuf::from(expected));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn resume(writer: W, spec: SignalSpec, position: Frame) -> Result<Self, WriteError> {
        Self::with_encoder(writer, Encoder::resume(spec, position)?)
    }

    /// Creates a writer that continues an existing file, which can become larger than 4 GiB, at
    /// `position`, and updates its header.
    ///
    /// This is [`resume`](Self::resume) for a file from [`new_rf64`](Self::new_rf64) or
    /// [`Encoder::new_rf64`]. It would overwrite the first samples of other files.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Encode`] if a WAV file cannot represent `spec` exactly or cannot hold
    /// `position` frames, or [`WriteError::Io`] if the header cannot be written.
    ///
    /// # Examples
    ///
    /// See [`resume`](Self::resume) for an example.
    pub fn resume_rf64(writer: W, spec: SignalSpec, position: Frame) -> Result<Self, WriteError> {
        Self::with_encoder(writer, Encoder::resume_rf64(spec, position)?)
    }

    fn with_encoder(writer: W, encoder: Encoder<S>) -> Result<Self, WriteError> {
        let header = encoder.header();
        let mut output = Output {
            writer,
            buffer: Vec::new(),
            offset: header.as_bytes().len() as u64 + encoder.data_len(),
            needs_seek: true,
        };
        output.write_header(header.as_bytes())?;
        Ok(Self { output, encoder })
    }

    /// Encodes `block` and writes it to the file.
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
    /// See [`Writer`](Self#examples) for an example.
    pub fn encode(&mut self, block: Interleaved<'_, S>) -> Result<(), WriteError> {
        self.encoder.encode(block, &mut self.output.buffer)?;
        self.output.write_buffer()?;
        Ok(())
    }

    /// Sets the instrument to store in the file, instead of any previous one.
    ///
    /// It is written by [`finish`](Self::finish), as described in
    /// [`Encoder::set_instrument`].
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `instrument`, or if the file has not enough
    /// space for it. The writer is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`Encoder::set_instrument`] for an example.
    pub fn set_instrument(&mut self, instrument: &Instrument) -> Result<(), MetadataError> {
        self.encoder.set_instrument(instrument)
    }

    /// Sets the markers to store in the file, instead of any previous ones.
    ///
    /// They are written by [`finish`](Self::finish), as described in
    /// [`Encoder::set_markers`].
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `markers`, or if the file has not enough
    /// space for them. The writer is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`Encoder::set_instrument`] for an example, which also sets a marker.
    pub fn set_markers(&mut self, markers: &[Marker]) -> Result<(), MetadataError> {
        self.encoder.set_markers(markers)
    }

    /// Sets the broadcast extension to store in the file, instead of any previous one.
    ///
    /// It is written by [`finish`](Self::finish), as described in
    /// [`Encoder::set_broadcast_extension`].
    ///
    /// # Errors
    ///
    /// Returns an error if a WAV file cannot represent `extension`, or if the file has not enough
    /// space for it. The writer is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`Encoder::set_broadcast_extension`] for an example.
    pub fn set_broadcast_extension(
        &mut self,
        extension: &BroadcastExtension,
    ) -> Result<(), MetadataError> {
        self.encoder.set_broadcast_extension(extension)
    }

    /// Sets the texts that describe the file, such as its title, instead of any previous ones.
    ///
    /// They are written by [`finish`](Self::finish), as described in [`Encoder::set_info`].
    ///
    /// # Errors
    ///
    /// Returns an error if a text contains a null character, if an identifier is not printable
    /// ASCII, or if the file has not enough space for the texts. The writer is then unchanged.
    ///
    /// # Examples
    ///
    /// See [`Info`](crate::Info#examples) for an example.
    pub fn set_info(&mut self, texts: &[InfoText]) -> Result<(), MetadataError> {
        self.encoder.set_info(texts)
    }

    /// Updates the header to describe the frames encoded so far, and flushes the file.
    ///
    /// Call this method periodically to keep an unfinished recording readable.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Io`] if writing fails. Encoding can continue after it.
    pub fn update_header(&mut self) -> Result<(), WriteError> {
        self.output.write_buffer()?;
        self.output.write_header(self.encoder.header().as_bytes())?;
        Ok(())
    }

    /// Finishes the file, and returns the writer that contains it.
    ///
    /// This writes the final header and flushes the file. The position of the returned writer is
    /// not the end of the file.
    ///
    /// # Errors
    ///
    /// Returns [`WriteError::Io`] if writing fails. The frames that were not written are lost. The
    /// others can be recovered with [`resume`](Self::resume). Their number is the
    /// [`position`](Self::position) before this call, or the number that fits in the size of the
    /// file if that is less. A larger file also contains metadata, which is not a part of the
    /// samples.
    ///
    /// # Examples
    ///
    /// See [`Writer`](Self#examples) for an example.
    pub fn finish(mut self) -> Result<W, WriteError> {
        let header = self.encoder.finish(&mut self.output.buffer);
        self.output.write_buffer()?;
        self.output.write_header(header.as_bytes())?;
        Ok(self.output.writer)
    }

    /// Returns the position of the next frame, which is the number of frames in the file.
    ///
    /// After [`WriteError::Io`], it includes frames that are not written yet.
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
