//! The number of instructions to open, decode, seek in and encode files, which Valgrind counts.
//!
//! The numbers hardly differ between runs, also on a busy computer, so that CI can compare them.
//! They are not the time: instructions differ in their cost, and Valgrind has no AVX-512.
//!
//! ```text
//! cargo bench --bench instructions
//! ```

use std::hint::black_box;
use std::io::Cursor;

use gungraun::{library_benchmark, library_benchmark_group, main};
use tutti_audio_formats_benchmarks::{Decoder, MUSIC_FLAC, MUSIC_MP3, MUSIC_OGG, music};
use tutti_buffers::{
    AnyAudioBuf, AudioBuf, ChannelMap, Interleaved, Origin, PlanesBuf, Sample, SignalSpec,
};
use tutti_units::{Frame, SampleRate};
use tutti_vorbis::Quality;

fn audio() -> AudioBuf<i16> {
    audio_buf(&music(100_000))
}

fn float_audio() -> AudioBuf<f32> {
    let samples = music(100_000).into_iter();
    let samples: Vec<_> = samples.map(|sample| f32::from(sample) / 32768.0).collect();
    audio_buf(&samples)
}

fn audio_buf<S: Sample>(samples: &[S]) -> AudioBuf<S> {
    let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_44100);
    let block = Interleaved::new(samples, spec.channels.channels()).unwrap();
    AudioBuf::from_parts(PlanesBuf::from_interleaved(block), spec, Origin::Stated).unwrap()
}

fn flac() -> &'static [u8] {
    MUSIC_FLAC
}

fn mp3() -> &'static [u8] {
    MUSIC_MP3
}

fn vorbis() -> &'static [u8] {
    MUSIC_OGG
}

fn decoder(file: &'static [u8]) -> Decoder<'static> {
    Decoder::new(file).unwrap()
}

// `Decoder` tries one format after the other, so that it would also count the others.
#[library_benchmark]
#[bench::file(flac())]
fn open_flac(file: &'static [u8]) -> tutti_flac::Decoder<Cursor<&'static [u8]>> {
    tutti_flac::Decoder::new(Cursor::new(black_box(file))).unwrap()
}

#[library_benchmark]
#[bench::file(mp3())]
fn open_mp3(file: &'static [u8]) -> tutti_mp3::Decoder<Cursor<&'static [u8]>> {
    tutti_mp3::Decoder::new(Cursor::new(black_box(file))).unwrap()
}

#[library_benchmark]
#[bench::file(vorbis())]
fn open_vorbis(file: &'static [u8]) -> tutti_vorbis::Decoder<Cursor<&'static [u8]>> {
    tutti_vorbis::Decoder::new(Cursor::new(black_box(file))).unwrap()
}

#[library_benchmark]
#[bench::flac(decoder(flac()))]
#[bench::mp3(decoder(mp3()))]
#[bench::vorbis(decoder(vorbis()))]
fn decode(mut decoder: Decoder<'static>) -> usize {
    decoder.count_frames().unwrap()
}

#[library_benchmark]
#[bench::flac(decoder(flac()))]
#[bench::mp3(decoder(mp3()))]
#[bench::vorbis(decoder(vorbis()))]
fn seek(mut decoder: Decoder<'static>) {
    for position in [100_000, 5_000, 70_000, 131_000, 0] {
        decoder.seek(Frame::new(position)).unwrap();
        black_box(decoder.decode(1).unwrap());
    }
}

#[library_benchmark]
#[bench::audio(audio())]
fn encode_flac(audio: AudioBuf<i16>) -> Vec<u8> {
    tutti_flac::encode(black_box(&audio)).unwrap()
}

#[library_benchmark]
#[bench::audio(float_audio())]
fn encode_vorbis(audio: AudioBuf<f32>) -> Vec<u8> {
    tutti_vorbis::encode(black_box(&audio), Quality::new(0.5).unwrap()).unwrap()
}

#[library_benchmark]
#[bench::audio(float_audio())]
fn encode_mp3(audio: AudioBuf<f32>) -> Vec<u8> {
    tutti_mp3::encode(black_box(&audio)).unwrap()
}

#[library_benchmark]
#[bench::audio(audio())]
fn encode_wav(audio: AudioBuf<i16>) -> Vec<u8> {
    tutti_wav::encode(black_box(&audio)).unwrap()
}

#[library_benchmark]
#[bench::audio(audio())]
fn encode_aiff(audio: AudioBuf<i16>) -> Vec<u8> {
    tutti_aiff::encode(black_box(&audio)).unwrap()
}

#[library_benchmark]
#[bench::audio(tutti_wav::encode(&audio()).unwrap())]
fn decode_wav(file: Vec<u8>) -> AnyAudioBuf {
    tutti_wav::decode(black_box(&file)).unwrap()
}

#[library_benchmark]
#[bench::audio(tutti_aiff::encode(&audio()).unwrap())]
fn decode_aiff(file: Vec<u8>) -> AnyAudioBuf {
    tutti_aiff::decode(black_box(&file)).unwrap()
}

library_benchmark_group!(
    name = benchmarks,
    benchmarks = [
        open_flac,
        open_mp3,
        open_vorbis,
        decode,
        seek,
        encode_flac,
        encode_vorbis,
        encode_mp3,
        encode_wav,
        encode_aiff,
        decode_wav,
        decode_aiff
    ]
);
main!(library_benchmark_groups = benchmarks);
