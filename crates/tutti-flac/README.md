# tutti-flac

Encoding of [FLAC](https://xiph.org/flac/) files in memory, as part of [Tutti](https://github.com/tutti-audio), a Rust audio stack.

- **Lossless:** a decoder returns the exact samples that were encoded. A signal that a FLAC file cannot represent is an error, and samples are never converted.
- **No I/O:** the crate only reads and writes byte buffers, so files can be stored anywhere.
- **Streaming:** samples can be encoded in blocks of any size, and the block size does not change the bytes.

This crate does not decode files.

## Example

```rust
use tutti_buffers::AudioBuf;
use tutti_units::SampleRate;

let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[100i16, -200, 300]);
let file = tutti_flac::encode(&audio)?;
# Ok::<(), tutti_flac::EncodeError>(())
```

Use `Encoder` to encode a file in blocks or to choose a `CompressionLevel`.

## Supported files

- **Sample formats:** `i8`, `i16` and `I24`. FLAC cannot store floats. It can store 32-bit integers, but this crate does not support them.
- **Channel maps:** up to 8 channels, with speakers in the order of the WAV channel mask, or `ChannelMap::Discrete`. Ambisonics return an error.
- **Sample rates:** whole numbers up to 1048575 Hz.

A channel map that is not the default for its channel count is stored in the `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` field of a Vorbis comment.

The samples are compressed by [`flacenc`](https://crates.io/crates/flacenc), which is written in Rust and requires `std`.

## Specification

- [RFC 9639: Free Lossless Audio Codec](https://www.rfc-editor.org/rfc/rfc9639) (2024).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
