//! Reading of a file in blocks.

use alloc::vec::Vec;
use std::io::{self, BufReader, Read, Seek, SeekFrom};

use tutti_buffers::{InterleavedMut, SampleFormat, SignalSpec};
use tutti_units::{Frame, Samples};

use crate::{AiffSample, DecodeError, Header, HeaderError};

/// The number of bytes to read at a time.
const READ_LEN: usize = 1 << 15;

/// An error returned when an AIFF file cannot be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError {
    /// Reading the file failed.
    #[error("reading the file failed")]
    Io(#[from] io::Error),
    /// The header is invalid, the block does not match the file, or compressed samples are damaged.
    #[error(transparent)]
    Decode(#[from] DecodeError),
    /// The reader of [`Reader::with_reader`] contains a different file.
    #[error("the file has a different size")]
    DifferentFile,
    /// The file ends before the last frame.
    #[error("the file ends at frame {} of {}", found.get(), expected.get())]
    UnexpectedEnd {
        /// The number of frames according to the header.
        expected: Frame,
        /// The number of complete frames in the file.
        found: Frame,
    },
}

/// Reads an AIFF file in blocks.
///
/// The file can be any seekable reader, such as a [`File`](std::fs::File). Buffering is not
/// necessary. The reader starts at the first frame, and each call to [`decode`](Self::decode)
/// continues after the previous one.
///
/// Use [`Header`] and [`Decoder`](crate::Decoder) to decode bytes that are read in another way.
///
/// # Examples
///
/// ```
/// use std::io::Cursor;
/// use tutti_buffers::{AudioBuf, InterleavedMut};
/// use tutti_units::{Frame, SampleRate};
/// use tutti_aiff::Reader;
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]);
/// let file = tutti_aiff::encode(&audio)?;
///
/// let mut reader = Reader::new(Cursor::new(file))?; // or a `std::fs::File`
/// reader.seek(Frame::new(1))?;
/// let mut block = [0i16; 2];
/// reader.decode(InterleavedMut::mono(&mut block))?;
/// assert_eq!(block, [2, 3]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Reader<R> {
    reader: BufReader<R>,
    /// The position of `reader` in bytes, or `None` if it is unknown because of an error.
    offset: Option<u64>,
    /// The size of the file in bytes.
    file_len: u64,
    header: Header,
    /// The position of the next frame to decode.
    position: u64,
    /// The bytes to decode. This is a field to reuse the allocation.
    bytes: Vec<u8>,
}

impl<R: Read + Seek> Reader<R> {
    /// Creates a reader for the file in `reader`.
    ///
    /// Everything before the samples is read into memory to parse the header. If the file has its
    /// `COMM` chunk after the samples, they are also read into memory until the header is parsed.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::Decode`] if the header is invalid or not supported, or
    /// [`ReadError::Io`] if it cannot be read.
    ///
    /// # Examples
    ///
    /// See [`Reader`](Self#examples) for an example.
    pub fn new(reader: R) -> Result<Self, ReadError> {
        let mut reader = BufReader::with_capacity(READ_LEN, reader);
        let file_len = reader.seek(SeekFrom::End(0))?;
        reader.rewind()?;
        let header = read_header(&mut reader, file_len)?;
        Ok(Self::from_parts(reader, file_len, header))
    }

    fn from_parts(reader: BufReader<R>, file_len: u64, header: Header) -> Self {
        Self {
            reader,
            offset: None,
            file_len,
            header,
            position: 0,
            bytes: Vec::new(),
        }
    }

