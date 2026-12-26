# tutti-mp3

[![CI](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-audio-formats/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/tutti-audio/tutti-audio-formats/blob/main/Cargo.toml)

Read and write MP3 files: small audio files that play almost everywhere.

- Get the samples of a song, all at once or piece by piece, and jump to any position in it.
- Save audio as an MP3 file, with its title, artist and cover picture.
- Get back exactly the length that was saved, without the silence that MP3 adds.
- Also reads the older `.mp2` files. Works without the standard library.

## Example

```toml
[dependencies]
tutti-mp3 = { git = "https://github.com/tutti-audio/tutti-audio-formats" }
```

Saving a tenth of a second of audio as an MP3 file in memory, and reading it back:

```rust
use tutti_mp3::tutti_buffers::AudioBuf;
use tutti_mp3::tutti_units::SampleRate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
    let file = tutti_mp3::encode(&audio)?;
    let decoded = tutti_mp3::decode(&file)?;
    // MP3 is lossy, so the samples are only similar. The length is exact.
    assert_eq!(decoded.frames(), audio.frames());
    Ok(())
}
```

The [documentation of the crate](https://github.com/tutti-audio/tutti-audio-formats/blob/main/crates/tutti-mp3/src/lib.rs) says which type to use for what, and which files are supported. Build it with `cargo doc --open -p tutti-mp3`. It needs Rust 1.100 or later.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
