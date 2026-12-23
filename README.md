# tutti-audio-formats

[![CI](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)

Audio file formats as maps between samples and bytes, one crate per format.

## Crates

| Crate | What it is |
|---|---|
| [`tutti-wav`](crates/tutti-wav) | WAV, both ways: an encoder from blocks of samples to bytes, a header reader, and a decoder of any run of frames. `no_std`. |

## What belongs here

A crate here maps a `SignalSpec` and samples to the bytes of one file format, and back. Four laws say what that means, and each crate's tests hold it to them:

1. **Round trip.** For a lossless format, decoding an encoded buffer gives the same samples, channels and rate.
2. **Blocks do not matter.** The bytes are the same however the samples were cut into blocks.
3. **A seek is a slice.** Decoding from frame `n` gives the whole decode from frame `n` on.
4. **Nothing changes silently.** What a format cannot hold is an error.

What is not that map belongs elsewhere. Opening, replacing and syncing files is the app's. Dither, resampling, gain and folding channels are [tutti-dsp](https://github.com/tutti-audio/tutti-dsp)'s: quantize with `tutti-dsp-quantization` and encode the result. Sample formats, channel maps and buffers are [tutti-buffers](https://github.com/tutti-audio/tutti-buffers)'.

The crates share no types of their own and no traits: `SignalSpec`, `AudioBuf` and `Sample` are what they have in common. No crate depends on another here.

## Minimum Rust version

Rust 1.100, the toolchain `rust-toolchain.toml` pins. Raising it is a minor release.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
