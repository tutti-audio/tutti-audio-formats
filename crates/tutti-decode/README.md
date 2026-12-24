# tutti-decode

Decoding of FLAC, MP3 and Ogg Vorbis files, as part of [Tutti](https://github.com/tutti-audio), a Rust audio stack.

- **No conversion:** samples are returned in the format of the file. MP3 and Vorbis files are decoded to `f32`.
- **Exact positions:** frames that an encoder added at the start and the end are removed, and decoding from any position returns the same samples as decoding the whole file.
- **Any reader:** a file can be decoded from anything that implements `Read` and `Seek`, or from a byte slice.

## Example

```rust,no_run
use tutti_buffers::SampleFormat;

let file = std::fs::read("music.flac")?;
let audio = tutti_decode::decode(&file)?;
if audio.format() == SampleFormat::I24 {
    println!("{} frames of 24-bit audio", audio.frames().get());
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

Use `Decoder` to decode a file in blocks or from a position.

## Supported files

| Format | Samples | Length |
|---|---|---|
| FLAC | `i8`, `i16`, `I24` or `i32` | known, if the encoder finished the file |
| MP3 | `f32` | known, if the file has a LAME tag |
| Ogg Vorbis | `f32` | known, if the file is complete |

- **Channel maps:** the speakers that the format defines for the channel count. A FLAC file can also store them in the `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` field.
- **MP3 without a LAME tag:** the file does not store how many frames the encoder added, so they are not removed.
- **MP3 seeking:** the packets do not store their position, so seeking backwards reads the packet headers from the start of the file.
- **Vorbis files with more than two channels** return an error, because `symphonia` 0.6.1 mixes up the data of their channels.
- **Not supported:** Opus, AAC, and files whose format changes within the file.

The files are parsed and decoded by [`symphonia`](https://crates.io/crates/symphonia), which is written in Rust, requires `std`, and has the MPL-2.0 license.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
