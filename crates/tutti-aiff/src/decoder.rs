//! Decoding of the bytes of an AIFF file as samples.

use core::marker::PhantomData;
use core::ops::Range;

use tutti_buffers::{ChannelCount, InterleavedMut, SampleFormat};
use tutti_units::Frame;

use crate::header::ByteOrder;
use crate::sample::{AiffSample, bytes_per_sample};
use crate::{Header, HeaderError};

/// An error returned when an AIFF file cannot be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The header is invalid, or the file is incomplete.
    #[error(transparent)]
    Header(#[from] HeaderError),
    /// The requested sample format is not the one in the file.
    #[error("the file contains {found:?} samples, not {expected:?}")]
    SampleFormatMismatch {
        /// The requested sample format.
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
    /// The number of bytes does not match the length of the block.
    #[error("the block needs {expected} bytes, but {found} were given")]
    LengthMismatch {
        /// The number of bytes needed to fill the block.
        expected: usize,
        /// The number of bytes given.
        found: usize,
    },
}

/// Decodes the bytes of an AIFF file as samples.
///
/// The decoder performs no I/O and has no position. To read a range of frames, get the location of
/// their bytes with [`byte_range`](Self::byte_range), read those bytes from the file, and pass them
/// to [`decode`](Self::decode).
///
/// This struct is created by [`Header::decoder`].
///
/// # Examples
///
/// ```
/// use tutti_buffers::{AudioBuf, InterleavedMut};
/// use tutti_units::{Frame, SampleRate};
/// use tutti_aiff::Header;
///
/// let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]))?;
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
pub struct Decoder<S: AiffSample> {
    header: Header,
    sample: PhantomData<fn() -> S>,
}

impl<S: AiffSample> Decoder<S> {
    pub(crate) fn new(header: Header) -> Result<Self, DecodeError> {
        if header.sample_format() != S::FORMAT {
            return Err(DecodeError::SampleFormatMismatch {
                expected: S::FORMAT,
                found: header.sample_format(),
            });
        }
        Ok(Self {
            header,
            sample: PhantomData,
        })
    }

    /// Returns the header of the file.
    #[must_use]
    pub const fn header(&self) -> &Header {
        &self.header
    }

    /// Returns the location of `frames` in the file, in bytes.
    ///
    /// The range is limited to the frames in the file, and is empty if there are none in `frames`.
    #[must_use]
    pub fn byte_range(&self, frames: Range<Frame>) -> Range<u64> {
        let byte_position = |frame: Frame| {
            let frame = frame.min(self.header.frames());
            self.header.data_start() + frame.get() * self.header.bytes_per_frame()
        };
        let start = byte_position(frames.start);
        let end = byte_position(frames.end).max(start);
        start..end
    }

    /// Decodes `bytes` into `block`.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::ChannelCountMismatch`] if `block` and the file have different channel
    /// counts, or [`DecodeError::LengthMismatch`] if `bytes` does not fill `block` exactly. If an
    /// error is returned, `block` is unchanged.
    pub fn decode(
        &self,
        bytes: &[u8],
        mut block: InterleavedMut<'_, S>,
    ) -> Result<(), DecodeError> {
        let channel_count = self.header.spec().channels.channels();
        if block.channels() != channel_count {
            return Err(DecodeError::ChannelCountMismatch {
                expected: channel_count,
                found: block.channels(),
            });
        }
        let expected = block.samples().len() * bytes_per_sample::<S>();
        if bytes.len() != expected {
            return Err(DecodeError::LengthMismatch {
                expected,
                found: bytes.len(),
            });
        }
        let encoded_samples = bytes.chunks_exact(bytes_per_sample::<S>());
        for (sample, encoded) in block.samples_mut().iter_mut().zip(encoded_samples) {
            if let Ok(encoded) = S::Bytes::try_from(encoded) {
                *sample = match self.header.byte_order() {
                    ByteOrder::BigEndian => S::from_be_bytes(encoded),
                    ByteOrder::LittleEndian => S::from_le_bytes(encoded),
                };
            }
        }
        Ok(())
    }
}
