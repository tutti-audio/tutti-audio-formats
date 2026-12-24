//! Decoding of the bytes of a WAV file as samples.

use core::marker::PhantomData;
use core::ops::Range;

use tutti_buffers::{ChannelCount, InterleavedMut, Sample, SampleFormat};
use tutti_units::Frame;

use crate::compression::{A_LAW, MU_LAW};
use crate::header::Encoding;
use crate::sample::{WavSample, bytes_per_sample};
use crate::{Header, HeaderError};

/// An error returned when a WAV file cannot be decoded.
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
    /// A block of ADPCM starts with invalid values, because the file is damaged.
    #[error("the block of compressed samples at frame {} is invalid", position.get())]
    InvalidBlock {
        /// The position of the first frame in the block.
        position: Frame,
    },
}

/// Decodes the bytes of a WAV file as samples.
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
/// use tutti_wav::Header;
///
/// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3, 4]))?;
/// let decoder = Header::parse(&file)?.decoder::<i16>()?;
///
/// let start = Frame::new(1);
/// let bytes = decoder.byte_range(start..Frame::new(3));
/// let mut block = [0i16; 2];
/// decoder.decode(
///     start,
///     &file[bytes.start as usize..bytes.end as usize],
///     InterleavedMut::mono(&mut block),
/// )?;
/// assert_eq!(block, [2, 3]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Decoder<S: WavSample> {
    header: Header,
    sample: PhantomData<fn() -> S>,
}

impl<S: WavSample> Decoder<S> {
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
    ///
    /// Blocks of ADPCM need to be decoded from their start, so the range contains the complete blocks
    /// with these frames. See [`Header::frames_per_block`].
    #[must_use]
    pub fn byte_range(&self, frames: Range<Frame>) -> Range<u64> {
        let end = self.header.frames();
        let start = frames.start.min(end);
        let blocks = self.blocks(start.get(), frames.end.min(end).get());
        self.byte_position(blocks.start)..self.byte_position(blocks.end)
    }

    /// Returns the blocks that contain the frames, also after the end of the file.
    fn blocks(&self, start: u64, end: u64) -> Range<u64> {
        let frames_per_block = self.header.frames_per_block().get() as u64;
        let first = start / frames_per_block;
        let last = if start < end {
            end.div_ceil(frames_per_block)
        } else {
            first
        };
        first..last
    }

    /// Returns the position of the start of a block in the file, or the end of the samples.
    fn byte_position(&self, block: u64) -> u64 {
        let offset = block.saturating_mul(self.header.bytes_per_block());
        let position = self.header.data_start().saturating_add(offset);
        // The last block can be shorter.
        position.min(self.header.data_end())
    }

    /// Decodes the frames from `start` into `block`.
    ///
    /// `bytes` must be the [`byte_range`](Self::byte_range) of these frames.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::ChannelCountMismatch`] if `block` and the file have different channel
    /// counts, [`DecodeError::LengthMismatch`] if `bytes` does not have the size of the frames in
    /// `block`, or [`DecodeError::InvalidBlock`] if a compressed file is damaged. If an error is
    /// returned, `block` is unchanged.
    pub fn decode(
        &self,
        start: Frame,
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
        let channel_count = channel_count.count();
        let samples = block.samples_mut();
        let frames = (samples.len() / channel_count) as u64;
        let end = start.get().checked_add(frames);
        let expected = if let Some(end) = end.filter(|end| *end <= self.header.frames().get()) {
            let bytes = self.byte_range(start..Frame::new(end));
            bytes.end - bytes.start
        } else {
            // These blocks are not in the file, so they have the full size.
            let first = start.get() % self.header.frames_per_block().get() as u64;
            self.blocks(first, first + frames).end * self.header.bytes_per_block()
        };
        let expected = usize::try_from(expected).unwrap_or(usize::MAX);
        if bytes.len() != expected {
            return Err(DecodeError::LengthMismatch {
                expected,
                found: bytes.len(),
            });
        }
        match self.header.encoding() {
            Encoding::Uncompressed(_) => {
                let encoded_samples = bytes.chunks_exact(bytes_per_sample::<S>());
                for (sample, encoded) in samples.iter_mut().zip(encoded_samples) {
                    if let Ok(encoded) = S::Bytes::try_from(encoded) {
                        *sample = S::from_le_bytes(encoded);
                    }
                }
            }
            Encoding::ALaw => decode_codes(bytes, &A_LAW, samples),
            Encoding::MuLaw => decode_codes(bytes, &MU_LAW, samples),
            Encoding::Adpcm(adpcm) => {
                let frames_per_block = self.header.frames_per_block().get();
                let blocks = bytes.chunks(self.header.bytes_per_block() as usize);
                let is_invalid = |block| !adpcm.is_valid(block, channel_count);
                let mut skipped_frames = (start.get() % frames_per_block as u64) as usize;
                if let Some(index) = blocks.clone().position(is_invalid) {
                    let first = start.get() - skipped_frames as u64;
                    let position = first.saturating_add((index * frames_per_block) as u64);
                    return Err(DecodeError::InvalidBlock {
                        position: Frame::new(position),
                    });
                }
                let mut samples = samples;
                for block in blocks {
                    let len = (frames_per_block - skipped_frames) * channel_count;
                    let (first, rest) = samples.split_at_mut(len.min(samples.len()));
                    adpcm.decode(block, channel_count, skipped_frames, first);
                    samples = rest;
                    skipped_frames = 0;
                }
            }
        }
        Ok(())
    }
}

/// Decodes each of `codes` with a table.
fn decode_codes<S: WavSample>(codes: &[u8], table: &[i16; 256], samples: &mut [S]) {
    for (sample, code) in samples.iter_mut().zip(codes) {
        *sample = table[usize::from(*code)].convert_to();
    }
}
