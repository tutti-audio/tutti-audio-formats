//! [`Decoder`]: the bytes of a WAV file's frames to samples.

use core::marker::PhantomData;
use core::ops::Range;

use tutti_buffers::{ChannelCount, InterleavedMut, Sample, SampleFormat};
use tutti_units::Frame;

use crate::sample::{WavSample, sample_bytes};
use crate::{Header, HeaderError};

/// Why bytes cannot be read as samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The header cannot be read, or the file ends before the samples it states.
    #[error(transparent)]
    Header(#[from] HeaderError),
    /// The samples are stored in another format than the one asked for.
    #[error("the file holds {found:?} samples, not {expected:?}")]
    Format {
        /// The format asked for.
        expected: SampleFormat,
        /// The file's.
        found: SampleFormat,
    },
    /// The block is not as wide as the file.
    #[error("the block is {found:?} and the file {expected:?}")]
    Width {
        /// The file's channels.
        expected: ChannelCount,
        /// The block's.
        found: ChannelCount,
    },
    /// The bytes are not those of the block's samples.
    #[error("the block takes {expected} bytes, not {found}")]
    Length {
        /// The bytes of the block's samples.
        expected: usize,
        /// The bytes given.
        found: usize,
    },
}

/// Turns the bytes of a WAV file's frames into `S`, the format they are stored in, exactly as
/// they are.
///
/// It holds no position: fetch the bytes [`byte_range`](Self::byte_range) names, from memory or a
/// file, and [`decode`](Self::decode) them. Seeking is asking for another range.
///
/// # Examples
///
/// ```
/// use tutti_buffers::{AudioBuf, InterleavedMut};
/// use tutti_units::{Frame, SampleRate};
/// use tutti_wav::Header;
///
/// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]))?;
/// let decoder = Header::parse(&file)?.decoder::<i16>()?;
///
/// let bytes = decoder.byte_range(Frame::new(1)..Frame::new(3));
/// let mut block = [0i16; 2];
/// decoder.decode(
///     &file[bytes.start as usize..bytes.end as usize],
///     InterleavedMut::mono(&mut block),
/// )?;
/// assert_eq!(block, [2, 3]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Decoder<S: WavSample> {
    header: Header,
    format: PhantomData<fn() -> S>,
}

impl<S: WavSample> Decoder<S> {
    pub(crate) fn new(header: Header) -> Result<Self, DecodeError> {
        if header.format() != S::FORMAT {
            return Err(DecodeError::Format {
                expected: S::FORMAT,
                found: header.format(),
            });
        }
        Ok(Self {
            header,
            format: PhantomData,
        })
    }

    /// The header the decoder reads by.
    #[must_use]
    pub const fn header(&self) -> &Header {
        &self.header
    }

    /// The bytes of the file that hold `frames`. Frames past the last are left out, so the range
    /// is empty from there on.
    #[must_use]
    pub fn byte_range(&self, frames: Range<Frame>) -> Range<u64> {
        let at = |frame: Frame| {
            let frame = frame.min(self.header.frames()).get();
            self.header.data_start() + frame * self.header.frame_bytes()
        };
        let start = at(frames.start);
        start..at(frames.end).max(start)
    }

    /// Reads `bytes`, whole frames of the file, into `block`.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Width`] when `block` is not as wide as the file and
    /// [`DecodeError::Length`] when `bytes` are not as many as its samples take. Nothing is
    /// written then.
    pub fn decode(
        &self,
        bytes: &[u8],
        mut block: InterleavedMut<'_, S>,
    ) -> Result<(), DecodeError> {
        let channels = self.header.spec().channels.channels();
        if block.channels() != channels {
            return Err(DecodeError::Width {
                expected: channels,
                found: block.channels(),
            });
        }
        let expected = size_of_val(block.samples());
        if bytes.len() != expected {
            return Err(DecodeError::Length {
                expected,
                found: bytes.len(),
            });
        }
        let values = bytes.chunks_exact(sample_bytes::<S>());
        for (sample, value) in block.samples_mut().iter_mut().zip(values) {
            if let Ok(value) = <S as Sample>::Bytes::try_from(value) {
                *sample = S::from_le_bytes(value);
            }
        }
        Ok(())
    }
}
