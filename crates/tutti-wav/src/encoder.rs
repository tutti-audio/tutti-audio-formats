//! [`Encoder`]: samples to the bytes of a WAV file.

use alloc::vec::Vec;
use core::marker::PhantomData;

use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::channels::Stated;
use crate::header::{AMBISONIC_TAIL, EXTENSIBLE, FLOAT, KSDATAFORMAT_TAIL, PCM};
use crate::sample::{WavSample, sample_bytes};

/// Why a WAV file cannot state a [`SignalSpec`].
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecError {
    /// The signal has no channels.
    #[error("a WAV file has at least one channel")]
    NoChannels,
    /// One frame is more bytes than the 16-bit field that states its size holds.
    #[error("a frame of {0:?} is more than 65535 bytes")]
    TooManyChannels(ChannelCount),
    /// The rate is not a whole number of hertz that fits 32 bits.
    #[error("a WAV file states its rate in whole hertz up to 4294967295, not {}", .0.get())]
    SampleRate(SampleRate),
    /// A second of the signal is more bytes than the 32-bit field that states them holds.
    #[error("a second of the signal is more than 4294967295 bytes")]
    ByteRate,
    /// The file cannot say what the channels are. A WAV file lists speakers in the order of its
    /// mask's bits and has no bit for some, and its ambisonic form is Furse-Malham's of order 1 to 3.
    ///
    /// Reorder the channels, or write them as [`ChannelMap::Discrete`], which says only how many
    /// there are.
    #[error("a WAV file cannot state this channel map")]
    ChannelMap,
}

/// Why samples cannot go into a WAV file.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The file cannot state the signal's channels or rate.
    #[error(transparent)]
    Spec(#[from] SpecError),
    /// The block is not as wide as the file.
    #[error("the block is {found:?} and the file {expected:?}")]
    Width {
        /// The file's channels.
        expected: ChannelCount,
        /// The block's.
        found: ChannelCount,
    },
    /// The file would pass the 4 GiB its 32-bit sizes hold.
    #[error("a WAV file of this shape ends at frame {}", max.get())]
    TooLong {
        /// The most frames a file of this shape holds.
        max: Frame,
    },
}

/// The most bytes a header takes: `RIFF` and `WAVE` (12), an extensible `fmt ` (48), `fact` (12)
/// and the head of `data` (8).
const MAX_HEADER: usize = 80;

/// The header of a WAV file: the bytes from its start to its first sample.
///
/// It holds the sizes of the file, so it changes as the file grows, and its length does not:
/// write a new one over the old at the start of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderBytes {
    bytes: [u8; MAX_HEADER],
    len: usize,
}

impl HeaderBytes {
    const EMPTY: Self = Self {
        bytes: [0; MAX_HEADER],
        len: 0,
    };

    fn put(&mut self, bytes: &[u8]) {
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }

    /// The bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl AsRef<[u8]> for HeaderBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

/// Turns blocks of `S` into the bytes of a WAV file, exactly as they are.
///
/// A file is its [`header`](Self::header), then the bytes of each [`encode`](Self::encode), then
/// those of [`finish`](Self::finish). How the samples are cut into blocks does not change the
/// bytes. The encoder does no I/O: put the bytes in memory, a file or a socket.
///
/// The header states the file's sizes, so write [`header`](Self::header) first to take its place
/// and the one `finish` returns over it at the end. Writing a fresh `header` over it now and then
/// while recording leaves a file that reads up to that point if the program dies.
///
/// The file is a plain PCM one where that says everything (mono or stereo of at most 16 bits) and
/// `WAVE_FORMAT_EXTENSIBLE` otherwise. It is at most 4 GiB; RF64 is not written.
///
/// # Examples
///
/// ```
/// use std::io::{Cursor, Seek, Write};
/// use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_wav::Encoder;
///
/// let mut file = Cursor::new(Vec::new()); // or a `std::fs::File`
/// let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_48000);
/// let mut encoder = Encoder::<i16>::new(spec)?;
/// file.write_all(encoder.header().as_slice())?;
///
/// let mut bytes = Vec::new();
/// for block in [[1i16, -1, 2, -2], [3, -3, 4, -4]] {
///     bytes.clear();
///     encoder.encode(Interleaved::new(&block, ChannelCount::STEREO)?, &mut bytes)?;
///     file.write_all(&bytes)?;
/// }
///
/// bytes.clear();
/// let header = encoder.finish(&mut bytes);
/// file.write_all(&bytes)?;
/// file.rewind()?;
/// file.write_all(header.as_slice())?;
/// assert_eq!(file.get_ref().len(), 44 + 4 * 2 * 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct Encoder<S: WavSample> {
    channels: ChannelCount,
    rate: u32,
    bytes_per_second: u32,
    /// `None` for the plain form, which states mono or stereo by the count.
    extensible: Option<Stated>,
    frame_bytes: u16,
    frames: u64,
    format: PhantomData<fn(S)>,
}

impl<S: WavSample> Encoder<S> {
    /// The encoder of an empty file of `spec`.
    ///
    /// # Errors
    ///
    /// A [`SpecError`] when a WAV file cannot state `spec` exactly.
    pub fn new(spec: SignalSpec) -> Result<Self, SpecError> {
        let channels = spec.channels.channels();
        if channels.count() == 0 {
            return Err(SpecError::NoChannels);
        }
        let frame_bytes = u16::try_from(channels.count() * sample_bytes::<S>())
            .map_err(|_| SpecError::TooManyChannels(channels))?;
        let hz = spec.rate.get();
        let rate = hz as u32;
        if rate == 0 || f64::from(rate) != hz {
            return Err(SpecError::SampleRate(spec.rate));
        }
        let bytes_per_second = rate
            .checked_mul(u32::from(frame_bytes))
            .ok_or(SpecError::ByteRate)?;
        let stated = Stated::of(&spec.channels).ok_or(SpecError::ChannelMap)?;
        let plain = !S::IS_FLOAT
            && S::BITS <= 16
            && (spec.channels == ChannelMap::MONO || spec.channels == ChannelMap::STEREO);
        Ok(Self {
            channels,
            rate,
            bytes_per_second,
            extensible: (!plain).then_some(stated),
            frame_bytes,
            frames: 0,
            format: PhantomData,
        })
    }

