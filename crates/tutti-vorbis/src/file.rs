//! Decoding of a whole file.

use alloc::vec::Vec;
use tutti_buffers::{AudioBuf, Interleaved, InterleavedMut, Origin, PlanesBuf};

use crate::{DecodeError, Decoder, SliceReader};

/// The number of frames to decode at a time.
const FRAMES_PER_BLOCK: usize = 4096;
/// The maximum number of samples to allocate before decoding, because the length in an invalid
/// file can have any value.
const MAX_RESERVED_SAMPLES: usize = 1 << 24;

/// Decodes an Ogg Vorbis file.
///
/// # Errors
///
/// Returns an error if `file` is not an Ogg Vorbis file, is not supported, or is invalid or
/// incomplete. Returns [`DecodeError::PartEnd`] if it has several parts, which can have different
/// channel maps and sample rates. To decode these or the valid part of a file, or to limit the memory
/// for the samples, use [`Decoder`]. The samples can be millions of times larger than an
/// invalid file, and running out of memory stops the program.
///
/// # Examples
///
/// ```no_run
/// let file = std::fs::read("music.ogg")?;
/// let audio = tutti_vorbis::decode(&file)?;
/// println!("{} frames", audio.frames().get());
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
