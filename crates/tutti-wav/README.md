# tutti-wav

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](../../Cargo.toml)

Read and write WAV files, a common format for uncompressed audio.

- Read the sample rate, channels and length of a recording, and its samples.
- Write a file at once, or a block at a time while recording, also beyond 4 GiB.
- Read and write markers, loops, titles and the other information in a file.
- Read A-law, µ-law and ADPCM files.
- Works without the standard library (`no_std` with `alloc`).

## Example

```toml
[dependencies]
tutti-wav = { git = "https://github.com/tutti-audio/tutti-audio-formats" }
tutti-buffers = { git = "https://github.com/tutti-audio/tutti-buffers", rev = "c7a169b9d93cc75959d4bd389025eefb3ce7f18a" }
tutti-units = { git = "https://github.com/tutti-audio/tutti-units", rev = "3c1b1b05e59207b4966eac702d26c956ed9b8d39" }
```

The `rev`s must be the ones in [`Cargo.toml`](../../Cargo.toml), or the types do not match.

Writing three samples of one channel, and reading them back:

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

The [documentation of the crate](src/lib.rs) says which type to use for what, and which files are
supported. Build it with `cargo doc --open -p tutti-wav`.

The `std` feature is on by default. With `default-features = false` there is no `Reader` or
`Writer`. It needs Rust 1.100 or later.

## Specifications

The crate follows the [RIFF/WAVE](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/Docs/riffmci.pdf)
documents of 1991 and [1994](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/Docs/RIFFNEW.pdf),
[EBU Tech 3285](https://tech.ebu.ch/docs/tech/tech3285.pdf) (Broadcast Wave) and
[EBU Tech 3306](https://tech.ebu.ch/docs/tech/tech3306v1_1.pdf) (RF64).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
