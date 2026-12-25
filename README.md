# tutti-audio-formats

[![CI](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)

Encoders and decoders for audio file formats, with one crate per format.

## Crates

| Crate | Description |
|---|---|
| [`tutti-aiff`](crates/tutti-aiff) | Encoding and decoding of AIFF and AIFF-C files. Supports `no_std`. |
| [`tutti-audio-file`](crates/tutti-audio-file) | What the formats have in common, such as pictures and Ogg pages. The other crates export what an application needs of it. Supports `no_std`. |
| [`tutti-flac`](crates/tutti-flac) | Encoding and decoding of FLAC files. Supports `no_std`. |
| [`tutti-mp3`](crates/tutti-mp3) | Encoding and decoding of MP3 files, decoding of MPEG Audio Layers I and II, and ID3 tags. Supports `no_std`. |
| [`tutti-vorbis`](crates/tutti-vorbis) | Encoding and decoding of Ogg Vorbis files. Supports `no_std`. |
| [`tutti-wav`](crates/tutti-wav) | Encoding and decoding of WAV files. Supports `no_std`. |

## Design

Each crate of a format converts between samples and the bytes of one file format, and guarantees that:

1. Decoding an encoded buffer returns an equal buffer, if the format is lossless.
2. Splitting the samples into different blocks does not change the encoded bytes.
3. Decoding a range of frames returns the same samples as decoding the whole file.
4. A signal that the format cannot represent returns an error.

The crates do not open files or convert samples. Use [tutti-dsp](https://github.com/tutti-audio/tutti-dsp) for dither, resampling and channel conversion. The sample, channel map and buffer types are from [tutti-buffers](https://github.com/tutti-audio/tutti-buffers).

## Supported features

✅ supported, ❌ not supported. *Raw* means that the crate returns the bytes, and does not parse them. The README of each crate has the details.

### WAV

| Feature | Read | Write |
|---|---|---|
| Integers of 8, 16, 24 and 32 bits, floats of 32 and 64 bits | ✅ | ✅ |
| Other numbers of bits, as the next larger integer | ✅ | ❌ |
| A-law, µ-law, Microsoft ADPCM and IMA ADPCM | ✅ | ❌ |
| Other compressed formats | ❌ | ❌ |
| Speakers, and Furse-Malham ambisonics up to the third order | ✅ | ✅ |
| RF64, for files over 4 GiB | ✅ | ✅ |
| BW64 | ✅ | ❌ |
| Wave lists (`wavl`) | ✅ | ❌ |
| Markers and regions (`cue `, `labl`, `note`, `r64m`) | ✅ | ✅ |
| Loops (`smpl`), texts (`INFO`) and broadcast information (`bext`) | ✅ | ✅ |
| Playlists (`plst`), instruments (`inst`), iXML, and the object audio of BW64 | Raw | ❌ |

### AIFF and AIFF-C

| Feature | Read | Write |
|---|---|---|
| Integers of 8, 16, 24 and 32 bits, floats of 32 and 64 bits | ✅ | ✅ |
| Other numbers of bits, as the next larger integer | ✅ | ❌ |
| Little-endian samples (`sowt`) | ✅ | ❌ |
| A-law, µ-law and IMA ADPCM (`ima4`) | ✅ | ❌ |
| Other compressed formats, such as MACE | ❌ | ❌ |
| Channel layouts (`CHAN`), with ambisonics of the first order | ✅ | ✅ |
| Markers with their comments, instruments with loops, and texts | ✅ | ✅ |
| Comments about the whole file (`COMT`) | Raw | ❌ |
| MIDI data, AES channel status, and data of applications | Raw | ❌ |

### FLAC

| Feature | Read | Write |
|---|---|---|
| Bits per sample | 4 to 32 | 8, 16, 24, 32 |
| Block sizes | Fixed and variable | Fixed |
| Up to 8 channels, with speakers | ✅ | ✅ |
| Comments, pictures and cue sheets | ✅ | ✅ |
| Data of applications | Raw | ❌ |
| Seek tables | Ignored, and not necessary for seeking | ❌ |
| Checksums of the frames and of all samples | ✅ | ✅ |
| FLAC in Ogg | ✅ | ❌ |
| Ogg files with several streams at the same time | ❌ | ❌ |

### Ogg Vorbis

| Feature | Read | Write |
|---|---|---|
| Audio coding | Everything in the specification | Floor 1 and residue 1, with a variable bit rate |
| 1 to 255 channels | ✅ | ✅ |
| Comments and pictures | ✅ | ✅ |
| Several files that were appended to each other | ✅ | ❌ |
| Ogg files with several streams at the same time | ❌ | ❌ |

### MP3

| Feature | Read | Write |
|---|---|---|
| Layers I and II of MPEG-1 and 2 | ✅ | ❌ |
| Layer III of MPEG-1, 2 and 2.5 | ✅ | ✅ |
| Constant and variable bit rates | ✅ | ✅ |
| Free bit rates, which the headers do not state | ✅ | ❌ |
| Sum and difference of the channels (mid/side stereo) | ✅ | ✅ |
| Intensity stereo | ✅ | ❌ |
| Checksums of the frames | ✅ | ❌ |
| ID3v2.4, with pictures | ✅ | ✅ |
| ID3v1, ID3v2.2 and ID3v2.3 | ✅ | ❌ |
| Compressed or encrypted ID3 frames | ❌ | ❌ |
| Exact length, in `Xing` and `Info` frames | ✅ | ✅ |
| `VBRI` frames, APE and Lyrics3 tags | Skipped | ❌ |
| Emphasis | Ignored | ❌ |
| MPEG-2 multichannel | Only the stereo part | ❌ |

## Tests

The tests of each crate compare it with the specification and with other decoders. [`fuzz`](fuzz) checks the guarantees above with random files, every day.

## Speed

[`benchmarks`](benchmarks) measures the crates and compares them with FFmpeg.

## Minimum Rust version

Rust 1.100, the toolchain `rust-toolchain.toml` pins. Raising it is a minor release.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
