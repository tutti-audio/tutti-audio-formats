//! Decoding of a file in blocks.

use alloc::vec::Vec;
use core::ops::Range;

use tutti_buffers::{ChannelCount, InterleavedMut, Sample, SampleFormat, SignalSpec};
use tutti_units::{Frame, Samples};

use crate::byte_reader::ByteReader;
use crate::frame_decoder::{FrameDecoder, FrameError, FrameHeader, FramePosition, MAX_HEADER_LEN};
use crate::io::{self, Read, Seek};
use crate::metadata::{self, Metadata};
use crate::{ApplicationBlock, Picture, VorbisComment};

/// The maximum size of a frame in bytes, which is several times the size of the largest
/// uncompressed frame.
const MAX_FRAME_LEN: usize = 1 << 24;
/// The number of bytes in which to look for a frame one by one instead of with a binary search.
const LINEAR_SEARCH_LEN: u64 = 1 << 15;

/// An error returned when a FLAC file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Reading the file failed.
    #[error("reading the file failed")]
    #[cfg(feature = "std")]
    Io(#[from] io::Error),
    /// The file is not a FLAC file.
    #[error("not a FLAC file")]
    NotFlac,
    /// The file contains invalid data.
    #[error("the file is invalid: {0}")]
    InvalidData(&'static str),
    /// The reader of [`Decoder::with_reader`] contains a different file.
    #[error("the file has a different size")]
    DifferentFile,
    /// The file ends before the last frame.
    #[error("the file ends at frame {} of {}", found.get(), expected.get())]
    UnexpectedEnd {
        /// The number of frames according to the file.
        expected: Frame,
        /// The number of frames that could be decoded.
        found: Frame,
    },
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

#[cfg(not(feature = "std"))]
impl From<io::Error> for DecodeError {
    fn from(error: io::Error) -> Self {
        match error {}
    }
}

/// Decodes a FLAC file in blocks.
///
/// The decoder reads from any seekable reader, such as a [`File`] or a
/// [`SliceReader`](crate::SliceReader). Without the `std` feature, it only reads from a
/// [`SliceReader`](crate::SliceReader). Buffering is not necessary. The decoder starts at the first
/// frame, and each call to [`decode`](Self::decode) continues after the previous one.
///
/// # Examples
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
/// [`File`]: https://doc.rust-lang.org/std/fs/struct.File.html
#[derive(Debug)]
pub struct Decoder<R> {
    reader: ByteReader<R>,
    metadata: Metadata,
    /// The number of samples per channel in every frame except for the last, if the block size is
    /// fixed.
    fixed_block_size: u64,
    /// No frame except for the first one starts before this position.
    min_second_start: u64,
    frame_decoder: FrameDecoder,
    /// The samples of the last decoded frame that are not yet returned.
    pending: Range<usize>,
    /// The position of the samples in the next frame of the reader.
    next_start: u64,
    /// The position of the next sample to return.
    position: u64,
    /// Whether the reader is not at `position`, because seeking failed.
    needs_seek: bool,
}

/// A valid frame in the file.
#[derive(Clone, Copy, Debug)]
struct FrameLocation {
    /// The position in the file in bytes.
    offset: u64,
    /// The size in bytes.
    len: usize,
    /// The position of the first sample.
    start: u64,
    /// The position after the last sample.
    end: u64,
}

impl<R: Read + Seek> Decoder<R> {
    /// Creates a decoder for the file in `reader`.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::NotFlac`] if the file has a different format, or another error if
    /// the metadata is invalid or cannot be read.
    pub fn new(reader: R) -> Result<Self, DecodeError> {
        let mut reader = ByteReader::new(reader)?;
        let metadata = Metadata::read(&mut reader)?;
        if metadata.data_start > reader.len() {
            return Err(DecodeError::InvalidData("the metadata is incomplete"));
        }
        reader.seek(metadata.data_start)?;
        // A comment can be much larger than the frames.
        reader.release_consumed();
        // If the first frame is damaged, others can still be decoded.
        let first_block_size = FrameHeader::parse(reader.fill(MAX_HEADER_LEN)?)
            .ok()
            .map(|header| header.block_size as u64);
        let fixed_block_size = first_block_size.unwrap_or(metadata.max_block_size);
        let min_second_start = first_block_size.unwrap_or(metadata.min_block_size.max(1));
        Ok(Self {
            reader,
            metadata,
            fixed_block_size,
            min_second_start,
            frame_decoder: FrameDecoder::default(),
            pending: 0..0,
            next_start: 0,
            position: 0,
            needs_seek: false,
        })
    }

    /// Creates another decoder for the same file, which reads from `reader` and starts at the first
    /// frame.
    ///
    /// The metadata is not read again.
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
        if reader.len() != self.reader.len() {
            return Err(DecodeError::DifferentFile);
        }
        reader.seek(self.metadata.data_start)?;
        Ok(Decoder {
            reader,
            metadata: self.metadata,
            fixed_block_size: self.fixed_block_size,
            min_second_start: self.min_second_start,
            frame_decoder: FrameDecoder::default(),
            pending: 0..0,
            next_start: 0,
            position: 0,
            needs_seek: false,
        })
    }

    /// Returns the channel map and the sample rate of the file.
    #[must_use]
    pub fn spec(&self) -> SignalSpec {
        self.metadata.spec
    }

    /// Returns the sample format of the file.
    ///
    /// This is the smallest integer that holds the samples. A sample with fewer bits than the
    /// integer is stored in the most significant bits.
    #[must_use]
    pub fn sample_format(&self) -> SampleFormat {
        match self.metadata.bits_per_sample {
            ..=8 => SampleFormat::I8,
            9..=16 => SampleFormat::I16,
            17..=24 => SampleFormat::I24,
            _ => SampleFormat::I32,
        }
    }

    /// Returns the number of frames in the file, or `None` if the file does not store it.
    ///
    /// The length is unknown if the file is empty, or if its encoder was not finished.
    #[must_use]
    pub fn frames(&self) -> Option<Frame> {
        self.metadata.frames.map(Frame::new)
    }

    /// Returns the position of the next frame to decode.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Decodes the next frames into `block`, and returns the number of frames.
    ///
    /// The returned number is only less than the length of `block` at the end of the file. The
    /// remaining samples in `block` are then unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::SampleFormatMismatch`] or [`DecodeError::ChannelCountMismatch`] if
    /// `block` does not match the file. Returns another error if the file is invalid, incomplete
    /// or cannot be read. The [`position`](Self::position) is then the first frame that was not
    /// decoded, and the frames before it are in `block`.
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
        let channel_count = self.metadata.spec.channels.channels();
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
            let unused_bits = 32 - self.metadata.bits_per_sample;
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

    /// Moves the decoder to `position`.
    ///
    /// The following frames are the same as when decoding from the start, unless the file is damaged
    /// so that several of its frames contain the samples at `position`. Seeking past the end is
    /// allowed, and there are no frames to decode after it.
    ///
    /// The position is found with a binary search in the file. Its seek table is not used. If another
    /// FLAC file was appended to the file, which the format does not allow, the search can find a
    /// position in that one.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read. The next call to [`decode`](Self::decode) then
    /// tries to seek to `position` again.
    pub fn seek(&mut self, position: Frame) -> Result<(), DecodeError> {
        self.position = position.get();
        self.pending = 0..0;
        self.needs_seek = true;
        if !self.is_at_end() {
            self.find_position()?;
        }
        self.needs_seek = false;
        Ok(())
    }

    /// Reads the application blocks of the file, in their order.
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
    /// With the option `--keep-foreign-metadata`, the program `flac` keeps the chunks of a WAV file,
    /// which contain for example its loops and markers. The first block with the identifier `riff` has the start of the file, and each of the
    /// others has a chunk. Together they are a WAV file, except for the samples:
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
    /// This is for WAV files that start with `RIFF`. RF64 files also have the identifier `riff`, but
    /// store their size in another chunk. The chunks of an AIFF file have the identifier `aiff`. Their samples are in the `SSND` chunk,
    /// and the size is big-endian.
    pub fn application_blocks(&mut self) -> Result<Vec<ApplicationBlock>, DecodeError> {
        self.read_metadata(metadata::read_application_blocks)
    }

    /// Reads the Vorbis comment, which describes the audio, for example with its title and artist.
    ///
    /// Returns `None` if the file has no comment. The next call of [`decode`](Self::decode) continues
    /// at the same [`position`](Self::position).
    ///
    /// Fields without a valid name are left out. So is the field `WAVEFORMATEXTENSIBLE_CHANNEL_MASK`,
    /// which only determines the channel map of the [`spec`](Self::spec). This is also the case if its
    /// mask is invalid, or has more speakers than the file has channels. Bytes that are not valid UTF-8 are replaced by U+FFFD.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if the comment is incomplete, or `DecodeError::Io` if the
    /// file cannot be read. The samples can still be decoded.
    pub fn vorbis_comment(&mut self) -> Result<Option<VorbisComment>, DecodeError> {
        self.read_metadata(metadata::read_vorbis_comment)
    }

    /// Reads the pictures, such as the cover of the album, in the order of the file.
    ///
    /// The next call of [`decode`](Self::decode) continues at the same [`position`](Self::position).
    /// Bytes in texts that are not valid UTF-8 are replaced by U+FFFD.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::InvalidData`] if a picture is incomplete, or `DecodeError::Io` if the
    /// file cannot be read. The samples can still be decoded.
    pub fn pictures(&mut self) -> Result<Vec<Picture>, DecodeError> {
        self.read_metadata(metadata::read_pictures)
    }

    /// Calls `read`, and moves the reader back to the next frame.
    fn read_metadata<T>(
        &mut self,
        read: impl FnOnce(&mut ByteReader<R>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let offset = self.reader.offset();
        let metadata = read(&mut self.reader).and_then(|metadata| {
            self.reader.seek(offset)?;
            Ok(metadata)
        });
        // A block can be much larger than the frames.
        self.reader.release_consumed();
        // After an error, the reader is not at the next frame.
        self.needs_seek |= metadata.is_err();
        metadata
    }

    /// Moves the reader to the frame that contains `position`, or to one before it.
    fn find_position(&mut self) -> Result<(), DecodeError> {
        // The last known frame that does not start after the position. The first frame may be
        // damaged, which is an error when decoding it. Its size in bytes is not known yet.
        let mut before = FrameLocation {
            offset: self.metadata.data_start,
            len: 0,
            start: 0,
            end: self.min_second_start,
        };
        // Every frame from here on starts after the position.
        let mut end = self.reader.len();
        while end.saturating_sub(before.offset) > LINEAR_SEARCH_LEN {
            let middle = before.offset + (end - before.offset) / 2;
            match self.find_frame(middle..end, before.end)? {
                Some(frame) if frame.start <= self.position => before = frame,
                _ => end = middle,
            }
        }
        while before.end <= self.position {
            let next = before.offset + before.len as u64;
            match self.find_frame(next..end, before.end)? {
                Some(frame) if frame.start <= self.position => before = frame,
                _ => break,
            }
        }
        self.reader.seek(before.offset)?;
        self.next_start = before.start;
        Ok(())
    }

    fn is_at_end(&self) -> bool {
        self.metadata
            .frames
            .is_some_and(|frames| self.position >= frames)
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
            if self.reader.fill(1)?.is_empty() {
                return match self.metadata.frames {
                    Some(_) => Err(self.unexpected_end()),
                    None => Ok(false),
                };
            }
            let (start, end) = match self.read_frame(MAX_FRAME_LEN)? {
                Ok(frame) if frame.start != self.next_start => {
                    return Err(DecodeError::InvalidData("a frame has the wrong position"));
                }
                Ok(frame)
                    if self
                        .metadata
                        .frames
                        .is_some_and(|frames| frame.end > frames) =>
                {
                    return Err(DecodeError::InvalidData(
                        "a frame ends after the length of the file",
                    ));
                }
                Ok(frame) => {
                    self.reader.consume(frame.len);
                    (frame.start, frame.end)
                }
                Err(FrameError::Incomplete) if self.reader.fill(0)?.len() >= MAX_FRAME_LEN => {
                    return Err(DecodeError::InvalidData("a frame is too large"));
                }
                Err(FrameError::Incomplete) => return Err(self.unexpected_end()),
                Err(FrameError::Invalid(reason)) => return Err(DecodeError::InvalidData(reason)),
            };
            self.next_start = end;
            if end > self.position {
                self.pending = (self.position - start) as usize..(end - start) as usize;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn unexpected_end(&self) -> DecodeError {
        match self.metadata.frames {
            Some(frames) => DecodeError::UnexpectedEnd {
                expected: Frame::new(frames),
                found: Frame::new(self.next_start),
            },
            None => DecodeError::InvalidData("the last frame is incomplete"),
        }
    }

    /// Returns the first valid frame that starts in the byte range `offsets`, and whose samples do
    /// not start before `min_start`.
    ///
    /// The next frame must follow it, because samples can contain the bytes of a valid frame. A
    /// frame before damaged data is therefore not found, but can be decoded after the one before.
    fn find_frame(
        &mut self,
        offsets: Range<u64>,
        min_start: u64,
    ) -> Result<Option<FrameLocation>, DecodeError> {
        self.reader.seek(offsets.start)?;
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
        Ok(FrameHeader::parse(following).is_ok_and(|header| self.start_of(&header) == frame.end))
    }

    /// Returns the position of the first sample of a frame.
    fn start_of(&self, header: &FrameHeader) -> u64 {
        match header.position {
            FramePosition::FrameNumber(number) if self.has_frame_number(header) => {
                number * self.fixed_block_size
            }
            FramePosition::FrameNumber(number) | FramePosition::SampleNumber(number) => number,
        }
    }

    /// Returns whether a header has the number of the frame, and not that of its first sample.
    fn has_frame_number(&self, header: &FrameHeader) -> bool {
        // Before 2007, encoders did not mark frames of different sizes, and also stored the
        // number of samples (RFC 9639, appendix B.1).
        matches!(header.position, FramePosition::FrameNumber(_))
            && self.metadata.min_block_size == self.metadata.max_block_size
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
        let bits_per_sample = self.metadata.bits_per_sample;
        if header.channel_coding.channel_count() != self.metadata.spec.channels.channels().count()
            || header
                .bits_per_sample
                .is_some_and(|bits| bits != bits_per_sample)
            || header
                .sample_rate
                .is_some_and(|rate| rate != self.metadata.sample_rate)
        {
            return Ok(Err(FrameError::Invalid(
                "the format changes within the file",
            )));
        }
        // Only the last frame can have another size, and none can be larger (RFC 9639, section 8.2).
        if self.has_frame_number(&header) && header.block_size as u64 > self.fixed_block_size {
            return Ok(Err(FrameError::Invalid(
                "a frame is larger than the fixed block size",
            )));
        }
        let start = self.start_of(&header);
        let mut len = header.uncompressed_len(bits_per_sample);
        loop {
            let bytes = self.reader.fill(len)?;
            let is_last_attempt = bytes.len() < len || len >= max_len;
            match self.frame_decoder.decode(bytes, &header, bits_per_sample) {
                Err(FrameError::Incomplete) if !is_last_attempt => len = max_len.min(len * 2),
                result => {
                    return Ok(result.map(|len| FrameLocation {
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