    /// Creates another reader for the same file, which reads from `reader` and starts at the first
    /// frame.
    ///
    /// The header is not read again.
    ///
    /// Each reader has its own position, so that several threads can decode parts of a file at the
    /// same time.
    ///
    /// `reader` must have its own position. Clones of a [`File`](std::fs::File) share theirs, so
    /// open the file again instead. If `reader` contains a different file, the samples are
    /// unspecified or decoding returns an error.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::DifferentFile`] if the size of the file is different, or
    /// [`ReadError::Io`] if the file cannot be read.
    ///
    /// # Examples
    ///
    /// Two readers of one file, each at its own position:
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_aiff::{ReadError, Reader};
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]))?;
    /// let mut first = Reader::new(Cursor::new(&file[..]))?;
    /// let mut second = first.with_reader(Cursor::new(&file[..]))?;
    /// second.seek(Frame::new(2))?;
    ///
    /// let (mut start, mut end) = ([0i16; 2], [0i16; 2]);
    /// first.decode(InterleavedMut::mono(&mut start))?;
    /// second.decode(InterleavedMut::mono(&mut end))?;
    /// assert_eq!((start, end), ([1, 2], [3, 4]));
    ///
    /// // A reader of a file with another size is refused.
    /// let other = first.with_reader(Cursor::new(&file[..56]));
    /// assert!(matches!(other, Err(ReadError::DifferentFile)));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_reader<T: Read + Seek>(&self, reader: T) -> Result<Reader<T>, ReadError> {
        let mut reader = BufReader::with_capacity(READ_LEN, reader);
        if reader.seek(SeekFrom::End(0))? != self.file_len {
            return Err(ReadError::DifferentFile);
        }
        Ok(Reader::from_parts(reader, self.file_len, self.header))
    }

    /// Returns the header of the file.
    #[must_use]
    pub const fn header(&self) -> &Header {
        &self.header
    }

    /// Returns the channel map and the sample rate of the file.
    #[must_use]
    pub const fn spec(&self) -> SignalSpec {
        self.header.spec()
    }

    /// Returns the sample format of the file.
    #[must_use]
    pub const fn sample_format(&self) -> SampleFormat {
        self.header.sample_format()
    }

    /// Returns the number of frames in the file, or `None` if the file is not complete.
    ///
    /// A file is not complete if its header states more frames than it has. Programs that write to
    /// a pipe often create such files, because they cannot update the header. All frames in them
    /// can be decoded.
    #[must_use]
    pub fn frames(&self) -> Option<Frame> {
        let frames = self.header.frames();
        (frames == self.available_frames()).then_some(frames)
    }

    /// Returns the position of the next frame to decode.
    #[must_use]
    pub const fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Decodes the next frames into `block`, and returns the number of frames.
    ///
    /// The returned number is only less than the length of `block` at the end of the file. The
    /// remaining samples in `block` are then unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::Decode`] if `block` does not have the sample format and channel count
    /// of the file, or if compressed samples are damaged. Returns [`ReadError::UnexpectedEnd`] if
    /// the file is not complete and `block` needs more frames than it has, or [`ReadError::Io`] if
    /// the file cannot be read. The [`position`](Self::position) is then the first frame that was
    /// not decoded, and the frames before it are in `block`.
    #[expect(
        clippy::missing_panics_doc,
        reason = "each block contains complete frames, so `expect` cannot fail"
    )]
    pub fn decode<S: AiffSample>(
        &mut self,
        mut block: InterleavedMut<'_, S>,
    ) -> Result<Samples, ReadError> {
        let decoder = self.header.decoder::<S>()?;
        let channel_count = self.spec().channels.channels();
        if block.channels() != channel_count {
            return Err(ReadError::Decode(DecodeError::ChannelCountMismatch {
                expected: channel_count,
                found: block.channels(),
            }));
        }
        let samples = block.samples_mut();
        let wanted = samples.len() / channel_count.count();
        let remaining = |frames: Frame| {
            let remaining = Samples::saturating_from(frames.get().saturating_sub(self.position));
            wanted.min(remaining.get())
        };
        let expected = remaining(self.header.frames());
        let available = remaining(self.available_frames());

        let bytes_per_packet = self.header.bytes_per_packet() as usize;
        let frames_per_packet = self.header.frames_per_packet().get();
        let packets_per_read = (READ_LEN / bytes_per_packet).max(1);
        let samples_per_read = packets_per_read * frames_per_packet * channel_count.count();
        let samples = &mut samples[..available * channel_count.count()];
        for samples in samples.chunks_mut(samples_per_read) {
            let samples_len = samples.len();
            let start = self.position();
            let len_of = |frames: usize| {
                let bytes = decoder.byte_range(start..Frame::new(start.get() + frames as u64));
                (bytes.end - bytes.start) as usize
            };
            let mut decode = |bytes: &[u8], frames| {
                let samples = &mut samples[..frames * channel_count.count()];
                let block = InterleavedMut::new(samples, channel_count)
                    .expect("`samples` contains complete frames");
                decoder.decode(start, &bytes[..len_of(frames)], block)
            };
            let mut frames = samples_len / channel_count.count();
            let mut result = self.read_bytes(len_of(frames)).map_err(ReadError::from);
            if result.is_err() {
                // The frames before an error are valid.
                let skipped = (start.get() % frames_per_packet as u64) as usize;
                let found = self.bytes.len() / bytes_per_packet * frames_per_packet;
                frames = frames.min(found.saturating_sub(skipped));
            }
            if let Err(error) = decode(&self.bytes, frames) {
                let DecodeError::InvalidPacket { position } = error else {
                    return Err(error.into());
                };
                result = Err(error.into());
                frames = position.get().saturating_sub(start.get()) as usize;
                decode(&self.bytes, frames)?;
            }
            self.position += frames as u64;
            result?;
        }
        if available < expected {
            return Err(ReadError::UnexpectedEnd {
                expected: self.header.frames(),
                found: self.available_frames(),
            });
        }
        Ok(Samples::new(available))
    }

    /// Moves the reader to `position`.
    ///
    /// Seeking past the end is allowed, and there are no frames to decode after it.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::Io`] if the file cannot be read. The next call to
    /// [`decode`](Self::decode) then tries to seek to `position` again.
    ///
    /// # Examples
    ///
    /// At the end of the file, fewer frames are decoded than the block has room for:
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_aiff::Reader;
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_units::{Frame, SampleRate, Samples};
    ///
    /// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]))?;
    /// let mut reader = Reader::new(Cursor::new(file))?;
    /// let mut block = [0i16; 2];
    ///
    /// reader.seek(Frame::new(3))?;
    /// let frames = reader.decode(InterleavedMut::mono(&mut block))?;
    /// assert_eq!((frames, block), (Samples::new(1), [4, 0]));
    ///
    /// reader.seek(Frame::new(100))?;
    /// assert_eq!(reader.decode(InterleavedMut::mono(&mut block))?, Samples::ZERO);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn seek(&mut self, position: Frame) -> Result<(), ReadError> {
        self.position = position.get();
        self.move_to_position()?;
        Ok(())
    }

    /// Returns the number of complete frames in the file.
    fn available_frames(&self) -> Frame {
        self.header.with_file_len(self.file_len).frames()
    }

    /// Moves `reader` to the packet of the next frame, or to the end of the last one.
    fn move_to_position(&mut self) -> io::Result<()> {
        let position = self.position.min(self.available_frames().get());
        let packet = position / self.header.frames_per_packet().get() as u64;
        let offset = self.header.data_start() + packet * self.header.bytes_per_packet();
        let distance = self
            .offset
            .take()
            .and_then(|current| offset.checked_signed_diff(current));
        match distance {
            // This keeps the buffer if it contains the position.
            Some(distance) => self.reader.seek_relative(distance)?,
            None => _ = self.reader.seek(SeekFrom::Start(offset))?,
        }
        self.offset = Some(offset);
        Ok(())
    }

    /// Reads `len` bytes at the next frame into `bytes`, which has fewer if an error is returned.
    fn read_bytes(&mut self, len: usize) -> io::Result<()> {
        self.bytes.clear();
        self.move_to_position()?;
        let offset = self.offset.take();
        self.bytes.reserve(len);
        let mut reader = self.reader.by_ref().take(len as u64);
        if reader.read_to_end(&mut self.bytes)? < len {
            // The file was longer when the reader was created.
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.offset = offset.map(|offset| offset + len as u64);
        Ok(())
    }
}

/// Reads the header of a file of `file_len` bytes, and as little as possible of what follows it.
fn read_header(reader: &mut impl Read, file_len: u64) -> Result<Header, ReadError> {
    let mut bytes = Vec::new();
    let mut len = READ_LEN as u64;
    loop {
        let missing = len - bytes.len() as u64;
        reader.by_ref().take(missing).read_to_end(&mut bytes)?;
        let error = match Header::parse(&bytes) {
            Ok(header) => return Ok(header),
            Err(error) => error,
        };
        let found = bytes.len() as u64;
        let needed = match error {
            HeaderError::Truncated { needed } => needed,
            // If the stated size of the file is too small, the chunk can still follow.
            HeaderError::MissingCommonChunk | HeaderError::MissingSoundDataChunk => found + 1,
            _ => 0,
        };
        if needed <= found || needed > file_len || found < len {
            return Err(ReadError::Decode(error.into()));
        }
        // Parsing starts again each time, so at least double the size.
        len = needed.max(2 * found).min(file_len);
    }
}
