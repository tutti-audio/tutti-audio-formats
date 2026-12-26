# tutti-vorbis

Encoding and decoding of [Ogg Vorbis](https://xiph.org/vorbis/) files, as part of [Tutti](https://github.com/tutti-audio), a Rust audio stack.

- **Small files, also for short recordings:** the encoder makes the codebooks for each file. The headers of short files need about two kilobytes or less.
- **Any storage:** the decoder reads from any `Read + Seek`, or from memory without `std`.
- **Streaming:** samples can be encoded and decoded in blocks of any size, and the block size does not change the result.
- **Exact seeking:** decoding from any position returns the same samples as decoding the whole file.
- **Errors instead of wrong samples:** the checksum and the order of all pages, and the positions that they state, are checked when a file is opened. A file that is damaged or incomplete returns an error after the frames before the damage.

## Example

```rust,no_run
let file = std::fs::read("music.ogg")?;
let audio = tutti_vorbis::decode(&file)?;
println!("{} at {:?}", audio.frames(), audio.spec());
# Ok::<(), Box<dyn std::error::Error>>(())
```

`encode` returns a file for a buffer, with a quality from 0 to 1:

```rust
use tutti_buffers::AudioBuf;
use tutti_units::SampleRate;
use tutti_vorbis::Quality;

let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 4800]);
let file = tutti_vorbis::encode(&audio, Quality::default())?;
# Ok::<(), tutti_vorbis::EncodeError>(())
```

Use `Writer` to write a file in blocks, or `Encoder` to get its bytes. They keep the start of the audio in memory to make the codebooks, which is 10 to 40 seconds of common stereo music at 44.1 kHz, and less than a second after that.

`EncoderOptions` also stores comments, such as the title and artist, and `Decoder::comment_header` returns those of a file. A comment can also contain a picture, such as the cover of an album.

Use `Decoder` to decode a file in blocks or from any position. `Decoder::with_reader` creates more decoders for the same file without reading it again, for example to decode it on several threads.

## Without `std`

The feature `std` is enabled by default. Without it, the crate needs only `alloc`, and encodes and decodes files in memory:

```toml
tutti-vorbis = { version = "0.1", default-features = false }
```

```rust,no_run
use tutti_vorbis::{Decoder, SliceReader};

# let file: &[u8] = &[];
let decoder = Decoder::new(SliceReader::new(file))?;
# Ok::<(), tutti_vorbis::DecodeError>(())
```

The same code also works with `std`, for example if another crate enables the feature. The samples can differ by a rounding error, because the mathematical functions are the ones of `libm`.

## Saving settings

With the feature `serde`, which is off by default, `Quality` implements `Serialize` and `Deserialize`.

## Supported files

- **Samples:** `f32`, which can be outside the range from -1 to 1. They are not clipped.
- **Channel maps:** the speakers that the specification defines for 1 to 8 channels. Files with more channels have the map `ChannelMap::Discrete`.
- **Features:** all features of Vorbis I, including both floor types and all three residue types.

- **Several parts:** files that were appended to each other, also with different channel maps and sample rates. `Decoder::next_part` moves to the next one.

**Not supported:** files with several streams that alternate, such as audio with video. They return an error.

Opening a file reads the whole first part, because a page can only be checked with the ones before it. The encoder and the decoder are part of this crate and are written in Rust without `unsafe` code.

## Specification

- [Vorbis I specification](https://xiph.org/vorbis/doc/Vorbis_I_spec.html) (2020).
- [RFC 3533: The Ogg Encapsulation Format Version 0](https://www.rfc-editor.org/rfc/rfc3533) (2003).
- Pictures: [METADATA_BLOCK_PICTURE](https://wiki.xiph.org/VorbisComment#METADATA_BLOCK_PICTURE), [RFC 9639: FLAC](https://www.rfc-editor.org/rfc/rfc9639#section-8.8) (2024) and [RFC 4648: Base64](https://www.rfc-editor.org/rfc/rfc4648#section-4) (2006).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
