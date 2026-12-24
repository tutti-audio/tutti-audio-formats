# tutti-wav

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](../../Cargo.toml)

Encoding and decoding of WAV files.

Samples are stored and loaded exactly, without conversion or dither. Compressed files can be decoded, but not encoded. The crate works with files, sockets and buffers alike, and supports `no_std` with `alloc`.

- `encode` and `decode` convert a whole file.
- `Reader` and `Writer` read and write a file block by block, with any `Read + Seek` or `Write + Seek`.
- `Encoder`, `Header` and `Decoder` do the same with bytes, without I/O: `Encoder` encodes blocks, `Header` parses the start of a file, and `Decoder` decodes any range of its frames.
- `Instrument` parses the base note and the loops for a sampler, from the `smpl` chunk.
- `Markers` parses named positions and regions, from the `cue `, `LIST` and `r64m` chunks.
- `BroadcastExtension` parses the origin of a recording and its position on a timeline, from the `bext` chunk.
- `Info` parses the title, artist and other texts that describe the file, from the `LIST` chunk with the type `INFO`.
- `chunks` returns all chunks with their contents, also those that this crate does not parse.

`Encoder` and `Writer` can also store an instrument, markers, a broadcast extension and texts, after the samples.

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

## Without `std`

The feature `std` is enabled by default, and adds `Reader` and `Writer`. Without it, the crate needs only `alloc`:

```toml
tutti-wav = { version = "0.1", default-features = false }
```

## Supported files

- **Sample formats:** `u8`, `i16`, `I24`, `i32`, `f32` and `f64`.
- **Compressed formats:** A-law, µ-law, Microsoft ADPCM and IMA ADPCM. They are decoded as `i16`. ADPCM with an extensible header is not supported.
- **Wave lists:** files with several `data` chunks and silence between them can be decoded with `segments`, but not with `decode` and `Reader`.
- **Channel maps:** speakers in the order of the WAV channel mask, `ChannelMap::Discrete`, and Furse-Malham ambisonics up to third order, also with fewer or no vertical components. Other channel maps return an error, including `SoundSystem::Surround71`, which has its side speakers before its back speakers. Ambisonic files should have the extension `.amb`.
- **Sample rates:** whole numbers of hertz.
- **File size:** up to 4 GiB, or more in the RF64 variant of the format, which `Encoder::new_rf64` encodes. BW64 files can be decoded.

WAV does not define the speakers of a plain PCM file with more than two channels, so these files are decoded as `ChannelMap::Discrete`.

## Specifications

- [Multimedia Programming Interface and Data Specifications 1.0](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/Docs/riffmci.pdf) (1991): the RIFF structure, the PCM format and the `INFO` list.
- [New Multimedia Data Types and Data Techniques](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/Docs/RIFFNEW.pdf) (1994): the `fact` and `smpl` chunks, and the compressed formats.
- [Recommendation ITU-T G.711](https://www.itu.int/rec/T-REC-G.711) (1988): A-law and µ-law.
- [Multiple Channel Audio Data and WAVE Files](https://learn.microsoft.com/en-us/previous-versions/windows/hardware/design/dn653308(v=vs.85)): `WAVE_FORMAT_EXTENSIBLE` and the channel mask.
- [MBWF / RF64: An Extended File Format for Audio](https://tech.ebu.ch/docs/tech/tech3306v1_1.pdf) (EBU Tech 3306, 2009): files over 4 GiB.
- [Specification of the Broadcast Wave Format](https://tech.ebu.ch/docs/tech/tech3285.pdf) (EBU Tech 3285 version 2, 2011): the `bext` chunk.
- [Recommendation ITU-R BS.2088](https://www.itu.int/rec/R-REC-BS.2088): the BW64 variant. Only its `ds64` chunk is read, by the rules of RF64.
- [The AMB Ambisonic File Format](https://web.archive.org/web/20130522012313/http://people.bath.ac.uk/masrwd/bformat.html), by Richard Dobson: ambisonics.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
