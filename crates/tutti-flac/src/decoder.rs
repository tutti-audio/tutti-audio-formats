//! Decoding of a file in blocks.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;

use md5::{Digest, Md5};
use tutti_buffers::{ChannelCount, InterleavedMut, Sample, SampleFormat, SignalSpec};
use tutti_units::{Frame, Samples};

use crate::byte_reader::ByteReader;
use crate::frame_decoder::{FrameDecoder, FrameError, FrameHeader, MAX_HEADER_LEN};
use crate::metadata::{self, Metadata, StreamFormat};
use crate::ogg::{self, OggStream, StreamError};
use crate::{ApplicationBlock, CueSheet, Picture, VorbisComment};
use tutti_audio_file::io::{self, Read, Seek};
use tutti_audio_file::ogg::CAPTURE_PATTERN;

/// The maximum size of a frame in bytes, which is several times the size of the largest
/// uncompressed frame.
const MAX_FRAME_LEN: usize = 1 << 24;
/// The number of bytes in which to look for a frame one by one instead of with a binary search.
const LINEAR_SEARCH_LEN: u64 = 1 << 15;

/// The error for a file whose streams alternate.
const SEVERAL_STREAMS: DecodeError =
    DecodeError::Unsupported("the file has several streams at the same time");

/// An error returned when a FLAC file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Reading the file failed.
    ///
    /// This cannot occur if no crate of the build enables the feature `std`.
    #[error("reading the file failed")]
    Io(#[from] io::Error),
    /// The file is not a FLAC file.
    #[error("not a FLAC file")]
    NotFlac,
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
    /// Use [`Decoder::next_part`] to decode it. The next part can have a different channel map,
    /// sample rate and sample format.
    #[error("the part of the file ends, and another one follows")]
    PartEnd,
    /// The file ends before the last frame.
    #[error("the file ends at frame {} of {}", found.get(), expected.get())]
    UnexpectedEnd {
        /// The number of frames according to the file.
        expected: Frame,
        /// The number of frames that could be decoded.
        found: Frame,
    },
    /// The file does not store a checksum of its samples.
    #[error("the file has no checksum of its samples")]
    MissingChecksum,
    /// The decoded samples are not the ones that were encoded.
    #[error("the checksum of the samples does not match")]
    ChecksumMismatch,
    /// The block and the file have different sample formats.
    #[error("the block has {expected:?} samples, but the file has {found:?} samples")]
    SampleFormatMismatch {
        /// The sample format of the block.
        expected: SampleFormat,
        /// The sample format of the file.
        found: SampleFormat,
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

/// Decodes a FLAC file block by block.
///
/// It starts at the first frame, and each call to [`decode`](Self::decode) continues after the
/// previous one. Use it for a file that is too long to hold in memory, or to start in the middle.
/// For a whole short file, [`decode`](crate::decode) is simpler.
///
/// # Examples
///
/// Jumping to the second frame and reading two frames from there:
///
/// ```
/// use std::io::Cursor;
/// use tutti_buffers::{AudioBuf, InterleavedMut};
/// use tutti_flac::Decoder;
/// use tutti_units::{Frame, SampleRate};
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]);
/// let file = tutti_flac::encode(&audio)?;
///
/// let mut decoder = Decoder::new(Cursor::new(file))?; // or a `std::fs::File`
/// decoder.seek(Frame::new(1))?;
/// let mut block = [0i16; 2];
/// decoder.decode(InterleavedMut::mono(&mut block))?;
/// assert_eq!(block, [2, 3]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Readers
///
/// The decoder reads from any seekable reader, such as a [`File`] or a
/// [`SliceReader`](crate::SliceReader) over bytes in memory. If no crate of the build enables the
/// feature `std`, it only reads from a `SliceReader`. Buffering is not necessary.
///
/// The file can also be an Ogg file with FLAC streams (RFC 9639, section 10.1).
///
/// [`File`]: https://doc.rust-lang.org/std/fs/struct.File.html
#[derive(Debug)]
pub struct Decoder<R> {
    reader: ByteReader<R>,
    metadata: Metadata,
    /// The position of the first frame of the file, or of the stream in an Ogg file.
    first_frame: FrameBoundary,
    /// The format of this part of the file.
    format: StreamFormat,
    /// The position of the first frame of this part.
    part_start: FrameBoundary,
    /// The end of the frames that were checked, all of which are in this part.
    checked: FrameBoundary,
    /// Whether another part starts at `checked`.
    has_next_part: bool,
    /// The number of samples per channel in every frame except for the last, if the block size is
    /// fixed.
    fixed_block_size: u64,
    /// No frame of this part except for the first one starts before this position in the part.
    min_second_start: u64,
    frame_decoder: FrameDecoder,
    /// The samples of the last decoded frame that are not yet returned.
    pending: Range<usize>,
    /// The position of the samples in the next frame of the reader.
    next_start: u64,
    /// The position of the next sample to return, from the start of the file.
    position: u64,
    /// Whether the reader is not at `position`, because seeking failed.
    needs_seek: bool,
    /// The position in the file of the next stream in an Ogg file.
    next_stream: Option<u64>,
    /// The end of the last frame that the metadata states, once it was decoded.
    last_frame_end: Option<u64>,
    /// Whether an error for the data after the last frame was returned.
    is_rest_reported: bool,
    /// The end of the last frame, once it is known that no audio follows it.
    audio_end: Option<u64>,
}

