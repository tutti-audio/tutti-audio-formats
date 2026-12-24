//! Encoding and decoding of whole files in memory.

#[cfg(feature = "std")]
use alloc::vec;
use alloc::vec::Vec;
use tutti_buffers::{
    AnyAudioBuf, AudioBuf, I24, Interleaved, InterleavedMut, Origin, PlanesBuf, Sample,
    SampleFormat,
};

use crate::{DecodeError, Decoder, SliceReader};
#[cfg(feature = "std")]
use crate::{EncodeError, Encoder, FlacSample};

/// The number of frames to convert at a time.
const FRAMES_PER_BLOCK: usize = 4096;
/// The maximum number of samples to allocate before decoding, because the length that a file
/// stores is not trusted.
const MAX_RESERVED_SAMPLES: usize = 1 << 20;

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
#[cfg(feature = "std")]
pub fn encode<S: FlacSample>(audio: &AudioBuf<S>) -> Result<Vec<u8>, EncodeError> {
    encode_with(Encoder::new(audio.spec())?, audio)
}

/// Encodes a buffer with an encoder that has not encoded anything.
#[cfg(feature = "std")]
pub(crate) fn encode_with<S: FlacSample>(
    mut encoder: Encoder<S>,
    audio: &AudioBuf<S>,
) -> Result<Vec<u8>, EncodeError> {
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

/// Decodes a FLAC file.
///
/// The returned buffer has the [`sample_format`](Decoder::sample_format) of the file.
///
/// # Errors
///
/// Returns an error if `file` is not a FLAC file, or is invalid or incomplete. Returns
/// [`DecodeError::PartEnd`] if it has several parts, which can have different formats. To decode the
/// valid part of a file or all of its parts, or to limit the memory for the samples, use [`Decoder`]. The samples can be
/// thousands of times larger than the file.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::SampleRate;
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[100i16, -200]);
/// let file = tutti_flac::encode(&audio)?;
/// assert_eq!(tutti_flac::decode(&file)?, audio.into());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn decode(file: &[u8]) -> Result<AnyAudioBuf, DecodeError> {
    let decoder = Decoder::new(SliceReader::new(file))?;
    match decoder.sample_format() {
        SampleFormat::I8 => decode_samples::<i8>(decoder).map(Into::into),
        SampleFormat::I16 => decode_samples::<i16>(decoder).map(Into::into),
        SampleFormat::I24 => decode_samples::<I24>(decoder).map(Into::into),
        _ => decode_samples::<i32>(decoder).map(Into::into),
    }
}

fn decode_samples<S: Sample>(
    mut decoder: Decoder<SliceReader<'_>>,
) -> Result<AudioBuf<S>, DecodeError> {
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
        samples.resize(start + FRAMES_PER_BLOCK * channel_count.count(), S::SILENCE);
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
