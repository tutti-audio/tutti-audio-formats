//! Decoding of a file in blocks.

use alloc::sync::Arc;
use core::ops::Range;

use tutti_buffers::{ChannelCount, ChannelMap, InterleavedMut, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::frame_decoder::{FrameDecoder, MAX_RESERVOIR_LEN};
use crate::frame_index::{FrameIndex, IndexError, StartError};
use crate::header::{Header, Layer};
use crate::id3v1::ID3V1_LEN;
use crate::{Id3v1Tag, Id3v2Tag};
use tutti_audio_file::ByteReader;
use tutti_audio_file::io::{self, Read, Seek};

/// The number of samples to decode before a position, which affect the samples there.
///
/// The filter contains the samples of one granule of Layer III, whose blocks overlap with the one
/// before. The other layers need fewer.
const PREVIOUS_SAMPLES: u64 = 1152;

/// An error returned when an MP3 file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Reading the file failed.
    ///
    /// This cannot occur if no crate of the build enables the feature `std`.
    #[error("reading the file failed")]
    Io(#[from] io::Error),
    /// The file is not a file of MPEG Audio Layer III (MP3), II or I.
    #[error("not an MP3 file")]
    NotMp3,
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

/// Decodes an MP3 file block by block.
///
/// It starts at the first frame, and each call to [`decode`](Self::decode) continues after the
/// previous one. Use it for a file that is too long to hold in memory, or to start in the middle.
/// For a whole short file, [`decode`](crate::decode) is simpler.
///
/// A *frame* is one sample for each channel. The compressed blocks of the file, of 384, 576 or 1152
/// frames, are called MP3 frames, also in files of Layers I and II.
///
/// # Examples
///
/// Jumping to one second and reading a block from there:
///
/// ```
/// use tutti_buffers::{AudioBuf, InterleavedMut};
/// use tutti_mp3::{Decoder, SliceReader};
/// use tutti_units::{Frame, SampleRate};
///
/// # let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 96_000]);
/// # let file = tutti_mp3::encode(&audio)?;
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
    /// Creates a decoder that starts at the first frame of the file in `reader`.
    ///
    /// This reads the file to find the MP3 frames, but does not decode them. A file can have
    /// several parts, and the decoder starts with the first one. See
    /// [`next_part`](Self::next_part).
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::NotMp3`] if the file has a different format, or another error if it
    /// is not supported or cannot be read. Other errors in the file are returned when decoding it.
    ///
    /// # Examples
    ///
    /// Opening a file and asking what is in it:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, ChannelMap};
    /// use tutti_mp3::{DecodeError, Decoder, SliceReader};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.0; 44_100]);
    /// let file = tutti_mp3::encode(&audio)?;
    ///
    /// let decoder = Decoder::new(SliceReader::new(&file))?;
    /// assert_eq!(decoder.spec().channels, ChannelMap::MONO);
    /// assert_eq!(decoder.spec().sample_rate, SampleRate::HZ_44100);
    /// assert_eq!(decoder.frames(), Some(Frame::new(44_100))); // one second
    ///
    /// let error = Decoder::new(SliceReader::new(b"not audio")).unwrap_err();
    /// assert!(matches!(error, DecodeError::NotMp3));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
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

    /// Creates a second decoder for the same file, which reads from `reader`.
    ///
    /// It is for the same part of the file, and starts at its first frame. The file is not read
    /// again to find the MP3 frames, whose positions are shared.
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
    /// use tutti_mp3::Decoder;
    /// use tutti_units::Frame;
    ///
    /// # let audio = tutti_buffers::AudioBuf::from_mono(
    /// #     tutti_units::SampleRate::HZ_48000, &[0.0; 10_000]);
    /// # let file = tutti_mp3::encode(&audio)?;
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
    /// The silence that the encoder added is not counted, if the file states it.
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

    /// Returns the position of the next frame to decode, counted from the start of this part.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Decodes the next frames into `block`, and returns how many it decoded.
    ///
    /// `block` holds the channels of each frame side by side (*interleaved*). The samples can be
    /// outside the range from -1 to 1.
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
    /// use tutti_mp3::{Decoder, SliceReader};
    /// use tutti_units::SampleRate;
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 2500]);
    /// let file = tutti_mp3::encode(&audio)?;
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

    /// Moves the decoder to `position`, so that the next [`decode`](Self::decode) starts there.
    ///
    /// The following frames are the same as when decoding from the start. Seeking past the end is
    /// allowed, and there are no frames to decode after it. In a damaged file, seeking past the
    /// damage is also allowed, and the frames after it can be decoded.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read. The next call to [`decode`](Self::decode) then
    /// tries to seek to `position` again.
    ///
    /// # Examples
    ///
    /// Jumping near the end, and past it:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_mp3::{Decoder, SliceReader};
    /// use tutti_units::{Frame, SampleRate};
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    /// let file = tutti_mp3::encode(&audio)?;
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
        self.invalid_frame = None;
        if self.position < self.available_frames() {
            self.find_position()?;
        }
        self.needs_seek = false;
        Ok(())
    }

    /// Moves the decoder to the next part of the file, and returns `false` if there is none.
    ///
    /// MP3 files can be joined by appending one to another. A new part also starts where the
    /// channel count, the sample rate, the layer or the version of the format changes. Each part
    /// has its own spec, number of frames and tags, and positions count from its start. This method
    /// can be called at any position. It reads the next part to find the MP3 frames.
    ///
    /// After invalid data, the next part starts with the first MP3 frame that is found near it.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`new`](Self::new). The decoder is then still in the same part,
    /// at the same position.
    ///
    /// # Examples
    ///
    /// Reading a file made of two files, one after the other:
    ///
    /// ```
    /// use tutti_buffers::{AudioBuf, InterleavedMut};
    /// use tutti_mp3::{DecodeError, Decoder, SliceReader};
    /// use tutti_units::SampleRate;
    ///
    /// let first = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    /// let second = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.0; 4410]);
    /// let file = [tutti_mp3::encode(&first)?, tutti_mp3::encode(&second)?].concat();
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

    /// Returns the ID3v2 tag: the title, the artist, pictures and other information.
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
    /// Invalid data in the tag is not an error. The [`faults`](Id3v2Tag::faults) of the tag list
    /// the frames that are left out, and [`Id3v2Contents::Other`](crate::Id3v2Contents::Other) has
    /// the contents of frames that cannot be parsed.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_mp3::{Decoder, SliceReader};
    ///
    /// # use tutti_mp3::{EncoderOptions, Id3v2Frame};
    /// # let audio = tutti_buffers::AudioBuf::from_mono(
    /// #     tutti_units::SampleRate::HZ_48000, &[0.0]);
    /// # let file = EncoderOptions::new()
    /// #     .id3v2_frames(&[Id3v2Frame::text(*b"TIT2", "Morning")])?
    /// #     .encode(&audio)?;
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let tag = decoder.id3v2_tag()?.ok_or("the file has no tag")?;
    /// assert_eq!(tag.text(*b"TIT2"), Some("Morning")); // the title
    /// assert_eq!(tag.text(*b"TPE1"), None); // no artist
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

    /// Returns the ID3v1 tag: the title, the artist and other short texts.
    ///
    /// Returns `None` if this part of the file has none. The [`position`](Self::position) does not
    /// change.
    ///
    /// # Errors
    ///
    /// Returns `DecodeError::Io` if the file cannot be read. Can return
    /// [`DecodeError::InvalidData`] if the reader of [`with_reader`](Self::with_reader) contains a
    /// different file.
    ///
    /// # Examples
    ///
    /// The tag is the last 128 bytes of a file, and starts with `TAG`:
    ///
    /// ```
    /// use tutti_buffers::AudioBuf;
    /// use tutti_mp3::{Decoder, SliceReader};
    /// use tutti_units::SampleRate;
    ///
    /// let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    /// let mut file = tutti_mp3::encode(&audio)?;
    /// let mut tag = [0; 128];
    /// tag[..3].copy_from_slice(b"TAG");
    /// tag[3..10].copy_from_slice(b"Morning"); // the title has 30 bytes
    /// file.extend_from_slice(&tag);
    ///
    /// let mut decoder = Decoder::new(SliceReader::new(&file))?;
    /// let tag = decoder.id3v1_tag()?.ok_or("the file has no tag")?;
    /// assert_eq!(tag.title, b"Morning");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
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
        let start = frame.saturating_sub(PREVIOUS_SAMPLES.div_ceil(self.frame_len) as usize);
        // The first of them can use the data of previous ones in Layer III.
        let has_reservoir = self.index.header.layer == Layer::Third;
        let mut data_start = start;
        let mut data_len = 0;
        while has_reservoir && data_start > 0 && data_len < MAX_RESERVOIR_LEN {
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
    header.sample_count() as u64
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
    let header = Header::parse(bytes).ok_or(CHANGED)?;
    if !header.is_compatible(&index.header) || len < header.data_start() {
        return Err(CHANGED);
    }
    Ok((header, bytes))
}
