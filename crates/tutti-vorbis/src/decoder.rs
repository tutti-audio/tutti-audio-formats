//! Decoding of a file in blocks.

use alloc::sync::Arc;
use core::ops::Range;

use tutti_buffers::{ChannelCount, InterleavedMut, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::channel_layout::channel_map;
use crate::comment_header::{self, CommentHeader};
use crate::packet_decoder::PacketDecoder;
use crate::packet_reader::{PacketReader, ReadError};
use crate::setup::{Identification, Setup};
use crate::stream_index::{StreamError, StreamIndex};
use tutti_audio_file::io::{self, Read, Seek};

/// An error returned when an Ogg Vorbis file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Reading the file failed.
    ///
    /// This cannot occur if no crate of the build enables the feature `std`.
    #[error("reading the file failed")]
    Io(#[from] io::Error),
    /// The file is not an Ogg Vorbis file.
    #[error("not an Ogg Vorbis file")]
    NotVorbis,
    /// The file uses a feature that is not supported.
    #[error("the file is not supported: {0}")]
    Unsupported(&'static str),
    /// The file contains invalid data.
    #[error("the file is invalid: {0}")]
    InvalidData(&'static str),
    /// The reader of [`Decoder::with_reader`] contains a different file.
    #[error("the file has a different size")]
    DifferentFile,
    /// This part of the file ends, and another one follows.
    ///
    /// Use [`Decoder::next_part`] to decode it. The next part can have a different channel map and
    /// sample rate.
    #[error("the part of the file ends, and another one follows")]
    PartEnd,
    /// The end of the file or of a part of it is missing.
    #[error("the end of the file is missing after frame {}", found.get())]
    UnexpectedEnd {
        /// The number of frames that could be decoded.
        found: Frame,
    },
    /// The block and the file have different channel counts.
    #[error("the block has {found:?}, but the file has {expected:?}")]
    ChannelCountMismatch {
        /// The channel count of the file.
        expected: ChannelCount,
        /// The channel count of the block.
        found: ChannelCount,
    },
}

impl DecodeError {
    /// Returns whether reading the file failed, and not the decoding of its contents.
    fn is_reader_failure(&self) -> bool {
        matches!(self, Self::Io(_))
    }
}

/// Decodes an Ogg Vorbis file block by block.
///
/// It starts at the first frame, and each call to [`decode`](Self::decode) continues after the
/// previous one. Use it for a file that is too long to hold in memory, or to start in the middle.
/// For a whole short file, [`decode`](crate::decode) is simpler.
///
/// # Examples
///
/// Jumping to one second and reading a block from there:
///
/// ```
/// use tutti_buffers::{AudioBuf, InterleavedMut};
/// use tutti_units::{Frame, SampleRate};
/// use tutti_vorbis::{Decoder, Quality, SliceReader};
///
/// # let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 96_000]);
/// # let file = tutti_vorbis::encode(&audio, Quality::default())?;
/// let mut decoder = Decoder::new(SliceReader::new(&file))?; // two seconds at 48 kHz
/// decoder.seek(Frame::new(48_000))?;
/// let mut block = [0.0; 1024];
/// let frames = decoder.decode(InterleavedMut::mono(&mut block))?;
/// assert_eq!(frames.get(), 1024);
/// assert_eq!(decoder.position(), Frame::new(49_024));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Readers
///
/// The decoder reads from any seekable reader, such as a [`File`] or a
/// [`SliceReader`](crate::SliceReader) over bytes in memory. If no crate of the build enables the
/// feature `std`, it only reads from a `SliceReader`. Buffering is not necessary.
///
/// [`File`]: https://doc.rust-lang.org/std/fs/struct.File.html
#[derive(Debug)]
pub struct Decoder<R> {
    reader: PacketReader<R>,
    packet_decoder: PacketDecoder,
    spec: SignalSpec,
    index: Arc<StreamIndex>,
    /// The samples of the last packet that are not yet returned.
    pending: Range<usize>,
    /// The position of the samples that the next packet returns.
    next_start: u64,
    /// The position of the next frame to return.
    position: u64,
    /// Whether the reader is not at `position`, because seeking or decoding failed, or because the
    /// comments were read.
    needs_seek: bool,
    /// The position in the file of the next part.
    next_stream: Option<u64>,
}

impl<R: Read + Seek> Decoder<R> {
    /// Creates a decoder that starts at the first frame of the file in `reader`.
    ///
    /// This reads the file to check it, but does not decode the audio. A file can have several
    /// parts, and the decoder starts with the first one. See [`next_part`](Self::next_part).
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::NotVorbis`] if the file has a different format, or another error if
    /// the headers are invalid, not supported or cannot be read. Other errors in the file are
    /// returned when decoding it.
    ///
    /// # Examples
    ///
    /// Opening a file and asking what is in it:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, ChannelMap};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_vorbis::{DecodeError, Decoder, Quality, SliceReader};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.0; 44_100]);
    /// let file = tutti_vorbis::encode(&audio, Quality::default())?;
    ///
    /// let decoder = Decoder::new(SliceReader::new(&file))?;
    /// assert_eq!(decoder.spec().channels, ChannelMap::MONO);
    /// assert_eq!(decoder.spec().sample_rate, SampleRate::HZ_44100);
    /// assert_eq!(decoder.frames(), Some(Frame::new(44_100))); // one second
    ///
    /// let error = Decoder::new(SliceReader::new(b"not audio")).unwrap_err();
    /// assert!(matches!(error, DecodeError::NotVorbis));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(reader: R) -> Result<Self, DecodeError> {
        let mut reader = PacketReader::new(reader)?;
        let stream = Stream::open(&mut reader)?;
        Ok(Self::with_stream(reader, stream))
    }

    /// Creates a decoder that starts at the first frame of a stream.
    fn with_stream(reader: PacketReader<R>, stream: Stream) -> Self {
        Self {
            reader,
            packet_decoder: stream.packet_decoder,
            spec: stream.spec,
            next_stream: stream.index.next_stream,
            index: Arc::new(stream.index),
            pending: 0..0,
            next_start: 0,
            position: 0,
            needs_seek: true,
        }
    }

    /// Creates a second decoder for the same file, which reads from `reader`.
    ///
    /// It is for the same part of the file, and starts at its first frame. The file is not read
    /// again to check it, and the results are shared.
    ///
    /// Each decoder has its own position, so that several threads can decode parts of a file at the
    /// same time. The samples are the same as when decoding the file with one decoder.
    ///
    /// `reader` must have its own position. Clones of a [`File`] share theirs, so open the file
    /// again instead. If `reader` contains a different file, the samples are unspecified or
    /// decoding returns an error.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::DifferentFile`] if the size of the file is different, or
    /// `DecodeError::Io` if the file cannot be read.
    ///
    /// # Examples
    ///
    /// Decoding the four quarters of a file on four threads:
    ///
    /// ```
    /// use std::io::Cursor;
    /// use std::thread;
    ///
    /// use tutti_buffers::InterleavedMut;
    /// use tutti_vorbis::Decoder;
    /// use tutti_units::Frame;
    ///
    /// # let audio = tutti_buffers::AudioBuf::from_mono(
    /// #     tutti_units::SampleRate::HZ_48000, &[0.0; 10_000]);
    /// # let file = tutti_vorbis::encode(&audio, tutti_vorbis::Quality::default())?;
    /// let decoder = Decoder::new(Cursor::new(&file))?;
    /// let channel_count = decoder.spec().channels.channels();
    /// let frames = decoder.frames().ok_or("the file is not complete")?.get() as usize;
    ///
    /// let mut samples = vec![0.0f32; frames * channel_count.count()];
    /// let part_len = frames.div_ceil(4).max(1);
    /// thread::scope(|scope| {
    ///     let parts = samples.chunks_mut(part_len * channel_count.count());
    ///     let threads: Vec<_> = parts
    ///         .enumerate()
    ///         .map(|(index, part)| {
    ///             let (decoder, file) = (&decoder, &file);
    ///             scope.spawn(move || {
    ///                 let mut decoder = decoder.with_reader(Cursor::new(file))?;
    ///                 decoder.seek(Frame::new((index * part_len) as u64))?;
    ///                 let block = InterleavedMut::new(part, channel_count).expect("whole frames");
    ///                 decoder.decode(block).map(drop)
    ///             })
    ///         })
    ///         .collect();
    ///     threads
    ///         .into_iter()
    ///         .try_for_each(|thread| thread.join().expect("the thread does not panic"))
    /// })?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// [`File`]: https://doc.rust-lang.org/std/fs/struct.File.html
    pub fn with_reader<S: Read + Seek>(&self, reader: S) -> Result<Decoder<S>, DecodeError> {
        let reader = self.reader.with_reader(reader)?;
        if reader.len() != self.reader.len() {
            return Err(DecodeError::DifferentFile);
        }
        Ok(Decoder {
            reader,
            packet_decoder: self.packet_decoder.with_same_setup(),
            spec: self.spec,
            index: Arc::clone(&self.index),
            next_stream: self.index.next_stream,
            pending: 0..0,
            next_start: 0,
            position: 0,
            needs_seek: true,
        })
    }

    /// Returns the channel map and the sample rate of this part of the file.
    #[must_use]
    pub fn spec(&self) -> SignalSpec {
        self.spec
    }

    /// Returns the number of frames in this part of the file, or `None` if it is not complete or
    /// invalid.
    #[must_use]
    pub fn frames(&self) -> Option<Frame> {
        self.index.error.is_none().then(|| self.available_frames())
    }

    /// Returns the number of frames before the first error in the file.
    fn available_frames(&self) -> Frame {
        Frame::new(self.index.end.saturating_sub(self.index.start))
    }

    /// Returns the position of the next frame to decode, counted from the start of this part.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Decodes the next frames into `block`, and returns how many it decoded.
    ///
    /// `block` holds the channels of each frame side by side (*interleaved*). The samples can be
    /// outside the range from -1 to 1, and those of an invalid file can be infinite or NaN.
    ///
    /// The returned number is only less than the length of `block` at the end of the file, and is 0
    /// once everything is read. At the end of a part that another one follows, this method returns
    /// [`DecodeError::PartEnd`] instead. The remaining samples in `block` are then unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::ChannelCountMismatch`] if `block` does not match the file. Returns
    /// another error if the file is invalid, incomplete or cannot be read. The
    /// [`position`](Self::position) is then the first frame that was not decoded, and the frames
    /// before it are in `block`.
    ///
    /// # Examples
    ///
    /// Reading a file in blocks until nothing is left:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_units::SampleRate;
    /// use tutti_vorbis::{Decoder, Quality, SliceReader};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 2500]);
    /// let file = tutti_vorbis::encode(&audio, Quality::default())?;
    ///
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let mut block = [0.0; 1000];
    /// let mut counts = Vec::new();
    /// loop {
    ///     let frames = decoder.decode(InterleavedMut::mono(&mut block))?.get();
    ///     counts.push(frames);
    ///     if frames == 0 {
    ///         break;
    ///     }
    /// }
    /// assert_eq!(counts, [1000, 1000, 500, 0]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn decode(&mut self, mut block: InterleavedMut<'_, f32>) -> Result<Samples, DecodeError> {
        let channel_count = self.spec.channels.channels();
        if block.channels() != channel_count {
            return Err(DecodeError::ChannelCountMismatch {
                expected: channel_count,
                found: block.channels(),
            });
        }
        let channel_count = channel_count.count();
        let mut samples = block.samples_mut();
        let mut frames = 0;
        while !samples.is_empty() {
            if self.pending.is_empty() && !self.decode_next_packet()? {
                break;
            }
            let count = self.pending.len().min(samples.len() / channel_count);
            let (first, rest) = samples.split_at_mut(count * channel_count);
            let range = self.pending.start..self.pending.start + count;
            if let [left, right] = self.packet_decoder.output() {
                let values = left[range.clone()].iter().zip(&right[range.clone()]);
                for (samples, (left, right)) in first.as_chunks_mut().0.iter_mut().zip(values) {
                    *samples = [*left, *right];
                }
            } else {
                for (channel, output) in self.packet_decoder.output().iter().enumerate() {
                    let samples = first.iter_mut().skip(channel).step_by(channel_count);
                    for (sample, value) in samples.zip(&output[range.clone()]) {
                        *sample = *value;
                    }
                }
            }
            self.pending.start = range.end;
            self.position += count as u64;
            frames += count;
            samples = rest;
        }
        Ok(Samples::new(frames))
    }

    /// Moves the decoder to `position`, so that the next [`decode`](Self::decode) starts there.
    ///
    /// The following frames are the same as when decoding from the start. Seeking past the end is
    /// allowed, and there are no frames to decode after it.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, or is invalid near the position. The next call
    /// to [`decode`](Self::decode) then tries to seek to `position` again.
    ///
    /// # Examples
    ///
    /// Jumping near the end, and past it:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_units::{Frame, SampleRate};
    /// use tutti_vorbis::{Decoder, Quality, SliceReader};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    /// let file = tutti_vorbis::encode(&audio, Quality::default())?;
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let mut block = [0.0; 1000];
    ///
    /// decoder.seek(Frame::new(4700))?;
    /// assert_eq!(decoder.decode(InterleavedMut::mono(&mut block))?.get(), 100);
    ///
    /// decoder.seek(Frame::new(10_000))?; // allowed, there is just nothing there
    /// assert_eq!(decoder.decode(InterleavedMut::mono(&mut block))?.get(), 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn seek(&mut self, position: Frame) -> Result<(), DecodeError> {
        self.position = position.get();
        self.pending = 0..0;
        self.needs_seek = true;
        if self.position < self.available_frames().get() {
            self.find_position()?;
        }
        Ok(())
    }

    /// Moves the decoder to the next part of the file, and returns `false` if there is none.
    ///
    /// Ogg files can be joined by appending one to another, and internet radio stations start a new
    /// part with each song. Each part has its own channel map, sample rate, number of frames and
    /// comments, and positions count from its start. This method can be called at any position. It
    /// reads the next part to check it, also if this one is invalid or incomplete.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`new`](Self::new). The decoder is then still in the same part,
    /// at the same position. The next call continues with the next stream whose first page is
    /// valid, and so skips one that has a different format. If the file could not be read, the next
    /// call tries the same part again.
    ///
    /// # Examples
    ///
    /// Reading a file made of two files, one after the other:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_units::SampleRate;
    /// use tutti_vorbis::{DecodeError, Decoder, Quality, SliceReader};
    ///
    /// let first = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    /// let second = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.0; 4410]);
    /// let file = [
    ///     tutti_vorbis::encode(&first, Quality::default())?,
    ///     tutti_vorbis::encode(&second, Quality::default())?,
    /// ]
    /// .concat();
    ///
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let mut parts = Vec::new();
    /// let mut block = [0.0; 1024];
    /// loop {
    ///     let start = decoder.position().get();
    ///     let result = decoder.decode(InterleavedMut::mono(&mut block));
    ///     // Also at the end of a part, the block can hold some frames.
    ///     let frames = (decoder.position().get() - start) as usize;
    ///     let _decoded = &block[..frames]; // use them here
    ///     match result {
    ///         Ok(_) if frames > 0 => {}
    ///         Ok(_) | Err(DecodeError::PartEnd) => {
    ///             // The position is now the length of this part.
    ///             parts.push((decoder.spec().sample_rate, decoder.position().get()));
    ///             if !decoder.next_part()? {
    ///                 break;
    ///             }
    ///         }
    ///         Err(error) => return Err(error.into()),
    ///     }
    /// }
    /// assert_eq!(
    ///     parts,
    ///     [(SampleRate::HZ_48000, 4800), (SampleRate::HZ_44100, 4410)],
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn next_part(&mut self) -> Result<bool, DecodeError> {
        let Some(start) = self.next_stream else {
            return Ok(false);
        };
        let previous = self.reader.stream();
        self.needs_seek = true;
        self.pending = 0..0;
        let stream = self
            .reader
            .select_stream((start, None))
            .map_err(DecodeError::from)
            .and_then(|()| Stream::open(&mut self.reader));
        match stream {
            Ok(stream) => {
                self.packet_decoder = stream.packet_decoder;
                self.spec = stream.spec;
                self.next_stream = stream.index.next_stream;
                self.index = Arc::new(stream.index);
                self.next_start = 0;
                self.position = 0;
                Ok(true)
            }
            Err(error) => {
                // After a failure of the reader, the same part is tried again.
                let next_stream = if error.is_reader_failure() {
                    Ok(Some(start))
                } else {
                    self.find_stream_after(start)
                };
                // If this fails, the reader is moved again when decoding.
                _ = self.reader.select_stream(previous);
                self.next_stream = next_stream?;
                Err(error)
            }
        }
    }

    /// Returns the position of the stream after the one whose first page is at `start`.
    fn find_stream_after(&mut self, start: u64) -> io::Result<Option<u64>> {
        self.reader.select_stream((start, None))?;
        self.reader.skip_page()?;
        self.reader.find_stream()
    }

    /// Returns the comments: the title, the artist and other texts about the audio.
    ///
    /// The next call of [`decode`](Self::decode) continues at the same
    /// [`position`](Self::position).
    ///
    /// Fields without a valid name are left out. Bytes that are not valid UTF-8 are replaced by
    /// U+FFFD.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if the comments are incomplete, or `DecodeError::Io` if
    /// the file cannot be read. The samples can still be decoded.
    ///
    /// See [`EncoderOptions`](crate::EncoderOptions#examples) for an example.
    pub fn comment_header(&mut self) -> Result<CommentHeader, DecodeError> {
        // The reader is then not at the next frame.
        self.needs_seek = true;
        self.reader.seek(self.reader.start())?;
        read_header(&mut self.reader)?;
        read_header(&mut self.reader)?;
        CommentHeader::parse(self.reader.packet())
    }

    /// Prepares the decoder for the packet that contains the frame at `position`.
    fn find_position(&mut self) -> Result<(), DecodeError> {
        self.packet_decoder.reset();
        if let Some(entry) = self.index.find(self.index.start + self.position) {
            self.reader.seek(entry.packet)?;
            // The first packet returns no samples, but the next one overlaps with it.
            self.read_packet()?;
            self.next_start = entry.end;
        }
        self.needs_seek = false;
        Ok(())
    }

    /// Decodes packets until one contains the frame at `position`, and sets `pending` to the
    /// samples from there.
    ///
    /// Returns `false` at the end of the file.
    fn decode_next_packet(&mut self) -> Result<bool, DecodeError> {
        if self.position >= self.available_frames().get() {
            return match self.index.error {
                Some(error) => Err(error.into_decode_error(self.available_frames())),
                None if self.next_stream.is_some() => Err(DecodeError::PartEnd),
                None => Ok(false),
            };
        }
        if self.needs_seek {
            self.find_position()?;
        }
        let position = self.index.start + self.position;
        // Reading the next packet after an invalid one would hide the error.
        self.needs_seek = true;
        while self.next_start <= position {
            let start = self.next_start;
            self.next_start += self.read_packet()? as u64;
            let end = self.next_start.min(self.index.end);
            if end > position {
                self.pending = (position - start) as usize..(end - start) as usize;
            }
        }
        self.needs_seek = false;
        Ok(true)
    }

    /// Reads and decodes the next packet, and returns the number of samples.
    fn read_packet(&mut self) -> Result<usize, DecodeError> {
        match self.reader.next_packet() {
            Ok(Some(_)) => {}
            Ok(None) => return Err(DecodeError::InvalidData("the file has changed")),
            Err(ReadError::Io(error)) => return Err(error.into()),
            Err(ReadError::Stream(error)) => {
                return Err(error.into_decode_error(self.position()));
            }
        }
        self.packet_decoder
            .decode(self.reader.packet())
            .map_err(DecodeError::InvalidData)
    }
}

