//! Integration tests for `tutti-flac`.

mod channel_layout;
mod decode_blocks;
mod decode_frames;
mod encoded_header;
mod limits;
mod round_trip;
mod several_decoders;

use tutti_buffers::{
    AudioBuf, ChannelCount, ChannelMap, Interleaved, Origin, PlanesBuf, Sample, SignalSpec,
};
use tutti_units::SampleRate;

fn spec(channels: impl Into<ChannelMap>) -> SignalSpec {
    SignalSpec::new(channels.into(), SampleRate::HZ_48000)
}

fn discrete(channels: u16) -> ChannelMap {
    ChannelMap::Discrete(ChannelCount::from(channels))
}

/// Returns interleaved samples that differ between channels and between adjacent frames.
///
/// The values are multiples of 1/128, which every sample format represents exactly.
fn test_samples<S: Sample>(channels: ChannelCount, frames: usize) -> Vec<S> {
    (0..frames * channels.count())
        .map(|i| S::from_f64((i * 37 % 256) as f64 / 128.0 - 1.0))
        .collect()
}

fn test_audio<S: Sample>(spec: SignalSpec, frames: usize) -> AudioBuf<S> {
    let channels = spec.channels.channels();
    let samples = test_samples(channels, frames);
    let block = Interleaved::new(&samples, channels).unwrap();
    AudioBuf::from_parts(PlanesBuf::from_interleaved(block), spec, Origin::Stated).unwrap()
}

fn interleave<S: Sample>(audio: &AudioBuf<S>) -> Vec<S> {
    let mut samples = vec![S::SILENCE; audio.frames().get() * audio.channels().count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    samples
}

/// The contents of a FLAC file, as decoded by the `claxon` crate.
struct DecodedFile {
    info: claxon::metadata::StreamInfo,
    /// The value of the `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` field.
    speaker_mask: Option<String>,
    samples: Vec<i32>,
    /// The number of samples per channel in each frame.
    block_sizes: Vec<u32>,
}

fn decode(file: &[u8]) -> DecodedFile {
    let mut reader = claxon::FlacReader::new(file).unwrap();
    let speaker_mask = reader
        .get_tag("WAVEFORMATEXTENSIBLE_CHANNEL_MASK")
        .next()
        .map(String::from);
    let mut samples = Vec::new();
    let mut block_sizes = Vec::new();
    let mut blocks = reader.blocks();
    while let Some(block) = blocks.read_next_or_eof(Vec::new()).unwrap() {
        block_sizes.push(block.duration());
        for frame in 0..block.duration() {
            samples.extend((0..block.channels()).map(|channel| block.sample(channel, frame)));
        }
    }
    DecodedFile {
        info: reader.streaminfo(),
        speaker_mask,
        samples,
        block_sizes,
    }
}
