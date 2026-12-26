//! Decoding of a whole file.

use alloc::vec::Vec;
use tutti_buffers::{AudioBuf, Interleaved, InterleavedMut, Origin, PlanesBuf};

use crate::{DecodeError, Decoder, SliceReader};

/// The number of frames to decode at a time.
const FRAMES_PER_BLOCK: usize = 4096;
/// The maximum number of samples to allocate before decoding, because the length in an invalid
/// file can have any value.
const MAX_RESERVED_SAMPLES: usize = 1 << 24;

/// Decodes a whole MP3 file.
///
/// The samples are `f32`, one plane for each channel. The silence that the encoder added is removed
/// if the file states it; see [the crate page](crate#why-a-decoded-file-can-start-with-silence).
///
/// # Errors
///
/// Returns an error if `file` is not an MP3 file, is not supported, or is invalid or incomplete.
/// Returns [`DecodeError::PartEnd`] if it has several parts, which can have different sample rates.
///
/// To decode the valid part of such a file or all of its parts, use [`Decoder`]. Use it also to
/// limit the memory for the samples, which can be much larger than the file.
///
/// # Examples
///
/// ```
/// use tutti_buffers::{AudioBuf, ChannelMap};
/// use tutti_mp3::DecodeError;
/// use tutti_units::SampleRate;
///
/// # let file = tutti_mp3::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]))?;
/// let audio = tutti_mp3::decode(&file)?; // `file` holds the bytes of an MP3 file
/// assert_eq!(audio.spec().channels, ChannelMap::MONO);
/// assert_eq!(audio.frames().get(), 4800); // a tenth of a second
///
/// let error = tutti_mp3::decode(b"not audio").unwrap_err();
/// assert!(matches!(error, DecodeError::NotMp3));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[expect(
    clippy::missing_panics_doc,
    reason = "the blocks contain complete frames"
)]
pub fn decode(file: &[u8]) -> Result<AudioBuf<f32>, DecodeError> {
    let mut decoder = Decoder::new(SliceReader::new(file))?;
    let spec = decoder.spec();
    let channel_count = spec.channels.channels();
    let mut samples = Vec::new();
    if let Some(frames) = decoder.frames() {
        let len = usize::try_from(frames.get()).unwrap_or(usize::MAX);
        let len = len.saturating_mul(channel_count.count());
        samples.reserve(len.min(MAX_RESERVED_SAMPLES));
    }
    loop {
        let start = samples.len();
        samples.resize(start + FRAMES_PER_BLOCK * channel_count.count(), 0.0);
        let block = InterleavedMut::new(&mut samples[start..], channel_count)
            .expect("`samples` contains complete frames");
        let frames = decoder.decode(block)?;
        samples.truncate(start + frames.get() * channel_count.count());
        if frames.get() == 0 {
            break;
        }
    }
    let samples =
        Interleaved::new(&samples, channel_count).expect("`samples` contains complete frames");
    let planes = PlanesBuf::from_interleaved(samples);
    Ok(AudioBuf::from_parts(planes, spec, Origin::Stated)
        .expect("the samples have the channel count of the file"))
}
