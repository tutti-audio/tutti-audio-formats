//! Decoding of a file in blocks.

use alloc::sync::Arc;
use core::ops::Range;

use tutti_buffers::{ChannelCount, InterleavedMut, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::channel_layout::channel_map;
use crate::comment_header::{self, CommentHeader};
use crate::io::{self, Read, Seek};
use crate::packet_decoder::PacketDecoder;
use crate::packet_reader::{PacketPosition, PacketReader, ReadError};
use crate::setup::{Identification, Setup};
use crate::stream_index::{StreamError, StreamIndex};

/// An error returned when an Ogg Vorbis file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Reading the file failed.
    #[error("reading the file failed")]
    #[cfg(feature = "std")]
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
    /// The end of the file is missing.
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

#[cfg(not(feature = "std"))]
impl From<io::Error> for DecodeError {
    fn from(error: io::Error) -> Self {
        match error {}
    }
}

/// Decodes an Ogg Vorbis file in blocks.
///
/// The decoder reads from any seekable reader, such as a [`File`] or a
/// [`SliceReader`](crate::SliceReader). Without the `std` feature, it only reads from a
/// [`SliceReader`](crate::SliceReader). Buffering is not necessary. The decoder starts at the first
/// frame, and each call to [`decode`](Self::decode) continues after the previous one.
///
/// # Examples
///
/// ```no_run
/// use std::fs::File;
/// use tutti_buffers::InterleavedMut;
/// use tutti_units::Frame;
/// use tutti_vorbis::Decoder;
///
/// let mut decoder = Decoder::new(File::open("music.ogg")?)?;
/// decoder.seek(Frame::new(48_000))?;
/// let channel_count = decoder.spec().channels.channels();
/// let mut block = vec![0.0; 1024 * channel_count.count()];
/// let frames = decoder.decode(InterleavedMut::new(&mut block, channel_count)?)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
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
}

impl<R: Read + Seek> Decoder<R> {
    /// Creates a decoder for the file in `reader`.
    ///
    /// This reads the whole file to check it, but does not decode the audio.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::NotVorbis`] if the file has a different format, or another error if
    /// the headers are invalid, not supported or cannot be read. Other errors in the file are
    /// returned when decoding it.
    pub fn new(reader: R) -> Result<Self, DecodeError> {
        let mut reader = PacketReader::new(reader)?;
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
        read_header(&mut reader)?;
        if !reader.packet().starts_with(comment_header::START) {
            return Err(DecodeError::InvalidData("the comments are missing"));
        }
        read_header(&mut reader)?;
        let setup = Setup::parse(reader.packet(), &identification)?;
        let packet_decoder = PacketDecoder::new(&identification, setup);
        let index = StreamIndex::new(&mut reader, &packet_decoder)?;
        Ok(Self {
            reader,
            packet_decoder,
            spec,
            index: Arc::new(index),
            pending: 0..0,
            next_start: 0,
            position: 0,
            needs_seek: true,
        })
    }

    /// Creates another decoder for the same file, which reads from `reader` and starts at the first
    /// frame.
    ///
    /// The file is not read again to check it, and the results are shared.
    ///
    /// Each decoder has its own position, so that several threads can decode parts of a file at the
    /// same time. The samples are the same as when decoding the file with one decoder.
    ///
    /// `reader` must have its own position. Clones of a [`File`] share theirs, so open
    /// the file again instead. If `reader` contains a different file, the samples are unspecified or
    /// decoding returns an error.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::DifferentFile`] if the size of the file is different, or
    /// `DecodeError::Io` if the file cannot be read.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::io::Cursor;
    /// use std::thread;
    ///
    /// use tutti_buffers::InterleavedMut;
    /// use tutti_vorbis::Decoder;
    /// use tutti_units::Frame;
    ///
    /// let file = std::fs::read("music.ogg")?;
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
            pending: 0..0,
            next_start: 0,
            position: 0,
            needs_seek: true,
        })
    }

    /// Returns the channel map and the sample rate of the file.
    #[must_use]
    pub fn spec(&self) -> SignalSpec {
        self.spec
    }

    /// Returns the number of frames in the file, or `None` if the file is not complete or invalid.
    #[must_use]
    pub fn frames(&self) -> Option<Frame> {
        self.index.error.is_none().then(|| self.available_frames())
    }

    /// Returns the number of frames before the first error in the file.
    fn available_frames(&self) -> Frame {
        Frame::new(self.index.end.saturating_sub(self.index.start))
    }

    /// Returns the position of the next frame to decode.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Decodes the next frames into `block`, and returns the number of frames.
    ///
    /// The returned number is only less than the length of `block` at the end of the file. The
    /// remaining samples in `block` are then unchanged. The samples can be outside the range from
    /// -1 to 1, and those of an invalid file can be infinite or NaN.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::ChannelCountMismatch`] if `block` does not match the file. Returns
    /// another error if the file is invalid, incomplete or cannot be read. The
    /// [`position`](Self::position) is then the first frame that was not decoded, and the frames
    /// before it are in `block`.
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

    /// Moves the decoder to `position`.
    ///
    /// The following frames are the same as when decoding from the start. Seeking past the end is
    /// allowed, and there are no frames to decode after it.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, or is invalid near the position. The next call
    /// to [`decode`](Self::decode) then tries to seek to `position` again.
    pub fn seek(&mut self, position: Frame) -> Result<(), DecodeError> {
        self.position = position.get();
        self.pending = 0..0;
        self.needs_seek = true;
        if self.position < self.available_frames().get() {
            self.find_position()?;
        }
        Ok(())
    }

    /// Reads the comments, which describe the audio, for example with its title and artist.
    ///
    /// The next call of [`decode`](Self::decode) continues at the same [`position`](Self::position).
    ///
    /// Fields without a valid name are left out. Bytes that are not valid UTF-8 are replaced by
    /// U+FFFD.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if the comments are incomplete, or `DecodeError::Io` if
    /// the file cannot be read. The samples can still be decoded.
    pub fn comment_header(&mut self) -> Result<CommentHeader, DecodeError> {
        // The reader is then not at the next frame.
        self.needs_seek = true;
        self.reader.seek(PacketPosition::default())?;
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
