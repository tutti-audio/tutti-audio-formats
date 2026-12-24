# tutti-audio-formats

[![CI](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)

Encoders and decoders for audio file formats, with one crate per format.

## Crates

| Crate | Description |
|---|---|
| [`tutti-aiff`](crates/tutti-aiff) | Encoding and decoding of AIFF and AIFF-C files. Supports `no_std`. |
| [`tutti-flac`](crates/tutti-flac) | Encoding and decoding of FLAC files. Decoding supports `no_std`. |
| [`tutti-mp3`](crates/tutti-mp3) | Decoding of MP3 files and of MPEG Audio Layers I and II, and reading of ID3 tags. Supports `no_std`. |
| [`tutti-vorbis`](crates/tutti-vorbis) | Encoding and decoding of Ogg Vorbis files. Supports `no_std`. |
| [`tutti-wav`](crates/tutti-wav) | Encoding and decoding of WAV files. Supports `no_std`. |

## Design

Each crate converts between samples and the bytes of one file format, and guarantees that:

1. Decoding an encoded buffer returns an equal buffer, if the format is lossless.
2. Splitting the samples into different blocks does not change the encoded bytes.
3. Decoding a range of frames returns the same samples as decoding the whole file.
4. A signal that the format cannot represent returns an error.

The crates do not open files or convert samples. Use [tutti-dsp](https://github.com/tutti-audio/tutti-dsp) for dither, resampling and channel conversion. The sample, channel map and buffer types are from [tutti-buffers](https://github.com/tutti-audio/tutti-buffers).

## Tests

The tests of each crate compare it with the specification and with other decoders. [`fuzz`](fuzz) checks the guarantees above with random files, every day.

## Speed

[`benchmarks`](benchmarks) measures the crates and compares them with FFmpeg.

## Minimum Rust version

Rust 1.100, the toolchain `rust-toolchain.toml` pins. Raising it is a minor release.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