/// The information about a stream that is necessary to decode it.
struct Stream {
    packet_decoder: PacketDecoder,
    spec: SignalSpec,
    index: StreamIndex,
}

impl Stream {
    /// Reads the stream from the position of `reader`, which is at the start of it.
    fn open<R: Read + Seek>(reader: &mut PacketReader<R>) -> Result<Self, DecodeError> {
        let identification = match reader.next_packet() {
            Ok(_) => Identification::parse(reader.packet()).ok_or(DecodeError::NotVorbis)??,
            Err(ReadError::Io(error)) => return Err(error.into()),
            Err(_) => return Err(DecodeError::NotVorbis),
        };
        let spec = SignalSpec::new(
            channel_map(identification.channel_count),
            SampleRate::new(identification.sample_rate.into())
                .ok_or(DecodeError::InvalidData("the sample rate is zero"))?,
        );
        read_header(reader)?;
        if !reader.packet().starts_with(comment_header::START) {
            return Err(DecodeError::InvalidData("the comments are missing"));
        }
        read_header(reader)?;
        let setup = Setup::parse(reader.packet(), &identification)?;
        let packet_decoder = PacketDecoder::new(&identification, setup);
        let index = StreamIndex::new(reader, &packet_decoder)?;
        Ok(Self {
            packet_decoder,
            spec,
            index,
        })
    }
}

/// Reads the next header.
fn read_header<R: Read + Seek>(reader: &mut PacketReader<R>) -> Result<(), DecodeError> {
    match reader.next_packet() {
        Ok(_) => Ok(()),
        Err(ReadError::Io(error)) => Err(error.into()),
        Err(ReadError::Stream(error)) => Err(error.into_decode_error(Frame::new(0))),
    }
}

impl StreamError {
    /// Converts the error, for a file that ends after `frames`.
    fn into_decode_error(self, frames: Frame) -> DecodeError {
        match self {
            Self::Invalid(reason) => DecodeError::InvalidData(reason),
            Self::SeveralStreams => DecodeError::Unsupported("the file has more than one stream"),
            Self::UnexpectedEnd => DecodeError::UnexpectedEnd { found: frames },
        }
    }
}