/// A position between two frames.
#[derive(Clone, Copy, Debug)]
struct FrameBoundary {
    /// The position in the file in bytes.
    offset: u64,
    /// The number of samples per channel before it.
    start: u64,
}

/// A valid frame in the file.
#[derive(Clone, Copy, Debug)]
struct FrameLocation {
    format: StreamFormat,
    /// The position in the file in bytes.
    offset: u64,
    /// The size in bytes.
    len: usize,
    /// The position of the first sample.
    start: u64,
    /// The position after the last sample.
    end: u64,
}

/// The properties of a file, or of a stream in an Ogg file.
struct Contents {
    metadata: Metadata,
    fixed_block_size: u64,
    min_second_start: u64,
    /// The position of the first frame.
    start: FrameBoundary,
    /// The position in the file of the next stream in an Ogg file.
    next_stream: Option<u64>,
}

impl Contents {
    /// Reads the metadata, and moves `reader` to the first frame.
    fn read(reader: &mut ByteReader<impl Read + Seek>) -> Result<Self, DecodeError> {
        const INCOMPLETE: &str = "the metadata is incomplete";
        let metadata = Metadata::read(reader).and_then(|metadata| {
            if metadata.data_start > reader.len() {
                return Err(DecodeError::InvalidData(INCOMPLETE));
            }
            Ok(metadata)
        });
        // The stream ends at the first page that is not valid.
        let stream_error = reader.stream().and_then(|stream| stream.error);
        let metadata = metadata.map_err(|error| match (error, stream_error) {
            (
                DecodeError::InvalidData(metadata::NO_FRAME | INCOMPLETE),
                Some(StreamError::SeveralStreams),
            ) => SEVERAL_STREAMS,
            (
                DecodeError::InvalidData(metadata::NO_FRAME | INCOMPLETE),
                Some(StreamError::Invalid(reason)),
            ) => DecodeError::InvalidData(reason),
            (error, _) => error,
        })?;
        reader.seek(metadata.data_start);
        // A comment can be much larger than the frames.
        reader.release_consumed();
        // If the first frame is damaged, others can still be decoded.
        let first = FrameHeader::parse(reader.fill(MAX_HEADER_LEN)?).ok();
        let first_block_size = first.as_ref().map(|header| header.block_size as u64);
        let mut contents = Self {
            metadata,
            fixed_block_size: first_block_size.unwrap_or(metadata.max_block_size),
            min_second_start: first_block_size.unwrap_or(metadata.min_block_size.max(1)),
            start: FrameBoundary {
                offset: metadata.data_start,
                start: 0,
            },
            next_stream: reader.stream().and_then(|stream| stream.next_stream),
        };
        // The recording of a live stream can start with any frame (RFC 9639, section 10.1).
        if let Some(header) = first.filter(|_| reader.stream().is_some()) {
            contents.start.start = metadata.start_of(&header, contents.fixed_block_size);
        }
        Ok(contents)
    }
}

