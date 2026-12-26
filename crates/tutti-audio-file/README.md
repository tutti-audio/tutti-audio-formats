# tutti-audio-file

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](../../Cargo.toml)

The parts that the audio file crates share, such as cover art and Ogg pages.

The crates of the formats, such as `tutti-flac` and `tutti-wav`, are built on it and export what an
application needs. An application rarely needs this crate itself.

## Example

```toml
[dependencies]
tutti-audio-file = { git = "https://github.com/tutti-audio/tutti-audio-formats" }
```

Decoding two µ-law samples, one byte each:

```rust
use tutti_audio_file::companding::{MU_LAW, decode_codes};

fn main() {
    let mut samples = [0i16; 2];
    decode_codes(&[0xFF, 0x80], &MU_LAW, &mut samples);
    assert_eq!(samples, [0, 32124]); // silence, and the loudest sample
}
```

The [documentation of the crate](src/lib.rs) lists what is here. Build it with
`cargo doc --open -p tutti-audio-file`.

The `std` feature is on by default. Without it the crate is `no_std` and needs only `alloc`. It
needs Rust 1.100 or later.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
