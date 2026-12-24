# tutti-aiff

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](../../Cargo.toml)

Encoding and decoding of AIFF files.

Samples are stored and loaded exactly, without conversion or dither. The crate works with files, sockets and buffers alike, and supports `no_std` with `alloc`.

- `encode` and `decode` convert a whole file.
- `Reader` and `Writer` read and write a file block by block, with any `Read + Seek` or `Write + Seek`.
- `Encoder`, `Header` and `Decoder` do the same with bytes, without I/O: `Encoder` encodes blocks, `Header` parses the start of a file, and `Decoder` decodes any range of its frames.
- `Instrument` parses the base note, the loops and other settings for a sampler, from the `INST` and `MARK` chunks.
- `Markers` parses named positions, from the `MARK` and `COMT` chunks.
- `TextChunks` parses the name, author, copyright and annotations, from the chunks for them.
- `chunks` returns all chunks with their contents, also those that this crate does not parse.

`Encoder` and `Writer` can also store an instrument, markers and texts, after the samples.

## Example

```rust
use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap};
use tutti_units::SampleRate;

let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000, 0]);
let file: Vec<u8> = tutti_aiff::encode(&audio)?; // `std::fs::write("a.aiff", &file)`

let read = tutti_aiff::decode(&file)?;
assert_eq!(read.spec().channels, ChannelMap::MONO);
assert_eq!(read, AnyAudioBuf::from(audio));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Without `std`

The feature `std` is enabled by default, and adds `Reader` and `Writer`. Without it, the crate needs only `alloc`:

```toml
tutti-aiff = { version = "0.1", default-features = false }
```

## Supported files

- **Sample formats:** `i8`, `i16`, `I24`, `i32`, `f32` and `f64`. Floats are stored in the AIFF-C variant of the format. Files of the `sowt` type, which have little-endian samples, can be decoded.
- **Compressed formats:** A-law, µ-law and IMA ADPCM can be decoded as `i16`, but not encoded.
- **Channel maps:** speakers in any order, `ChannelMap::Discrete`, and first-order Furse-Malham ambisonics. Other ambisonics return an error.
- **Sample rates:** any positive number, including fractions.
- **File size:** up to 2 GiB when encoding, because AIFF stores sizes as signed 32-bit integers.

A channel map that is not the default for its channel count is stored in a `CHAN` chunk, which Apple added to the format. When decoding, a channel whose label is not for a speaker, such as those of a mid-side recording, is a `Speaker::Unknown` with its label in the Core Audio Format specification. A channel without a label is `Speaker::Unassigned`.

## Specifications

- [Audio Interchange File Format, version 1.3](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/AIFF/Docs/AIFF-1.3.pdf) (1989).
- [Audio Interchange File Format AIFF-C](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/AIFF/Docs/AIFF-C.9.26.91.pdf) (1991).
- [Apple Core Audio Format Specification](https://developer.apple.com/library/archive/documentation/MusicAudio/Reference/CAFSpec/CAF_spec/CAF_spec.html): the contents of the `CHAN` chunk.
- [Recommendation ITU-T G.711](https://www.itu.int/rec/T-REC-G.711) (1988): A-law and µ-law.
- [Apple Technical Note TN1081](https://web.archive.org/web/20041011221853/http://developer.apple.com/technotes/tn/tn1081.html) (1996): the packets of IMA ADPCM.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
