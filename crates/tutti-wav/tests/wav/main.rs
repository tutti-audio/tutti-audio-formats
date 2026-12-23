//! `tutti-wav`'s tests: the laws of a format crate, WAV's own figures, and `hound` as an
//! independent reader and writer.

mod channels;
mod header;
mod hound_oracle;
mod laws;
mod layout;
mod limits;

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

/// `frames` frames whose sample `i` is `(i * 37 % 256 - 128) / 128`: no two channels or
/// neighbouring frames alike, and exact in every format.
fn ramp<S: Sample>(channels: ChannelCount, frames: usize) -> Vec<S> {
    (0..frames * channels.count())
        .map(|i| S::from_f64((i * 37 % 256) as f64 / 128.0 - 1.0))
        .collect()
}

fn audio<S: Sample>(spec: SignalSpec, frames: usize) -> AudioBuf<S> {
    let channels = spec.channels.channels();
    let samples = ramp(channels, frames);
    let block = Interleaved::new(&samples, channels).unwrap();
    AudioBuf::from_parts(PlanesBuf::from_interleaved(block), spec, Origin::Stated).unwrap()
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
