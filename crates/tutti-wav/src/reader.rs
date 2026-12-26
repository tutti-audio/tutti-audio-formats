//! Reading of a file in blocks.

use alloc::vec::Vec;
use core::mem;
use std::io::{self, BufReader, Read, Seek, SeekFrom};

use tutti_buffers::{InterleavedMut, Sample, SampleFormat, SignalSpec};
use tutti_units::{Frame, Samples};

use crate::{Compression, DecodeError, Decoder, Header, HeaderError, WavSample};

/// The number of bytes to read at a time.
const READ_LEN: usize = 1 << 15;

/// An error returned when a WAV file cannot be read.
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

/// Reads a WAV file in blocks.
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
/// use tutti_wav::Reader;
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]);
/// let file = tutti_wav::encode(&audio)?;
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
    /// The samples of the last block of ADPCM, which often has more frames than one call decodes.
    adpcm_samples: Vec<i16>,
    /// The position of the first frame in `adpcm_samples`.
    adpcm_start: u64,
}

impl<R: Read + Seek> Reader<R> {
    /// Creates a reader for the file in `reader`.
    ///
    /// Everything before the samples is read into memory to parse the header.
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
            adpcm_samples: Vec::new(),
            adpcm_start: 0,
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
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_wav::{ReadError, Reader};
    ///
    /// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]))?;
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
    /// let other = first.with_reader(Cursor::new(&file[..46]));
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
    pub fn decode<S: WavSample>(
        &mut self,
        mut block: InterleavedMut<'_, S>,
    ) -> Result<Samples, ReadError> {
        // This header only has the frames in the file.
        let decoder = self.header.with_file_len(self.file_len).decoder::<S>()?;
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

        let samples = &mut samples[..available * channel_count.count()];
        if matches!(
            self.header.compression(),
            Some(Compression::MicrosoftAdpcm | Compression::ImaAdpcm)
        ) {
            self.decode_adpcm(samples)?;
        } else {
            self.decode_frames(&decoder, samples)?;
        }
        if available < expected {
            return Err(ReadError::UnexpectedEnd {
                expected: self.header.frames(),
                found: self.available_frames(),
            });
        }
        Ok(Samples::new(available))
    }

    /// Decodes the next frames of a file in which each frame can be decoded on its own.
    fn decode_frames<S: WavSample>(
        &mut self,
        decoder: &Decoder<S>,
        samples: &mut [S],
    ) -> Result<(), ReadError> {
        let channel_count = self.spec().channels.channels();
        let bytes_per_frame = self.header.bytes_per_block() as usize;
        let samples_per_read = (READ_LEN / bytes_per_frame).max(1) * channel_count.count();
        for samples in samples.chunks_mut(samples_per_read) {
            let len = samples.len() / channel_count.count() * bytes_per_frame;
            let result = self.read_bytes(len);
            // The frames before an error are valid.
            let frames = self.bytes.len() / bytes_per_frame;
            let samples = &mut samples[..frames * channel_count.count()];
            let block = InterleavedMut::new(samples, channel_count)
                .expect("`samples` contains complete frames");
            let bytes = &self.bytes[..frames * bytes_per_frame];
            decoder.decode(self.position(), bytes, block)?;
            self.position += frames as u64;
            result?;
        }
        Ok(())
    }

    /// Decodes the next frames of a file with ADPCM, one block at a time.
    fn decode_adpcm<S: WavSample>(&mut self, mut samples: &mut [S]) -> Result<(), ReadError> {
        let channel_count = self.spec().channels.channels().count();
        while !samples.is_empty() {
            let Some(skipped) = self.skipped_adpcm_samples() else {
                self.read_adpcm_block()?;
                continue;
            };
            let decoded = &self.adpcm_samples[skipped..];
            let len = decoded.len().min(samples.len());
            let (first, rest) = samples.split_at_mut(len);
            for (sample, decoded) in first.iter_mut().zip(decoded) {
                *sample = decoded.convert_to();
            }
            samples = rest;
            self.position += (len / channel_count) as u64;
        }
        Ok(())
    }

    /// Returns the number of samples in `adpcm_samples` before the position, or `None` if it does
    /// not have the next frame.
    fn skipped_adpcm_samples(&self) -> Option<usize> {
        let frames = usize::try_from(self.position.checked_sub(self.adpcm_start)?).ok()?;
        let samples = frames.checked_mul(self.spec().channels.channels().count())?;
        (samples < self.adpcm_samples.len()).then_some(samples)
    }

    /// Decodes the block with the next frame, which must be in the file, into `adpcm_samples`.
    fn read_adpcm_block(&mut self) -> Result<(), ReadError> {
        let channel_count = self.spec().channels.channels();
        let decoder = self.header.with_file_len(self.file_len).decoder::<i16>()?;
        let frames_per_block = self.header.frames_per_block().get() as u64;
        let start = self.position - self.position % frames_per_block;
        let end = self
            .available_frames()
            .min(Frame::new(start + frames_per_block));
        let bytes = decoder.byte_range(Frame::new(start)..end);
        // After an error, there are no samples.
        let mut samples = mem::take(&mut self.adpcm_samples);
        self.read_bytes((bytes.end - bytes.start) as usize)?;
        samples.clear();
        samples.resize((end.get() - start) as usize * channel_count.count(), 0);
        let block = InterleavedMut::new(&mut samples, channel_count)
            .expect("`samples` contains complete frames");
        decoder.decode(Frame::new(start), &self.bytes, block)?;
        self.adpcm_samples = samples;
        self.adpcm_start = start;
        Ok(())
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
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_units::{Frame, SampleRate, Samples};
    /// use tutti_wav::Reader;
    ///
    /// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]))?;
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

    /// Moves `reader` to the next frame, or to the end of the last one. For ADPCM, this is the
    /// start of its block.
    fn move_to_position(&mut self) -> io::Result<()> {
        let position = self.position.min(self.available_frames().get());
        let block = position / self.header.frames_per_block().get() as u64;
        let offset = self.header.data_start() + block * self.header.bytes_per_block();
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
        let needed = match error {
            HeaderError::Truncated { needed } => needed,
            _ => 0,
        };
        let found = bytes.len() as u64;
        if needed <= found || needed > file_len || found < len {
            return Err(ReadError::Decode(error.into()));
        }
        // Parsing starts again each time, so at least double the size.
        len = needed.max(2 * found).min(file_len);
    }
}
