//! Writes the signal of the benchmark files as a WAV file to the standard output.

use std::io::Write;

use tutti_audio_formats_benchmarks::music;
use tutti_buffers::{AudioBuf, ChannelMap, Interleaved, Origin, PlanesBuf, SignalSpec};
use tutti_units::SampleRate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let samples = music(441_000);
    let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_44100);
    let planes = PlanesBuf::from_interleaved(Interleaved::new(&samples, spec.channels.channels())?);
    let audio = AudioBuf::from_parts(planes, spec, Origin::Stated)?;
    std::io::stdout().write_all(&tutti_wav::encode(&audio)?)?;
    Ok(())
}
