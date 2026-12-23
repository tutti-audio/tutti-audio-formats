//! [`encode`] and [`decode`]: a whole file in memory.

use alloc::vec;
use alloc::vec::Vec;

use tutti_buffers::{
    AnyAudioBuf, AudioBuf, I24, Interleaved, InterleavedMut, Origin, SampleFormat,
};
use tutti_units::{Frame, Samples};

use crate::{DecodeError, EncodeError, Encoder, Header, HeaderError, WavSample};

/// The frames converted at a time between a planar buffer and the file's interleaved bytes.
const CHUNK: usize = 1024;

/// Returns `audio` as a WAV file.
///
/// [`decode`] gives back the same samples, channels and rate.
///
/// # Errors
///
/// [`EncodeError::Spec`] when a WAV file cannot state the buffer's channels or rate, and
/// [`EncodeError::TooLong`] when it is past 4 GiB.
///
/// # Examples
///
/// ```
/// use tutti_buffers::{AnyAudioBuf, AudioBuf};
/// use tutti_units::SampleRate;
///
/// let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.5f32, -0.25]);
/// let file = tutti_wav::encode(&audio)?;
/// assert_eq!(tutti_wav::decode(&file)?, AnyAudioBuf::from(audio));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[expect(
    clippy::missing_panics_doc,
    reason = "each chunk is cut to the samples of its part, so no `expect` can fail"
)]
pub fn encode<S: WavSample>(audio: &AudioBuf<S>) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = Encoder::<S>::new(audio.spec())?;
    let mut file = encoder.header().as_slice().to_vec();
    let frames = audio.frames().get();
    let planes = audio.as_planes();
    let mut chunk = vec![S::SILENCE; CHUNK.min(frames) * audio.channels().count()];
    for start in (0..frames).step_by(CHUNK) {
        let part = planes.slice(start..frames.min(start + CHUNK));
        let samples = &mut chunk[..part.frames().get() * audio.channels().count()];
        part.interleave_into(samples)
            .expect("the slice is as long as the part's samples");
        let block = Interleaved::new(samples, audio.channels())
            .expect("the slice is whole frames of the buffer's channels");
        encoder.encode(block, &mut file)?;
    }
    let header = encoder.finish(&mut file);
    file[..header.as_slice().len()].copy_from_slice(header.as_slice());
    Ok(file)
}

/// Reads the whole WAV file `file`, in the format its samples are stored in.
///
/// # Errors
///
/// [`DecodeError::Header`] when it is not a WAV file this crate reads, or ends before the samples
/// it states. To read what a cut file holds, use [`Header::with_file_len`].
pub fn decode(file: &[u8]) -> Result<AnyAudioBuf, DecodeError> {
    let header = Header::parse(file)?;
    match header.format() {
        SampleFormat::U8 => samples::<u8>(file, header).map(Into::into),
        SampleFormat::I16 => samples::<i16>(file, header).map(Into::into),
        SampleFormat::I24 => samples::<I24>(file, header).map(Into::into),
        SampleFormat::I32 => samples::<i32>(file, header).map(Into::into),
        SampleFormat::F32 => samples::<f32>(file, header).map(Into::into),
        SampleFormat::F64 => samples::<f64>(file, header).map(Into::into),
        other => unreachable!("a header's format is one a WAV file holds, not {other:?}"),
    }
}

fn samples<S: WavSample>(file: &[u8], header: Header) -> Result<AudioBuf<S>, DecodeError> {
    let decoder = header.decoder::<S>()?;
    let all = decoder.byte_range(Frame::ZERO..header.frames());
    let cut = HeaderError::Truncated { needed: all.end };
    let bytes = usize::try_from(all.start)
        .ok()
        .zip(usize::try_from(all.end).ok())
        .and_then(|(start, end)| file.get(start..end))
        .ok_or(cut)?;

    let spec = header.spec();
    let channels = spec.channels.channels();
    let mut audio = AudioBuf::with_spec(spec, Origin::Stated);
    audio.reserve(Samples::saturating_from(header.frames().get()));
    let mut chunk = vec![S::SILENCE; CHUNK * channels.count()];
    for bytes in bytes.chunks(size_of_val(chunk.as_slice())) {
        let samples = &mut chunk[..bytes.len() / size_of::<S>()];
        let block = InterleavedMut::new(samples, channels)
            .expect("the bytes are whole frames of the file's channels");
        decoder.decode(bytes, block)?;
        let block = Interleaved::new(samples, channels)
            .expect("the bytes are whole frames of the file's channels");
        audio
            .append(block)
            .expect("the block is as wide as the buffer");
    }
    Ok(audio)
}
