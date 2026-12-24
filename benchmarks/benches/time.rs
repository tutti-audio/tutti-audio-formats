//! The time to open, decode, seek in and encode files.
//!
//! ```text
//! cargo bench --bench time
//! ```

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use tutti_audio_formats_benchmarks::{Decoder, MUSIC_FLAC, MUSIC_MP3, MUSIC_OGG, music};
use tutti_buffers::{AudioBuf, ChannelMap, Interleaved, Origin, PlanesBuf, SignalSpec};
use tutti_units::{Frame, SampleRate};

const FRAMES: usize = 441_000;

fn audio() -> AudioBuf<i16> {
    let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_44100);
    let samples = music(FRAMES);
    let block = Interleaved::new(&samples, spec.channels.channels()).unwrap();
    AudioBuf::from_parts(PlanesBuf::from_interleaved(block), spec, Origin::Stated).unwrap()
}

fn decode(criterion: &mut Criterion) {
    let files = [
        ("flac", MUSIC_FLAC, 132_300),
        ("mp3", MUSIC_MP3, 441_000),
        ("vorbis", MUSIC_OGG, 441_000),
    ];

    let mut group = criterion.benchmark_group("open");
    for (name, file, _) in files {
        group.bench_function(name, |bencher| {
            bencher.iter(|| Decoder::new(black_box(file)).unwrap());
        });
    }
    group.finish();

    let mut group = criterion.benchmark_group("decode");
    group.sample_size(30);
    for (name, file, frames) in files {
        group.throughput(Throughput::Elements(frames));
        group.bench_function(name, |bencher| {
            let mut decoder = Decoder::new(file).unwrap();
            bencher.iter(|| {
                decoder.seek(Frame::ZERO).unwrap();
                decoder.count_frames().unwrap()
            });
        });
    }
    group.finish();

    let mut group = criterion.benchmark_group("seek");
    for (name, file, frames) in files {
        group.bench_function(name, |bencher| {
            let mut decoder = Decoder::new(file).unwrap();
            let mut position = 0;
            bencher.iter(|| {
                // Visits positions in the whole file.
                position = (position + 270_001) % (frames - 1);
                decoder.seek(Frame::new(position)).unwrap();
                decoder.decode(1).unwrap()
            });
        });
    }
    group.finish();
}

fn encode(criterion: &mut Criterion) {
    let audio = audio();
    let mut group = criterion.benchmark_group("encode");
    group.throughput(Throughput::Elements(FRAMES as u64));
    group.sample_size(10);
    group.bench_function("flac", |bencher| {
        bencher.iter(|| tutti_flac::encode(black_box(&audio)).unwrap());
    });
    group.bench_function("wav", |bencher| {
        bencher.iter(|| tutti_wav::encode(black_box(&audio)).unwrap());
    });
    group.bench_function("aiff", |bencher| {
        bencher.iter(|| tutti_aiff::encode(black_box(&audio)).unwrap());
    });
    group.finish();
}

criterion_group!(benches, decode, encode);
criterion_main!(benches);
