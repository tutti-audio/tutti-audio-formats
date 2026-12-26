//! Encoding and decoding of whole files in memory.

use alloc::vec;
use alloc::vec::Vec;

use tutti_buffers::{
    AnyAudioBuf, AudioBuf, I24, Interleaved, InterleavedMut, Origin, PlanesBuf, SampleFormat,
};
use tutti_units::{Frame, Samples};

use crate::{DecodeError, EncodeError, Encoder, Header, HeaderError, WavSample};

/// The number of frames to convert at a time.
const FRAMES_PER_BLOCK: usize = 1024;

/// Encodes a buffer as the bytes of a WAV file.
///
/// Decoding the file with [`decode`] returns an equal buffer.
///
/// # Errors
///
/// Returns [`EncodeError::Spec`] if a WAV file cannot represent the channel map or sample rate of
/// `audio`, or [`EncodeError::TooLong`] if the file would be larger than 4 GiB.
/// [`Encoder::new_rf64`] can encode larger files.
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
    reason = "each block has the length of its frames, so no `expect` can fail"
)]
pub fn encode<S: WavSample>(audio: &AudioBuf<S>) -> Result<Vec<u8>, EncodeError> {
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

/// Decodes a WAV file.
///
/// The returned buffer has the sample format of the file.
///
/// # Errors
///
/// Returns [`DecodeError::Header`] if `file` is not a supported WAV file or is incomplete. To
/// decode an incomplete file, use [`Header::with_file_len`]. Returns
/// [`DecodeError::InvalidBlock`] if a block of ADPCM is damaged.
///
/// # Examples
///
/// ```
/// use tutti_buffers::{AudioBuf, SampleFormat};
/// use tutti_units::SampleRate;
///
/// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_44100, &[1i16, 2, 3]))?;
/// let audio = tutti_wav::decode(&file)?;
/// assert_eq!(audio.format(), SampleFormat::I16);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn decode(file: &[u8]) -> Result<AnyAudioBuf, DecodeError> {
    let header = Header::parse(file)?;
    match header.sample_format() {
        SampleFormat::U8 => decode_samples::<u8>(file, header).map(Into::into),
        SampleFormat::I16 => decode_samples::<i16>(file, header).map(Into::into),
        SampleFormat::I24 => decode_samples::<I24>(file, header).map(Into::into),
        SampleFormat::I32 => decode_samples::<i32>(file, header).map(Into::into),
        SampleFormat::F32 => decode_samples::<f32>(file, header).map(Into::into),
        SampleFormat::F64 => decode_samples::<f64>(file, header).map(Into::into),
        other => unreachable!("a header never has the sample format {other:?}"),
    }
}

fn decode_samples<S: WavSample>(file: &[u8], header: Header) -> Result<AudioBuf<S>, DecodeError> {
    let decoder = header.decoder::<S>()?;
    let range = decoder.byte_range(Frame::ZERO..header.frames());
    let data = usize::try_from(range.start)
        .ok()
        .zip(usize::try_from(range.end).ok())
        .and_then(|(start, end)| file.get(start..end))
        .ok_or(HeaderError::Truncated { needed: range.end })?;

    let channel_count = header.spec().channels.channels();
    // The file contains all of these frames, so its size limits what this allocates.
    let frames = Samples::saturating_from(header.frames().get());
    let mut planes = PlanesBuf::zero(channel_count, frames);
    // Each block of compressed samples is only decoded once.
    let frames_per_block = FRAMES_PER_BLOCK.next_multiple_of(header.frames_per_block().get());
    let mut samples = vec![S::SILENCE; frames.get().min(frames_per_block) * channel_count.count()];
    for start in (0..frames.get()).step_by(frames_per_block) {
        let end = frames.get().min(start + frames_per_block);
        let samples = &mut samples[..(end - start) * channel_count.count()];
        let [first, last] = [start, end].map(|frame| Frame::new(frame as u64));
        let bytes = decoder.byte_range(first..last);
        let bytes = (bytes.start - range.start) as usize..(bytes.end - range.start) as usize;
        let block = InterleavedMut::new(samples, channel_count)
            .expect("`samples` contains complete frames");
        decoder.decode(first, &data[bytes], block)?;
        planes
            .as_planes_mut()
            .slice_mut(start..end)
            .deinterleave_from(samples)
            .expect("`samples` has the length of the block");
    }
    Ok(AudioBuf::from_parts(planes, header.spec(), Origin::Stated)
        .expect("the buffer has the channel count of the file"))
}
