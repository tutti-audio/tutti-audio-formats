//! Decoding of a file in blocks.

use alloc::sync::Arc;
use core::ops::Range;

use tutti_buffers::{ChannelCount, ChannelMap, InterleavedMut, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::byte_reader::ByteReader;
use crate::frame_decoder::{FrameDecoder, MAX_RESERVOIR_LEN};
use crate::frame_index::{FrameIndex, IndexError, StartError};
use crate::header::{GRANULE_LEN, Header};
use crate::id3v1::ID3V1_LEN;
use crate::io::{self, Read, Seek};
use crate::{Id3v1Tag, Id3v2Tag};

/// The number of granules that affect the samples of the next one.
///
/// The filter contains the samples of one granule, whose blocks overlap with the one before.
const PREVIOUS_GRANULES: usize = 2;

/// An error returned when an MP3 file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Reading the file failed.
    #[error("reading the file failed")]
    #[cfg(feature = "std")]
    Io(#[from] io::Error),
    /// The file is not an MP3 file.
    #[error("not an MP3 file")]
    NotMp3,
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

#[cfg(not(feature = "std"))]
impl From<io::Error> for DecodeError {
    fn from(error: io::Error) -> Self {
        match error {}
    }
}

/// Decodes an MP3 file in blocks.
///
/// The decoder reads from any seekable reader, such as a [`File`] or a
/// [`SliceReader`](crate::SliceReader). Without the `std` feature, it only reads from a
/// [`SliceReader`](crate::SliceReader). Buffering is not necessary. The decoder starts at the first
/// frame, and each call to [`decode`](Self::decode) continues after the previous one.
///
/// In this documentation, a frame is one sample of each channel. The frames of the MP3 format,
/// which contain 576 or 1152 of them, are called MP3 frames.
///
/// # Examples
///
/// ```no_run
/// use std::fs::File;
///
/// use tutti_buffers::InterleavedMut;
/// use tutti_units::Frame;
/// use tutti_mp3::Decoder;
///
/// let mut decoder = Decoder::new(File::open("music.mp3")?)?;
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
    reader: ByteReader<R>,
    index: Arc<FrameIndex>,
    frame_decoder: FrameDecoder,
    spec: SignalSpec,
    /// The number of samples of an MP3 frame.
    frame_len: u64,
    /// The MP3 frame to decode next.
    next_frame: usize,
    /// The samples of the last MP3 frame that are not yet returned.
    pending: Range<usize>,
    /// The position of the next frame to return.
    position: u64,
    /// Whether the decoder is not at `position`, because seeking or decoding failed.
    needs_seek: bool,
    /// The reason why the next MP3 frame cannot be decoded.
    invalid_frame: Option<&'static str>,
}

impl<R: Read + Seek> Decoder<R> {
    /// Creates a decoder for the file in `reader`.
    ///
    /// This reads the file to find the MP3 frames, but does not decode them. A file can have several
    /// parts, and the decoder starts with the first one. See [`next_part`](Self::next_part).
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::NotMp3`] if the file has a different format, or another error if it
    /// is not supported or cannot be read. Other errors in the file are returned when decoding it.
    pub fn new(reader: R) -> Result<Self, DecodeError> {
        let mut reader = ByteReader::new(reader)?;
        let index = FrameIndex::new(&mut reader)?;
        Ok(Self {
            spec: spec(&index.header),
            frame_len: frame_len(&index.header),
            reader,
            index: Arc::new(index),
            frame_decoder: FrameDecoder::new(),
            next_frame: 0,
            pending: 0..0,
            position: 0,
            needs_seek: false,
            invalid_frame: None,
        })
    }

    /// Creates another decoder for the same part of the same file, which reads from `reader` and
    /// starts at the first frame.
    ///
    /// The file is not read again to find the MP3 frames, whose positions are shared.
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
    /// use tutti_mp3::Decoder;
    /// use tutti_units::Frame;
    ///
    /// let file = std::fs::read("music.mp3")?;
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
        let reader = ByteReader::new(reader)?;
        if reader.len() != self.reader.len() {
            return Err(DecodeError::DifferentFile);
        }
        Ok(Decoder {
            reader,
            index: Arc::clone(&self.index),
            frame_decoder: FrameDecoder::new(),
            spec: self.spec,
            frame_len: self.frame_len,
            next_frame: 0,
            pending: 0..0,
            position: 0,
            needs_seek: false,
            invalid_frame: None,
        })
    }

    /// Returns the channel map and the sample rate of this part of the file.
    #[must_use]
    pub fn spec(&self) -> SignalSpec {
        self.spec
    }

    /// Returns the number of frames in this part of the file, or `None` if it is not complete.
    ///
    /// The contents of the MP3 frames are only checked when decoding them, so that a damaged file
    /// can have a number of frames.
    #[must_use]
    pub fn frames(&self) -> Option<Frame> {
        let is_complete = self.index.error.is_none();
        is_complete.then(|| Frame::new(self.available_frames()))
    }

    /// Returns the number of frames before the end or the first error in the structure of the file.
    fn available_frames(&self) -> u64 {
        let tag = &self.index.encoder_tag;
        let end_padding = if self.index.has_last_frame() {
            tag.end_padding
        } else {
            0
        };
        let frames = self.index.len() as u64 * self.frame_len;
        frames.saturating_sub(u64::from(tag.start_padding) + u64::from(end_padding))
    }

    /// Returns the position of the next frame to decode.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Decodes the next frames into `block`, and returns the number of frames.
    ///
    /// The returned number is only less than the length of `block` at the end of the file. At the end
    /// of a part that another one follows, this method returns [`DecodeError::PartEnd`] instead. The
    /// remaining samples in `block` are then unchanged. The samples can be outside the range from
    /// -1 to 1.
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
            if self.pending.is_empty() && !self.decode_next_frame()? {
                break;
            }
            let count = self.pending.len().min(samples.len() / channel_count);
            let (first, rest) = samples.split_at_mut(count * channel_count);
            let range = self.pending.start..self.pending.start + count;
            let outputs = [0, 1].map(|channel| self.frame_decoder.output(channel));
            if channel_count == 2 {
                let [left, right] = outputs.map(|output| &output[range.clone()]);
                let values = left.iter().zip(right);
                for (samples, (left, right)) in first.as_chunks_mut().0.iter_mut().zip(values) {
                    *samples = [*left, *right];
                }
            } else {
                first.copy_from_slice(&outputs[0][range.clone()]);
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
    /// allowed, and there are no frames to decode after it. In a damaged file, seeking past the
    /// damage is also allowed, and the frames after it can be decoded.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read. The next call to [`decode`](Self::decode) then
    /// tries to seek to `position` again.
    pub fn seek(&mut self, position: Frame) -> Result<(), DecodeError> {
        self.position = position.get();
        self.pending = 0..0;
        self.needs_seek = true;
        self.invalid_frame = None;
        if self.position < self.available_frames() {
            self.find_position()?;
        }
        self.needs_seek = false;
        Ok(())
    }

    /// Moves the decoder to the first frame of the next part of the file, and returns `false` if there
    /// is none.
    ///
    /// MP3 files can be joined by appending one to another. A new part also starts where the channel
    /// count, the sample rate or the version of the format changes. Each part has its own spec, number
    /// of frames and tags, and positions count from its start. This method can be called at any
    /// position. It reads the next part to find the MP3 frames.
    ///
    /// After invalid data, the next part starts with the first MP3 frame that is found near it.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`new`](Self::new). The decoder is then still in the same part, at
    /// the same position.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::fs::File;
    ///
    /// use tutti_buffers::InterleavedMut;
    /// use tutti_mp3::{DecodeError, Decoder};
    ///
    /// let mut decoder = Decoder::new(File::open("music.mp3")?)?;
    /// loop {
    ///     let channel_count = decoder.spec().channels.channels();
    ///     let mut block = vec![0.0; 1024 * channel_count.count()];
    ///     let start = decoder.position().get();
    ///     let result = decoder.decode(InterleavedMut::new(&mut block, channel_count)?);
    ///     // There can be frames before the end of the part.
    ///     let frames = decoder.position().get() - start;
    ///     println!("{frames} frames with {:?}", decoder.spec());
    ///     match result {
    ///         Ok(_) if frames == 0 => break,
    ///         Ok(_) => {}
    ///         Err(DecodeError::PartEnd) => _ = decoder.next_part()?,
    ///         Err(error) => return Err(error.into()),
    ///     }
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn next_part(&mut self) -> Result<bool, DecodeError> {
        // If this fails, the decoder can continue, because it seeks to each MP3 frame.
        let Some(index) = self.index.next_part(&mut self.reader)? else {
            return Ok(false);
        };
        self.spec = spec(&index.header);
        self.frame_len = frame_len(&index.header);
        self.index = Arc::new(index);
        self.frame_decoder.reset();
        self.next_frame = 0;
        self.pending = 0..0;
        self.position = 0;
        self.needs_seek = false;
        self.invalid_frame = None;
        Ok(true)
    }

    /// Reads the ID3v2 tag, which contains the title, the artist, pictures and other information.
    ///
    /// Returns `None` if this part of the file has none. If it has several, this is the first one
    /// before the audio, or the last one at the end of the file. Tags of version 2.2 to 2.4 are
    /// supported.
    /// Also returns `None` if the tag has version 2.2 and is compressed as a whole, because the
    /// specification requires to ignore it.
    ///
    /// The [`position`](Self::position) does not change.
    ///
    /// # Errors
    ///
    /// Returns `DecodeError::Io` if the file cannot be read. Can return
    /// [`DecodeError::InvalidData`] if the reader of [`with_reader`](Self::with_reader) contains a
    /// different file.
    ///
    /// Invalid data in the tag is not an error. The [`faults`](Id3v2Tag::faults) of the tag list the
    /// frames that are left out, and [`Id3v2Contents::Other`](crate::Id3v2Contents::Other) has the
    /// contents of frames that cannot be parsed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::fs::File;
    ///
    /// use tutti_mp3::Decoder;
    ///
    /// let mut decoder = Decoder::new(File::open("music.mp3")?)?;
    /// if let Some(tag) = decoder.id3v2_tag()? {
    ///     println!("Title: {}", tag.text(*b"TIT2").unwrap_or("unknown"));
    ///     println!("Artist: {}", tag.text(*b"TPE1").unwrap_or("unknown"));
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn id3v2_tag(&mut self) -> Result<Option<Id3v2Tag>, DecodeError> {
        let Some(range) = self.index.id3.second_version.clone() else {
            return Ok(None);
        };
        let tag = self.read_tag(range)?;
        if !tag.starts_with(b"ID3") {
            return Err(CHANGED);
        }
        Ok(Id3v2Tag::parse(tag))
    }

    /// Reads the ID3v1 tag, which contains the title, the artist and other short texts.
    ///
    /// Returns `None` if this part of the file has none. The [`position`](Self::position) does not change.
    ///
    /// # Errors
    ///
    /// Returns `DecodeError::Io` if the file cannot be read. Can return
    /// [`DecodeError::InvalidData`] if the reader of [`with_reader`](Self::with_reader) contains a
    /// different file.
    pub fn id3v1_tag(&mut self) -> Result<Option<Id3v1Tag>, DecodeError> {
        let Some(start) = self.index.id3.first_version else {
            return Ok(None);
        };
        let tag = self.read_tag(start..start + ID3V1_LEN as u64)?;
        let tag = tag.as_array().and_then(Id3v1Tag::parse);
        tag.ok_or(CHANGED).map(Some)
    }

    /// Reads the bytes of a tag, whose size is not limited to that of an MP3 frame.
    fn read_tag(&mut self, range: Range<u64>) -> Result<&[u8], DecodeError> {
        let len = usize::try_from(range.end - range.start).map_err(|_| CHANGED)?;
        self.reader.seek(range.start)?;
        self.reader.fill(len)?.get(..len).ok_or(CHANGED)
    }

    /// Returns the position in the samples of all MP3 frames.
    fn sample_position(&self) -> u64 {
        self.position
            .saturating_add(self.index.encoder_tag.start_padding.into())
    }

    /// Prepares the decoder for the MP3 frames that affect the samples at `position`.
    fn find_position(&mut self) -> Result<(), DecodeError> {
        let frame = usize::try_from(self.sample_position() / self.frame_len);
        let frame = frame.unwrap_or(usize::MAX).min(self.index.len());
        let granule_count = self.index.header.granule_count();
        let start = frame.saturating_sub(PREVIOUS_GRANULES.div_ceil(granule_count));
        // The first of them can use the data of previous ones.
        let mut data_start = start;
        let mut data_len = 0;
        while data_start > 0 && data_len < MAX_RESERVOIR_LEN {
            data_start -= 1;
            let range = self.index.range(data_start);
            // The size of the checksum is not known here.
            let other_len = self.index.header.side_info_len() + 6;
            data_len += ((range.end - range.start) as usize).saturating_sub(other_len);
        }
        self.frame_decoder.reset();
        for frame in data_start..start {
            let (header, bytes) = read_frame(&mut self.reader, &self.index, frame)?;
            self.frame_decoder.skip(bytes, &header);
        }
        self.next_frame = start;
        Ok(())
    }

    /// Decodes MP3 frames until one contains the frame at `position`, and sets `pending` to the
    /// samples from there.
    ///
    /// Returns `false` at the end of the file.
    fn decode_next_frame(&mut self) -> Result<bool, DecodeError> {
        if let Some(reason) = self.invalid_frame {
            return Err(DecodeError::InvalidData(reason));
        }
        if self.needs_seek {
            self.seek(self.position())?;
        }
        let available_frames = self.available_frames();
        if self.position >= available_frames {
            return match self.index.error {
                None if self.index.has_next_part() => Err(DecodeError::PartEnd),
                None => Ok(false),
                Some(IndexError::Invalid(reason)) => Err(DecodeError::InvalidData(reason)),
                Some(IndexError::UnexpectedEnd) => Err(DecodeError::UnexpectedEnd {
                    found: Frame::new(available_frames),
                }),
            };
        }
        let position = self.sample_position();
        loop {
            let start = self.next_frame as u64 * self.frame_len;
            let (header, bytes) = read_frame(&mut self.reader, &self.index, self.next_frame)?;
            if let Err(reason) = self.frame_decoder.decode(bytes, &header) {
                // Decoding the frame again could hide the error.
                self.invalid_frame = Some(reason);
                return Err(DecodeError::InvalidData(reason));
            }
            self.next_frame += 1;
            if start + self.frame_len > position {
                let count =
                    (available_frames - self.position).min(start + self.frame_len - position);
                let first = (position - start) as usize;
                self.pending = first..first + count as usize;
                return Ok(true);
            }
        }
    }
}

impl From<StartError> for DecodeError {
    fn from(error: StartError) -> Self {
        match error {
            StartError::Io(error) => error.into(),
            StartError::NoFrames => Self::NotMp3,
            StartError::OtherLayer => Self::Unsupported("the file is not Layer III"),
        }
    }
}

/// Returns the channel map and the sample rate of an MP3 frame.
fn spec(header: &Header) -> SignalSpec {
    let channels = if header.channel_count == 1 {
        ChannelMap::MONO
    } else {
        ChannelMap::STEREO
    };
    let sample_rate = SampleRate::new(header.sample_rate.into());
    SignalSpec::new(
        channels,
        sample_rate.expect("all sample rates of the format are positive"),
    )
}

/// Returns the number of samples of an MP3 frame.
fn frame_len(header: &Header) -> u64 {
    (header.granule_count() * GRANULE_LEN) as u64
}

/// The error for a reader with other contents than when the file was opened.
const CHANGED: DecodeError = DecodeError::InvalidData("the file has changed");

/// Reads an MP3 frame.
fn read_frame<'a, R: Read + Seek>(
    reader: &'a mut ByteReader<R>,
    index: &FrameIndex,
    frame: usize,
) -> Result<(Header, &'a [u8]), DecodeError> {
    let range = index.range(frame);
    let len = (range.end - range.start) as usize;
    reader.seek(range.start)?;
    let bytes = reader.fill(len)?.get(..len).ok_or(CHANGED)?;
    let header = Header::parse(bytes).map_err(|_| CHANGED)?;
    if !header.is_compatible(&index.header) || len < header.data_start() {
        return Err(CHANGED);
    }
    Ok((header, bytes))
}
