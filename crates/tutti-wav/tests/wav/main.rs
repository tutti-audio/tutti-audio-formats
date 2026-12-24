//! Integration tests for `tutti-wav`.

mod broadcast;
mod channel_layout;
mod chunks;
mod compression;
mod encoded_header;
mod hound;
mod info;
mod instrument;
mod large_files;
mod limits;
mod markers;
mod metadata;
mod parse_header;
#[cfg(feature = "std")]
mod reader;
mod round_trip;
mod segments;
#[cfg(feature = "std")]
mod writer;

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

fn read_u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
