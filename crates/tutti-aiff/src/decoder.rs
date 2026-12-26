//! Decoding of the bytes of an AIFF file as samples.

use core::marker::PhantomData;
use core::ops::Range;

use tutti_audio_file::companding::{A_LAW, MU_LAW, decode_codes};
use tutti_buffers::{ChannelCount, InterleavedMut, Sample, SampleFormat};
use tutti_units::Frame;

use crate::compression::{FRAMES_PER_PACKET, PACKET_LEN, decode_packet, is_valid_packet};
use crate::header::Encoding;
use crate::sample::{AiffSample, bytes_per_sample};
use crate::{Compression, Header, HeaderError};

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
    /// A packet of ADPCM starts with an invalid value, because the file is damaged.
    #[error("the packet of compressed samples at frame {} is invalid", position.get())]
    InvalidPacket {
        /// The position of the first frame in the packet.
        position: Frame,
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
    ///
    /// Packets of ADPCM need to be decoded from their start, so the range contains the complete
    /// packets with these frames. See [`Header::frames_per_packet`].
    ///
    /// See [`Decoder`](Self#examples) for an example.
    #[must_use]
    pub fn byte_range(&self, frames: Range<Frame>) -> Range<u64> {
        let end = self.header.frames();
        let packets = self.packets(frames.start.min(end).get(), frames.end.min(end).get());
        let byte_position =
            |packet| self.header.data_start() + packet * self.header.bytes_per_packet();
        byte_position(packets.start)..byte_position(packets.end)
    }

    /// Returns the packets that contain the frames, also after the end of the file.
    fn packets(&self, start: u64, end: u64) -> Range<u64> {
        let frames_per_packet = self.header.frames_per_packet().get() as u64;
        let first = start / frames_per_packet;
        let last = if start < end {
            end.div_ceil(frames_per_packet)
        } else {
            first
        };
        first..last
    }

    /// Decodes the frames from `start` into `block`.
    ///
    /// `bytes` must be the [`byte_range`](Self::byte_range) of these frames.
    ///
    /// Each packet of ADPCM is decoded on its own, so the samples do not depend on where decoding
    /// starts. A packet has the 9 most significant bits of the sample before it. A decoder that
    /// continues with its own, more precise value can have slightly different samples.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::ChannelCountMismatch`] if `block` and the file have different channel
    /// counts, [`DecodeError::LengthMismatch`] if `bytes` does not have the size of the frames in
    /// `block`, or [`DecodeError::InvalidPacket`] if a compressed file is damaged. If an error is
    /// returned, `block` is unchanged.
    ///
    /// # Examples
    ///
    /// See [`Decoder`](Self#examples) for an example.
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
        let first = start.get() % self.header.frames_per_packet().get() as u64;
        let expected = self.packets(first, first + frames).end * self.header.bytes_per_packet();
        let expected = usize::try_from(expected).unwrap_or(usize::MAX);
        if bytes.len() != expected {
            return Err(DecodeError::LengthMismatch {
                expected,
                found: bytes.len(),
            });
        }
        let encoded_samples = bytes.chunks_exact(bytes_per_sample::<S>());
        let encoded_samples = encoded_samples.filter_map(|sample| S::Bytes::try_from(sample).ok());
        match self.header.encoding() {
            Encoding::BigEndian(_) => {
                for (sample, encoded) in samples.iter_mut().zip(encoded_samples) {
                    *sample = S::from_be_bytes(encoded);
                }
            }
            Encoding::LittleEndian(_) => {
                for (sample, encoded) in samples.iter_mut().zip(encoded_samples) {
                    *sample = S::from_le_bytes(encoded);
                }
            }
            Encoding::Compressed(Compression::ALaw) => decode_codes(bytes, &A_LAW, samples),
            Encoding::Compressed(Compression::MuLaw) => decode_codes(bytes, &MU_LAW, samples),
            Encoding::Compressed(Compression::ImaAdpcm) => {
                decode_packets(start, bytes, channel_count, samples)?;
            }
        }
        Ok(())
    }
}

/// Decodes packets of IMA ADPCM, the first of which contains the frame `start`.
fn decode_packets<S: Sample>(
    start: Frame,
    bytes: &[u8],
    channel_count: usize,
    mut samples: &mut [S],
) -> Result<(), DecodeError> {
    let (packets, _) = bytes.as_chunks::<PACKET_LEN>();
    let mut skipped_frames = (start.get() % FRAMES_PER_PACKET as u64) as usize;
    if let Some(index) = packets.iter().position(|packet| !is_valid_packet(packet)) {
        let frames = (index / channel_count * FRAMES_PER_PACKET) as u64;
        return Err(DecodeError::InvalidPacket {
            position: Frame::new((start.get() - skipped_frames as u64).saturating_add(frames)),
        });
    }
    // Each channel has its own packet.
    for packets in packets.chunks_exact(channel_count) {
        let len = (FRAMES_PER_PACKET - skipped_frames) * channel_count;
        let (first, rest) = samples.split_at_mut(len.min(samples.len()));
        for (channel, packet) in packets.iter().enumerate() {
            let Some(decoded) = decode_packet(packet) else {
                continue; // All packets are valid.
            };
            let samples = first.iter_mut().skip(channel).step_by(channel_count);
            for (sample, decoded) in samples.zip(&decoded[skipped_frames..]) {
                *sample = decoded.convert_to();
            }
        }
        samples = rest;
        skipped_frames = 0;
    }
    Ok(())
}
