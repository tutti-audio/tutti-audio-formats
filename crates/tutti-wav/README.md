# tutti-wav

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](../../Cargo.toml)

WAV files as bytes: samples to a WAV file and back, bit for bit.

The crate maps audio to bytes and does nothing else. It opens no file, converts no sample and adds no dither: what you encode is what you decode. It is `no_std` with `alloc`.

- `encode` and `decode` take a whole file in memory.
- `Encoder` takes blocks and appends bytes to a `Vec`. It hands you the header to write at the start of the file, so the file is yours throughout.
- `Header` reads the start of a file, and `Decoder` says which bytes hold any run of frames and turns them into samples.

## Example

```rust
use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap};
use tutti_units::SampleRate;

let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000, 0]);
let file: Vec<u8> = tutti_wav::encode(&audio)?; // `std::fs::write("a.wav", &file)`

let read = tutti_wav::decode(&file)?;
assert_eq!(read.spec().channels, ChannelMap::MONO);
assert_eq!(read, AnyAudioBuf::from(audio));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What a file can hold

- **Samples:** `u8`, `i16`, `I24`, `i32`, `f32` and `f64`, the formats `WavSample` names. A compressed WAV (A-law, ADPCM, MP3) is refused when read.
- **Channels:** speakers in the order of WAV's channel mask, numbered channels with no speaker (`ChannelMap::Discrete`), and Furse-Malham ambisonics. A map a file cannot state is an error and not a file with the wrong labels. One such map is `SoundSystem::Surround71`, whose side pair comes before its back pair where WAV's comes after.
- **Rate:** whole hertz.
- **Length:** 4 GiB. RF64 is neither written nor read.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