impl<R: Read + Seek> Decoder<R> {
    /// Creates a decoder that starts at the first frame of the file in `reader`.
    ///
    /// This only reads the metadata (what the file says about its audio), except for an Ogg file,
    /// whose first stream is read to find its pages.
    ///
    /// The format can change within a file, and the decoder starts with the first part. See
    /// [`next_part`](Self::next_part).
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::NotFlac`] if the file has a different format, or another error if
    /// the metadata is invalid, not supported or cannot be read.
    ///
    /// # Examples
    ///
    /// Opening a file and asking what is in it:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, ChannelMap, SampleFormat};
    /// use tutti_flac::{DecodeError, Decoder, SliceReader};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[0i16; 44_100]);
    /// let file = tutti_flac::encode(&audio)?;
    ///
    /// let decoder = Decoder::new(SliceReader::new(&file))?;
    /// assert_eq!(decoder.spec().channels, ChannelMap::MONO);
    /// assert_eq!(decoder.spec().sample_rate, SampleRate::HZ_44100);
    /// assert_eq!(decoder.sample_format(), SampleFormat::I16);
    /// assert_eq!(decoder.frames(), Some(Frame::new(44_100))); // one second
    ///
    /// // A file of another format is refused.
    /// let error = Decoder::new(SliceReader::new(b"RIFF\0\0\0\0WAVE")).unwrap_err();
    /// assert!(matches!(error, DecodeError::NotFlac));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(reader: R) -> Result<Self, DecodeError> {
        let mut reader = ByteReader::new(reader)?;
        if reader
            .fill(CAPTURE_PATTERN.len())?
            .starts_with(CAPTURE_PATTERN)
        {
            let stream = OggStream::read(&mut reader)?;
            reader.select_stream(Some(Arc::new(stream)));
        }
        let Contents {
            metadata,
            fixed_block_size,
            min_second_start,
            start,
            next_stream,
        } = Contents::read(&mut reader)?;
        Ok(Self {
            reader,
            format: metadata.format,
            metadata,
            first_frame: start,
            part_start: start,
            checked: start,
            has_next_part: false,
            fixed_block_size,
            min_second_start,
            frame_decoder: FrameDecoder::default(),
            pending: 0..0,
            next_start: start.start,
            position: start.start,
            needs_seek: false,
            next_stream,
            last_frame_end: None,
            is_rest_reported: false,
            audio_end: None,
        })
    }

    /// Creates a second decoder for the same file, which reads from `reader`.
    ///
    /// It is for the same part of the file, and starts at its first frame. The metadata is not read
    /// again.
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
    /// ```
    /// use std::io::Cursor;
    /// use std::thread;
    ///
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_flac::Decoder;
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[5i16; 10_000]);
    /// let file = tutti_flac::encode(&audio)?;
    /// let decoder = Decoder::new(Cursor::new(&file))?;
    /// let channel_count = decoder.spec().channels.channels();
    /// let frames = decoder.frames().ok_or("the number of frames is unknown")?.get() as usize;
    ///
    /// let mut samples = vec![0i16; frames * channel_count.count()];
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
    /// # assert_eq!(samples, [5; 10_000]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// [`File`]: https://doc.rust-lang.org/std/fs/struct.File.html
    pub fn with_reader<S: Read + Seek>(&self, reader: S) -> Result<Decoder<S>, DecodeError> {
        let mut reader = ByteReader::new(reader)?;
        if reader.file_len() != self.reader.file_len() {
            return Err(DecodeError::DifferentFile);
        }
        reader.select_stream(self.reader.stream().cloned());
        reader.seek(self.part_start.offset);
        Ok(Decoder {
            reader,
            metadata: self.metadata,
            first_frame: self.first_frame,
            format: self.format,
            part_start: self.part_start,
            checked: self.checked,
            has_next_part: self.has_next_part,
            fixed_block_size: self.fixed_block_size,
            min_second_start: self.min_second_start,
            frame_decoder: FrameDecoder::default(),
            pending: 0..0,
            next_start: self.part_start.start,
            position: self.part_start.start,
            needs_seek: false,
            next_stream: self.reader.stream().and_then(|stream| stream.next_stream),
            last_frame_end: self.last_frame_end,
            is_rest_reported: false,
            audio_end: self.audio_end,
        })
    }

    /// Returns the channel map and the sample rate of this part of the file.
    #[must_use]
    pub fn spec(&self) -> SignalSpec {
        self.format.spec()
    }

    /// Returns the sample format of this part of the file.
    ///
    /// This is the smallest integer that holds the samples. A sample with fewer bits than the
    /// integer is stored in the most significant bits.
    #[must_use]
    pub fn sample_format(&self) -> SampleFormat {
        match self.format.bits_per_sample {
            ..=8 => SampleFormat::I8,
            9..=16 => SampleFormat::I16,
            17..=24 => SampleFormat::I24,
            _ => SampleFormat::I32,
        }
    }

    /// Returns the number of frames from the start of this part to the end of the file, or of the
    /// stream in an Ogg file. Returns `None` if the file does not store it.
    ///
    /// This includes the parts after this one, because the file does not state where they start.
    /// Only few files have several parts.
    ///
    /// The length is unknown if the file is empty, or if its encoder was not finished.
    #[must_use]
    pub fn frames(&self) -> Option<Frame> {
        self.metadata.frames.map(|frames| self.in_part(frames))
    }

    /// Returns the position of the next frame to decode, counted from the start of this part.
    #[must_use]
    pub fn position(&self) -> Frame {
        self.in_part(self.position)
    }

    /// Returns the position in this part of a position in the file.
    fn in_part(&self, position: u64) -> Frame {
        Frame::new(position.saturating_sub(self.part_start.start))
    }

    /// Decodes the next frames into `block`, and returns how many it decoded.
    ///
    /// `block` holds the channels of each frame side by side (*interleaved*). The returned number
    /// is only less than the length of `block` at the end of the file, and is 0 once everything is
    /// read.
    ///
    /// At the end of a part that another one follows, this method returns [`DecodeError::PartEnd`]
    /// instead. The remaining samples in `block` are then unchanged.
    ///
    /// If the file has more audio after the number of frames that it states, such as another FLAC
    /// file that was appended, this is an error once all of those frames are decoded.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::SampleFormatMismatch`] or [`DecodeError::ChannelCountMismatch`] if
    /// `block` does not match the file. Returns another error if the file is invalid, incomplete
    /// or cannot be read. The [`position`](Self::position) is then the first frame that was not
    /// decoded, and the frames before it are in `block`.
    ///
    /// # Examples
    ///
    /// Reading a file two frames at a time, until nothing is left:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_flac::{Decoder, SliceReader};
    /// use tutti_units::SampleRate;
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4, 5]);
    /// let file = tutti_flac::encode(&audio)?;
    ///
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let mut block = [0i16; 2];
    /// let mut samples = Vec::new();
    /// loop {
    ///     let frames = decoder.decode(InterleavedMut::mono(&mut block))?.get();
    ///     if frames == 0 {
    ///         break;
    ///     }
    ///     // The last block is only partly filled.
    ///     samples.extend_from_slice(&block[..frames]);
    /// }
    /// assert_eq!(samples, [1, 2, 3, 4, 5]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The block must have the sample type of the file:
    ///
    /// ```
    /// # use tutti_buffers::{AudioBuf, InterleavedMut};
    /// # use tutti_flac::{DecodeError, Decoder, SliceReader};
    /// # use tutti_units::SampleRate;
    /// # let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16]);
    /// # let file = tutti_flac::encode(&audio)?;
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let mut block = [0i32; 1]; // the file has `i16` samples
    /// let error = decoder.decode(InterleavedMut::mono(&mut block)).unwrap_err();
    /// assert!(matches!(error, DecodeError::SampleFormatMismatch { .. }));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn decode<S: Sample>(
        &mut self,
        mut block: InterleavedMut<'_, S>,
    ) -> Result<Samples, DecodeError> {
        if S::FORMAT != self.sample_format() {
            return Err(DecodeError::SampleFormatMismatch {
                expected: S::FORMAT,
                found: self.sample_format(),
            });
        }
        // This is faster than creating the channel map, which matters for small blocks.
        let channel_count = self.format.channel_count;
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
            // The conversion is exact, because the bits after those of the file are zero.
            let unused_bits = 32 - self.format.bits_per_sample;
            for (channel, values) in self.frame_decoder.channels().enumerate() {
                let samples = first.iter_mut().skip(channel).step_by(channel_count);
                for (sample, value) in samples.zip(&values[range.clone()]) {
                    *sample = ((*value as i32) << unused_bits).convert_to();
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
    /// The following frames are the same as when decoding from the start, unless the file is
    /// damaged so that several of its frames contain the samples at `position`. Seeking past the
    /// end is allowed, and there are no frames to decode after it.
    ///
    /// The position is found with a binary search in the file. Its seek table is not used. If
    /// another FLAC file was appended to the file, which the format does not allow, the search can
    /// find a position in that one. If the format changes and later changes back, seeking past the
    /// end of the part can find the frames after that, unless the end of the part was decoded
    /// before.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read. The next call to [`decode`](Self::decode) then
    /// tries to seek to `position` again.
    ///
    /// # Examples
    ///
    /// Jumping forward, and past the end:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_flac::{Decoder, SliceReader};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]);
    /// let file = tutti_flac::encode(&audio)?;
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let mut block = [0i16; 1];
    ///
    /// decoder.seek(Frame::new(3))?;
    /// decoder.decode(InterleavedMut::mono(&mut block))?;
    /// assert_eq!(block, [4]);
    ///
    /// decoder.seek(Frame::new(100))?; // allowed, there is just nothing there
    /// assert_eq!(decoder.decode(InterleavedMut::mono(&mut block))?.get(), 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn seek(&mut self, position: Frame) -> Result<(), DecodeError> {
        self.position = self.part_start.start.saturating_add(position.get());
        self.pending = 0..0;
        self.needs_seek = true;
        if !self.is_at_end() && !self.is_at_part_end() {
            self.find_position()?;
        }
        self.needs_seek = false;
        Ok(())
    }

    /// Moves the decoder to the next part of the file, and returns `false` if there is none.
    ///
    /// A new part starts where the channel count, the sample rate or the number of bits per sample
    /// changes. Positions count from its start. The metadata is that of the whole file, but the
    /// channel map in it is only used for parts with the same number of channels.
    ///
    /// In an Ogg file, the next stream is also a new part. Each stream has its own metadata.
    ///
    /// This method can be called at any position. It decodes the frames of this part that were not
    /// decoded before, because the file does not state where the next part starts. Damaged frames
    /// are left out.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, if the next stream of an Ogg file is not a
    /// valid FLAC stream, or if there is more audio after the last frame and
    /// [`decode`](Self::decode) did not return that error before. The decoder is then still in the
    /// same part, at the same position. The next call continues with the next stream whose first
    /// page is valid, and so skips one that has a different format. If the file could not be read,
    /// the next call tries the same part again.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::fs::File;
    ///
    /// use tutti_buffers::InterleavedMut;
    /// use tutti_flac::{DecodeError, Decoder};
    ///
    /// let mut decoder = Decoder::new(File::open("music.flac")?)?;
    /// loop {
    ///     let channel_count = decoder.spec().channels.channels();
    ///     let mut block = vec![0i16; 1024 * channel_count.count()];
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
        // This also decodes the frame with `pending` again.
        self.needs_seek = true;
        self.pending = 0..0;
        let Some(first) = self.find_next_part()? else {
            let has_all_frames = self
                .metadata
                .frames
                .is_some_and(|frames| self.checked.start >= frames);
            if has_all_frames && !self.is_rest_reported {
                self.check_rest(self.checked.offset)?;
            }
            return self.select_next_stream();
        };
        self.format = first.format;
        self.min_second_start = first.end - first.start;
        self.start_part(self.checked);
        Ok(true)
    }

    /// Moves the decoder to the next stream in an Ogg file, or returns `false` if there is none.
    fn select_next_stream(&mut self) -> Result<bool, DecodeError> {
        let Some(offset) = self.next_stream else {
            return Ok(false);
        };
        let previous = self.reader.stream().cloned();
        self.reader.select_stream(None);
        self.reader.seek(offset);
        let contents = OggStream::read(&mut self.reader).and_then(|stream| {
            self.reader.select_stream(Some(Arc::new(stream)));
            Contents::read(&mut self.reader)
        });
        match contents {
            Ok(contents) => {
                self.metadata = contents.metadata;
                self.first_frame = contents.start;
                self.format = contents.metadata.format;
                self.fixed_block_size = contents.fixed_block_size;
                self.min_second_start = contents.min_second_start;
                self.next_stream = contents.next_stream;
                self.last_frame_end = None;
                self.is_rest_reported = false;
                self.start_part(contents.start);
                Ok(true)
            }
            Err(error) => {
                // After a failure of the reader, the same stream is tried again.
                let next_stream = if error.is_reader_failure() {
                    Ok(Some(offset))
                } else {
                    self.reader.select_stream(None);
                    self.reader.seek(offset);
                    ogg::skip_page(&mut self.reader)
                        .and_then(|()| ogg::find_stream(&mut self.reader))
                };
                self.reader.select_stream(previous);
                self.next_stream = next_stream?;
                Err(error)
            }
        }
    }

    /// Moves the decoder to the start of a part whose format is already set.
    fn start_part(&mut self, start: FrameBoundary) {
        self.reader.seek(start.offset);
        self.part_start = start;
        self.checked = start;
        self.has_next_part = false;
        self.next_start = start.start;
        self.position = start.start;
        self.needs_seek = false;
    }

    /// Checks the frames after `checked` until the next part, and returns its first frame.
    fn find_next_part(&mut self) -> Result<Option<FrameLocation>, DecodeError> {
        while self
            .metadata
            .frames
            .is_none_or(|frames| self.checked.start < frames)
        {
            self.reader.seek(self.checked.offset);
            let frame = match self.read_frame(MAX_FRAME_LEN)? {
                // Frames can be missing before this one.
                Ok(frame) if frame.start >= self.checked.start => frame,
                _ => {
                    // The frame is damaged.
                    let offsets = self.checked.offset + 1..self.reader.len();
                    let Some(frame) = self.find_frame(offsets, self.checked.start, None)? else {
                        break;
                    };
                    frame
                }
            };
            if !self.check_format(&frame) {
                return Ok(Some(frame));
            }
        }
        Ok(None)
    }

    /// Returns whether a frame that follows the checked ones is in this part.
    fn check_format(&mut self, frame: &FrameLocation) -> bool {
        self.has_next_part = frame.format != self.format;
        self.checked = if self.has_next_part {
            FrameBoundary {
                offset: frame.offset,
                start: frame.start,
            }
        } else {
            FrameBoundary {
                offset: frame.offset + frame.len as u64,
                start: frame.end,
            }
        };
        !self.has_next_part
    }

    /// Decodes the whole file, and checks the samples against the checksum that the file stores.
    ///
    /// The checksum (MD5) is a short number computed from all samples by the encoder. Each FLAC
    /// frame also has its own checksum, which [`decode`](Self::decode) always checks. This one
    /// additionally shows errors of the encoder, and frames that were replaced by others.
    ///
    /// The [`position`](Self::position) stays the same. All parts of the file are checked, or those
    /// of the current stream in an Ogg file. If the file states its length, data after the last
    /// frame is ignored.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::ChecksumMismatch`] if the samples are different, or
    /// [`DecodeError::MissingChecksum`] if the file stores no checksum, which is optional. Returns
    /// another error if a frame is missing or invalid, or if the file cannot be read. Positions in
    /// the error count from the start of the file, and not from that of the part.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_flac::{Decoder, SliceReader};
    /// use tutti_units::SampleRate;
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]);
    /// let file = tutti_flac::encode(&audio)?;
    /// Decoder::new(SliceReader::new(&file))?.verify_checksum()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A header that was written before the samples has no checksum yet:
    ///
    /// ```
    /// use tutti_buffers::{ChannelMap, SignalSpec};
    /// use tutti_flac::{DecodeError, Decoder, Encoder, SliceReader};
    /// use tutti_units::SampleRate;
    ///
    /// let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
    /// let file = Encoder::<i16>::new(spec)?.header().as_bytes().to_vec();
    /// let error = Decoder::new(SliceReader::new(&file))?.verify_checksum().unwrap_err();
    /// assert!(matches!(error, DecodeError::MissingChecksum));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn verify_checksum(&mut self) -> Result<(), DecodeError> {
        let expected = self.metadata.checksum.ok_or(DecodeError::MissingChecksum)?;
        let offset = self.reader.offset();
        let (part_start, next_start) = (self.part_start, self.next_start);
        // The positions in errors are then those in the file.
        self.part_start = self.first_frame;
        self.next_start = self.first_frame.start;
        self.reader.seek(self.first_frame.offset);
        // Decoding continues with the samples in this one.
        let frame_decoder = core::mem::take(&mut self.frame_decoder);
        let checksum = self.compute_checksum();
        self.frame_decoder = frame_decoder;
        self.reader.seek(offset);
        self.part_start = part_start;
        self.next_start = next_start;
        if checksum? != expected {
            return Err(DecodeError::ChecksumMismatch);
        }
        Ok(())
    }

    /// Returns the checksum of the samples from the next frame to the last one.
    fn compute_checksum(&mut self) -> Result<[u8; 16], DecodeError> {
        let mut checksum = Md5::new();
        let mut bytes = Vec::new();
        while self
            .metadata
            .frames
            .is_none_or(|frames| self.next_start < frames)
            && let Some(frame) = self.read_next_frame()?
        {
            // The samples are interleaved and little-endian, with as few bytes as possible.
            let bytes_per_sample = frame.format.bits_per_sample.div_ceil(8) as usize;
            let bytes_per_frame = bytes_per_sample * frame.format.channel_count.count();
            bytes.resize((frame.end - frame.start) as usize * bytes_per_frame, 0);
            for (channel, values) in self.frame_decoder.channels().enumerate() {
                let samples = bytes[channel * bytes_per_sample..].chunks_mut(bytes_per_frame);
                for (sample, value) in samples.zip(values) {
                    let value = (*value as i32).to_le_bytes();
                    sample[..bytes_per_sample].copy_from_slice(&value[..bytes_per_sample]);
                }
            }
            checksum.update(&bytes);
            self.reader.consume(frame.len);
            self.next_start = frame.end;
        }
        Ok(checksum.finalize().into())
    }

    /// Returns the data that other programs stored in the file, in the order of the file.
    ///
    /// They are read each time, and the [`position`](Self::position) stays the same.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if a block has no identifier, or another error if the
    /// file cannot be read. Decoding can continue after an error.
    ///
    /// # Examples
    ///
    /// With the option `--keep-foreign-metadata`, the program `flac` keeps the chunks of a WAV
    /// file, which contain for example its loops and markers. The first block with the identifier
    /// `riff` has the start of the file, and each of the others has a chunk. Together they are a
    /// WAV file, except for the samples:
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_flac::Decoder;
    ///
    /// # let file = include_bytes!("../tests/data/wav_chunks.flac");
    /// let mut decoder = Decoder::new(Cursor::new(file))?;
    /// let mut wav_file = Vec::new();
    /// for block in decoder.application_blocks()? {
    ///     // The block of the `data` chunk only has the header of the chunk.
    ///     if &block.id == b"riff" && !block.data.starts_with(b"data") {
    ///         wav_file.extend_from_slice(&block.data);
    ///     }
    /// }
    /// if let Some(riff_len) = wav_file.len().checked_sub(8) {
    ///     wav_file[4..8].copy_from_slice(&(riff_len as u32).to_le_bytes());
    /// }
    /// // A parser for the metadata of WAV files can now read `wav_file`.
    /// # assert!(wav_file.starts_with(b"RIFF\xA2\0\0\0WAVEfmt "));
    /// # assert_eq!(wav_file.len(), 0xA2 + 8);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// This is for WAV files that start with `RIFF`. RF64 files also have the identifier `riff`,
    /// but store their size in another chunk. The chunks of an AIFF file have the identifier
    /// `aiff`. Their samples are in the `SSND` chunk, and the size is big-endian.
    pub fn application_blocks(&mut self) -> Result<Vec<ApplicationBlock>, DecodeError> {
        self.read_metadata(metadata::read_application_blocks)
    }

    /// Reads the Vorbis comment: the title, the artist and other texts about the audio.
    ///
    /// Returns `None` if the file has no comment. The next call of [`decode`](Self::decode)
    /// continues at the same [`position`](Self::position).
    ///
    /// Fields without a valid name are left out. So is the field
    /// `WAVEFORMATEXTENSIBLE_CHANNEL_MASK`, which only determines the channel map of the
    /// [`spec`](Self::spec). This is also the case if its mask is invalid, or has more speakers
    /// than the file has channels. Bytes that are not valid UTF-8 are replaced by U+FFFD.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if the comment is incomplete, or `DecodeError::Io` if
    /// the file cannot be read. The samples can still be decoded.
    ///
    /// See [`EncoderOptions`](crate::EncoderOptions#examples) for an example.
    pub fn vorbis_comment(&mut self) -> Result<Option<VorbisComment>, DecodeError> {
        self.read_metadata(metadata::read_vorbis_comment)
    }

    /// Reads the cue sheets (lists of the tracks of a CD, or of other positions), in the order of
    /// the file.
    ///
    /// The next call of [`decode`](Self::decode) continues at the same
    /// [`position`](Self::position). The values are not checked, so there can be some that the
    /// specification does not allow. Bytes in texts that are not valid UTF-8 are replaced by
    /// U+FFFD.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if a cue sheet is incomplete or has no lead-out, or
    /// `DecodeError::Io` if the file cannot be read. The samples can still be decoded.
    ///
    /// See [`EncoderOptions::cue_sheet`](crate::EncoderOptions::cue_sheet) for an example.
    pub fn cue_sheets(&mut self) -> Result<Vec<CueSheet>, DecodeError> {
        self.read_metadata(metadata::read_cue_sheets)
    }

    /// Reads the pictures, such as the cover of the album, in the order of the file.
    ///
    /// The next call of [`decode`](Self::decode) continues at the same
    /// [`position`](Self::position). Bytes in texts that are not valid UTF-8 are replaced by
    /// U+FFFD.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if a picture is incomplete, or `DecodeError::Io` if the
    /// file cannot be read. The samples can still be decoded.
    ///
    /// See [`EncoderOptions`](crate::EncoderOptions#examples) for an example.
    pub fn pictures(&mut self) -> Result<Vec<Picture>, DecodeError> {
        self.read_metadata(metadata::read_pictures)
    }

    /// Calls `read`, and moves the reader back to the next frame.
    fn read_metadata<T>(
        &mut self,
        read: impl FnOnce(&mut ByteReader<R>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let offset = self.reader.offset();
        let metadata = read(&mut self.reader);
        self.reader.seek(offset);
        // A block can be much larger than the frames.
        self.reader.release_consumed();
        metadata
    }

    /// Moves the reader to the frame that contains `position`, or to one before it.
    fn find_position(&mut self) -> Result<(), DecodeError> {
        // The last known frame that does not start after the position. The first frame may be
        // damaged, which is an error when decoding it. Its size in bytes is not known yet.
        let mut before = FrameLocation {
            format: self.format,
            offset: self.part_start.offset,
            len: 0,
            start: self.part_start.start,
            end: self.part_start.start + self.min_second_start,
        };
        // Every frame from here on starts after the position.
        let mut end = self.reader.len();
        while end.saturating_sub(before.offset) > LINEAR_SEARCH_LEN {
            let middle = before.offset + (end - before.offset) / 2;
            match self.find_frame(middle..end, before.end, Some(self.format))? {
                Some(frame) if frame.start <= self.position => before = frame,
                _ => end = middle,
            }
        }
        while before.end <= self.position {
            let next = before.offset + before.len as u64;
            match self.find_frame(next..end, before.end, Some(self.format))? {
                Some(frame) if frame.start <= self.position => before = frame,
                _ => break,
            }
        }
        self.reader.seek(before.offset);
        self.next_start = before.start;
        Ok(())
    }

    fn is_at_end(&self) -> bool {
        self.metadata
            .frames
            .is_some_and(|frames| self.position >= frames)
    }

    /// Returns whether the position is in another part, if the end of this one is known.
    fn is_at_part_end(&self) -> bool {
        self.has_next_part && self.position >= self.checked.start
    }

    /// Decodes frames until one contains the sample at `position`, and sets `pending` to the
    /// samples from there.
    ///
    /// Returns `false` at the end of the file.
    fn decode_next_frame(&mut self) -> Result<bool, DecodeError> {
        if self.needs_seek {
            self.seek(self.position())?;
        }
        while !self.is_at_end() {
            if self.is_at_part_end() {
                return Err(DecodeError::PartEnd);
            }
            let Some(frame) = self.read_next_frame()? else {
                break;
            };
            if frame.offset == self.checked.offset {
                self.check_format(&frame);
            }
            if frame.format != self.format {
                return Err(DecodeError::PartEnd);
            }
            self.reader.consume(frame.len);
            let FrameLocation { start, end, .. } = frame;
            self.next_start = end;
            if self.metadata.frames.is_some_and(|frames| end >= frames) {
                self.last_frame_end = Some(self.reader.offset());
            }
            if end > self.position {
                self.pending = (self.position - start) as usize..(end - start) as usize;
                return Ok(true);
            }
        }
        self.check_rest(self.last_frame_end.unwrap_or(self.reader.len()))?;
        if self.next_stream.is_some() {
            return Err(DecodeError::PartEnd);
        }
        Ok(false)
    }

    /// Decodes the frame that starts at `next_start`, without moving the reader.
    ///
    /// Returns `None` at the end of a file that does not state its length.
    fn read_next_frame(&mut self) -> Result<Option<FrameLocation>, DecodeError> {
        if self.reader.fill(1)?.is_empty() {
            // Without a container, nothing shows whether the end is missing.
            let is_missing = self
                .reader
                .stream()
                .is_some_and(|stream| stream.error.is_some());
            if self.metadata.frames.is_some() || is_missing {
                return Err(self.unexpected_end());
            }
            return Ok(None);
        }
        match self.read_frame(MAX_FRAME_LEN)? {
            Ok(frame) if frame.start != self.next_start => {
                Err(DecodeError::InvalidData("a frame has the wrong position"))
            }
            Ok(frame)
                if self
                    .metadata
                    .frames
                    .is_some_and(|frames| frame.end > frames) =>
            {
                Err(DecodeError::InvalidData(
                    "a frame ends after the length of the file",
                ))
            }
            Ok(frame) => Ok(Some(frame)),
            Err(FrameError::Incomplete) if self.reader.fill(0)?.len() >= MAX_FRAME_LEN => {
                Err(DecodeError::InvalidData("a frame is too large"))
            }
            Err(FrameError::Incomplete) => Err(self.unexpected_end()),
            Err(FrameError::Invalid(reason)) => Err(DecodeError::InvalidData(reason)),
        }
    }

    /// Returns an error if there is audio after the last frame, which ends at `end`.
    fn check_rest(&mut self, end: u64) -> Result<(), DecodeError> {
        let error = match self.reader.stream() {
            // The pages after this error can contain audio.
            Some(stream)
                if matches!(
                    stream.error,
                    Some(StreamError::SeveralStreams | StreamError::Invalid(_))
                ) =>
            {
                self.unexpected_end()
            }
            // The pages show that the data after the last frame belongs to this stream.
            Some(_) if end < self.reader.len() => {
                DecodeError::InvalidData("the Ogg stream has more frames than its metadata states")
            }
            Some(_) => return Ok(()),
            None if end >= self.reader.len() || self.audio_end == Some(end) => return Ok(()),
            // Other data, such as a tag, can follow the last frame.
            None => {
                self.reader.seek(end);
                let has_frame = self.read_frame(MAX_FRAME_LEN)?.is_ok();
                let has_file_start = metadata::has_file_start(&mut self.reader)?;
                self.reader.seek(end);
                if has_file_start {
                    DecodeError::InvalidData("another FLAC file follows the last frame")
                } else if has_frame {
                    DecodeError::InvalidData("the file has more frames than its metadata states")
                } else {
                    // The rest is not read again.
                    self.audio_end = Some(end);
                    return Ok(());
                }
            }
        };
        self.is_rest_reported = true;
        Err(error)
    }

    /// Returns the reason why the next frame is not in the file or in the stream.
    fn unexpected_end(&self) -> DecodeError {
        let stream_error = self.reader.stream().and_then(|stream| stream.error);
        match (stream_error, self.metadata.frames) {
            (Some(StreamError::SeveralStreams), _) => SEVERAL_STREAMS,
            (Some(StreamError::Invalid(reason)), _) => DecodeError::InvalidData(reason),
            (_, Some(frames)) => DecodeError::UnexpectedEnd {
                expected: self.in_part(frames),
                found: self.in_part(self.next_start),
            },
            (Some(StreamError::Missing), None) => {
                DecodeError::InvalidData("the last Ogg page is missing")
            }
            (None, None) => DecodeError::InvalidData("the last frame is incomplete"),
        }
    }

    /// Returns the first valid frame that starts in the byte range `offsets`, and whose samples do
    /// not start before `min_start`. If `format` is not `None`, frames with other formats are
    /// skipped.
    ///
    /// The next frame must follow it, because samples can contain the bytes of a valid frame. A
    /// frame before damaged data is therefore not found, but can be decoded after the one before.
    fn find_frame(
        &mut self,
        offsets: Range<u64>,
        min_start: u64,
        format: Option<StreamFormat>,
    ) -> Result<Option<FrameLocation>, DecodeError> {
        self.reader.seek(offsets.start);
        while self.reader.offset() < offsets.end {
            let bytes = self.reader.fill(MAX_HEADER_LEN)?;
            match bytes.iter().position(|&byte| byte == 0xFF) {
                Some(0) => {}
                Some(index) => {
                    self.reader.consume(index);
                    continue;
                }
                None if bytes.is_empty() => break,
                None => {
                    let len = bytes.len();
                    self.reader.consume(len);
                    continue;
                }
            }
            if let Ok(frame) = self.read_frame(0)?
                && frame.start >= min_start
                && format.is_none_or(|format| frame.format == format)
                && self.is_followed(&frame)?
            {
                return Ok(Some(frame));
            }
            self.reader.consume(1);
        }
        Ok(None)
    }

    /// Returns whether the next frame or the end of the file follows `frame`, which is at the
    /// position of the reader.
    fn is_followed(&mut self, frame: &FrameLocation) -> io::Result<bool> {
        if self.metadata.frames == Some(frame.end) {
            return Ok(true);
        }
        let bytes = self.reader.fill(frame.len + MAX_HEADER_LEN)?;
        let following = &bytes[frame.len..];
        if following.is_empty() {
            // The last frame has the wrong position, or frames are missing after it. In that case,
            // it can be decoded after the one before.
            return Ok(self.metadata.frames.is_none());
        }
        Ok(FrameHeader::parse(following).is_ok_and(|header| {
            self.metadata.start_of(&header, self.fixed_block_size) == frame.end
        }))
    }

    /// Decodes the frame at the position of the reader, without moving the reader.
    ///
    /// The frame is [`FrameError::Incomplete`] if it is larger than both `max_len` and its
    /// uncompressed samples.
    fn read_frame(&mut self, max_len: usize) -> io::Result<Result<FrameLocation, FrameError>> {
        let header = match FrameHeader::parse(self.reader.fill(MAX_HEADER_LEN)?) {
            Ok(header) => header,
            Err(error) => return Ok(Err(error)),
        };
        let Some(format) = self.metadata.format_of(&header) else {
            return Ok(Err(FrameError::Invalid("the sample rate is zero")));
        };
        let bits_per_sample = format.bits_per_sample;
        // Only the last frame can have another size, and none can be larger (RFC 9639, section 8.2).
        if self.metadata.has_frame_number(&header)
            && header.block_size as u64 > self.fixed_block_size
        {
            return Ok(Err(FrameError::Invalid(
                "a frame is larger than the fixed block size",
            )));
        }
        let start = self.metadata.start_of(&header, self.fixed_block_size);
        let mut len = header.uncompressed_len(bits_per_sample);
        loop {
            let bytes = self.reader.fill(len)?;
            let is_last_attempt = bytes.len() < len || len >= max_len;
            match self.frame_decoder.decode(bytes, &header, bits_per_sample) {
                Err(FrameError::Incomplete) if !is_last_attempt => len = max_len.min(len * 2),
                result => {
                    return Ok(result.map(|len| FrameLocation {
                        format,
                        offset: self.reader.offset(),
                        len,
                        start,
                        end: start + header.block_size as u64,
                    }));
                }
            }
        }
    }
}
