//! Decoding of whole files in memory.

use std::io::Cursor;

use tutti_buffers::{
    AnyAudioBuf, AudioBuf, I24, Interleaved, InterleavedMut, Origin, PlanesBuf, Sample,
    SampleFormat,
};

use crate::{DecodeError, Decoder};

/// The number of frames to decode at a time.
const FRAMES_PER_BLOCK: usize = 4096;
/// The maximum number of samples to allocate before decoding, because the length that a file
/// stores is not trusted.
const MAX_RESERVED_SAMPLES: usize = 1 << 20;

/// Decodes a FLAC, MP3 or Ogg Vorbis file.
///
/// The returned buffer has the [`sample_format`](Decoder::sample_format) of the file.
///
/// # Errors
///
/// Returns an error if `file` has a different format, or is invalid or incomplete. To decode the
/// valid part of a file, use [`Decoder`].
///
/// # Examples
///
/// ```no_run
/// let audio = tutti_decode::decode(&std::fs::read("music.flac")?)?;
/// println!("{} frames", audio.frames().get());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn decode(file: &[u8]) -> Result<AnyAudioBuf, DecodeError> {
    let decoder = Decoder::new(Cursor::new(file))?;
    match decoder.sample_format() {
        SampleFormat::I8 => decode_samples::<i8>(decoder).map(Into::into),
        SampleFormat::I16 => decode_samples::<i16>(decoder).map(Into::into),
        SampleFormat::I24 => decode_samples::<I24>(decoder).map(Into::into),
        SampleFormat::I32 => decode_samples::<i32>(decoder).map(Into::into),
        _ => decode_samples::<f32>(decoder).map(Into::into),
    }
}

fn decode_samples<S: Sample>(mut decoder: Decoder<'_>) -> Result<AudioBuf<S>, DecodeError> {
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
