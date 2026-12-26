# tutti-audio-formats

[![CI](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)

Read and write audio files from Rust: WAV, AIFF, FLAC, MP3 and Ogg Vorbis.

- Open a recording to get its sample rate, channels, length and samples.
- Write one at once, or a block at a time while recording.
- Read and write titles, cover art, markers and other information, where the format has it.
- Each format is its own crate, so you take only what you need.
- Works without the standard library (`no_std`).

## Example

```toml
[dependencies]
tutti-wav = { git = "https://github.com/tutti-audio/tutti-audio-formats" }
tutti-buffers = { git = "https://github.com/tutti-audio/tutti-buffers", rev = "c7a169b9d93cc75959d4bd389025eefb3ce7f18a" }
tutti-units = { git = "https://github.com/tutti-audio/tutti-units", rev = "3c1b1b05e59207b4966eac702d26c956ed9b8d39" }
```

The `rev`s must be the ones in [`Cargo.toml`](Cargo.toml), or the types do not match.

Writing three samples of one channel to a WAV file, and reading them back:

```rust
use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap};
use tutti_units::SampleRate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000, 0]);
    let file: Vec<u8> = tutti_wav::encode(&audio)?; // `std::fs::write("a.wav", &file)`

    let read = tutti_wav::decode(&file)?;
    assert_eq!(read.spec().channels, ChannelMap::MONO);
    assert_eq!(read, AnyAudioBuf::from(audio));
    Ok(())
}
```

## The crates

| Looking for | Use |
|---|---|
| WAV files, uncompressed, common on Windows and in studios | [`tutti-wav`](crates/tutti-wav) |
| AIFF and AIFF-C files, uncompressed, common on Apple computers | [`tutti-aiff`](crates/tutti-aiff) |
| FLAC files, compressed without losing anything | [`tutti-flac`](crates/tutti-flac) |
| MP3 files and their ID3 tags, and decoding of MPEG Layers I and II | [`tutti-mp3`](crates/tutti-mp3) |
| Ogg Vorbis files | [`tutti-vorbis`](crates/tutti-vorbis) |
| Parts for writing a crate for another format | [`tutti-audio-file`](crates/tutti-audio-file) |

## What every format crate promises

1. Decoding an encoded buffer returns an equal buffer, if the format is lossless.
2. Splitting the samples into different blocks does not change the encoded bytes.
3. Decoding a range of frames returns the same samples as decoding the whole file.
4. A signal that the format cannot represent returns an error.

A *frame* is one sample for each channel. The crates do not open files or convert samples. Use [tutti-dsp](https://github.com/tutti-audio/tutti-dsp) for dither, resampling and channel conversion. The sample, channel map and buffer types are from [tutti-buffers](https://github.com/tutti-audio/tutti-buffers).

## Supported features

✅ supported, ❌ not supported. *Raw* means that the crate returns the bytes, and does not parse them. The documentation of each crate has the details.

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

## More

Each crate has its own page: `cargo doc --open -p tutti-wav`, for example. It needs Rust 1.100 or later. The crates are not on crates.io yet. To work on this repository, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
