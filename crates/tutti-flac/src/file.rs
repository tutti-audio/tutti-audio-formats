//! Encoding of whole files in memory.

use tutti_buffers::{AudioBuf, Interleaved};

use crate::{EncodeError, Encoder, FlacSample};

/// The number of frames to convert at a time.
const FRAMES_PER_BLOCK: usize = 4096;

/// Encodes a buffer as a FLAC file, with the default compression level.
///
/// # Errors
///
/// Returns [`EncodeError::Spec`] if a FLAC file cannot represent the channel map or sample rate of
/// `audio`.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::SampleRate;
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[100i16, -200]);
/// let file = tutti_flac::encode(&audio)?;
/// assert!(file.starts_with(b"fLaC"));
/// # Ok::<(), tutti_flac::EncodeError>(())
/// ```
#[expect(
    clippy::missing_panics_doc,
    reason = "each block has the length of its frames, so no `expect` can fail"
)]
pub fn encode<S: FlacSample>(audio: &AudioBuf<S>) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = Encoder::<S>::new(audio.spec())?;
    let mut file = encoder.header().as_bytes().to_vec();
    let channel_count = audio.channels();
    let frames = audio.frames().get();
    let mut samples = vec![S::SILENCE; FRAMES_PER_BLOCK.min(frames) * channel_count.count()];
    for start in (0..frames).step_by(FRAMES_PER_BLOCK) {
        let end = frames.min(start + FRAMES_PER_BLOCK);
        let samples = &mut samples[..(end - start) * channel_count.count()];
        audio
            .as_planes()
            .slice(start..end)
            .interleave_into(samples)
            .expect("`samples` has the length of the block");
        let block =
            Interleaved::new(samples, channel_count).expect("`samples` contains complete frames");
        encoder.encode(block, &mut file)?;
    }
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    Ok(file)
}