    /// The encoder of a file of `spec` that already holds the frames before `at`: the next block
    /// goes there.
    ///
    /// Its [`header`](Self::header) describes those frames, so this also repairs a file whose
    /// header was never brought up to date: divide the bytes after the header by those of a
    /// frame.
    ///
    /// # Errors
    ///
    /// [`EncodeError::Spec`] as [`new`](Self::new), and [`EncodeError::TooLong`] when the file
    /// cannot hold that many frames.
    pub fn resume(spec: SignalSpec, at: Frame) -> Result<Self, EncodeError> {
        let mut encoder = Self::new(spec)?;
        encoder.advance(at.get())?;
        Ok(encoder)
    }

    /// Appends the bytes of `block` to `out`.
    ///
    /// # Errors
    ///
    /// [`EncodeError::Width`] when `block` is not as wide as the file, and
    /// [`EncodeError::TooLong`] when the file cannot hold all of it ([`remaining`](Self::remaining)
    /// says how much it can). Nothing is encoded then.
    pub fn encode(
        &mut self,
        block: Interleaved<'_, S>,
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        if block.channels() != self.channels {
            return Err(EncodeError::Width {
                expected: self.channels,
                found: block.channels(),
            });
        }
        self.advance(block.frames().get() as u64)?;
        out.reserve(size_of_val(block.samples()));
        for sample in block.samples() {
            out.extend_from_slice(sample.to_le_bytes().as_ref());
        }
        Ok(())
    }

    /// Ends the file: appends its last bytes to `out` and returns its header.
    ///
    /// The last bytes are none, or one of padding when the samples take an odd number of bytes.
    pub fn finish(self, out: &mut Vec<u8>) -> HeaderBytes {
        let pad = self.data_bytes() % 2;
        if pad == 1 {
            out.push(0);
        }
        self.header_with(pad)
    }

    /// The header of the file as it is now, without the padding [`finish`](Self::finish) may add.
    #[must_use]
    pub fn header(&self) -> HeaderBytes {
        self.header_with(0)
    }

    /// The frame the next block starts at: how many the file holds.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.frames)
    }

    /// The frames the file has room for.
    #[must_use]
    pub fn remaining(&self) -> Samples {
        Samples::saturating_from(self.max_frames() - self.frames)
    }

    fn advance(&mut self, frames: u64) -> Result<(), EncodeError> {
        let max = self.max_frames();
        match self.frames.checked_add(frames) {
            Some(end) if end <= max => {
                self.frames = end;
                Ok(())
            }
            _ => Err(EncodeError::TooLong {
                max: Frame::new(max),
            }),
        }
    }

    fn data_bytes(&self) -> u64 {
        self.frames * u64::from(self.frame_bytes)
    }

    /// The whole frames that fit when the RIFF size, which counts the header less its first 8
    /// bytes, the samples and a byte of padding, is at most `u32::MAX`.
    fn max_frames(&self) -> u64 {
        let around = self.header_len() as u64 - 8 + 1;
        (u64::from(u32::MAX) - around) / u64::from(self.frame_bytes)
    }

    const fn header_len(&self) -> usize {
        let fmt = if self.extensible.is_some() { 48 } else { 24 };
        let fact = if S::IS_FLOAT { 12 } else { 0 };
        12 + fmt + fact + 8
    }

    /// `max_frames` bounds every size below to a `u32`.
    fn header_with(&self, pad: u64) -> HeaderBytes {
        let data = self.data_bytes();
        let riff = self.header_len() as u64 - 8 + data + pad;
        let bits = S::BITS as u16;
        let tag = if S::IS_FLOAT { FLOAT } else { PCM };

        let mut h = HeaderBytes::EMPTY;
        h.put(b"RIFF");
        h.put(&(riff as u32).to_le_bytes());
        h.put(b"WAVEfmt ");
        h.put(&if self.extensible.is_some() { 40u32 } else { 16 }.to_le_bytes());
        h.put(&self.extensible.map_or(tag, |_| EXTENSIBLE).to_le_bytes());
        h.put(&(self.channels.count() as u16).to_le_bytes());
        h.put(&self.rate.to_le_bytes());
        h.put(&self.bytes_per_second.to_le_bytes());
        h.put(&self.frame_bytes.to_le_bytes());
        h.put(&bits.to_le_bytes());
        if let Some(stated) = self.extensible {
            let (mask, tail) = match stated {
                Stated::Mask(mask) => (mask, KSDATAFORMAT_TAIL),
                Stated::AmbisonicB => (0, AMBISONIC_TAIL),
            };
            h.put(&22u16.to_le_bytes());
            h.put(&bits.to_le_bytes());
            h.put(&mask.to_le_bytes());
            h.put(&u32::from(tag).to_le_bytes());
            h.put(&tail);
        }
        if S::IS_FLOAT {
            // Every format but integer PCM states its length in frames too.
            h.put(b"fact");
            h.put(&4u32.to_le_bytes());
            h.put(&(self.frames as u32).to_le_bytes());
        }
        h.put(b"data");
        h.put(&(data as u32).to_le_bytes());
        h
    }
}
