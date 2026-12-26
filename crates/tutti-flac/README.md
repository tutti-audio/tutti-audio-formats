# tutti-flac

Encoding and decoding of [FLAC](https://xiph.org/flac/) files, as part of [Tutti](https://github.com/tutti-audio), a Rust audio stack.

- **Lossless:** a decoder returns the exact samples that were encoded. A signal that a FLAC file cannot represent is an error, and samples are never converted.
- **Any storage:** the encoder writes to byte buffers, or to any `Write + Seek` with `std`, and the decoder reads from any `Read + Seek`, or from memory without `std`.
- **Streaming:** samples can be encoded and decoded in blocks of any size, and the block size does not change the result.
- **Exact seeking:** decoding from any position returns the same samples as decoding the whole file.

## Example

```rust
use tutti_buffers::AudioBuf;
use tutti_units::SampleRate;

let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[100i16, -200, 300]);
let file = tutti_flac::encode(&audio)?;
assert_eq!(tutti_flac::decode(&file)?, audio.into());
# Ok::<(), Box<dyn std::error::Error>>(())
```

Use `Writer` to write a file in blocks or to choose a `CompressionLevel`, `Encoder` to do so without I/O, and `Decoder` to decode a file in blocks or from any position. `Decoder::with_reader` creates more decoders for the same file, for example to decode it on several threads. `Decoder::application_blocks` returns the data that other programs stored in the file, such as the chunks of the original WAV file.

`Decoder::vorbis_comment` returns the title, artist and other texts that describe the audio, `Decoder::pictures` the cover and other pictures, and `Decoder::cue_sheets` the tracks of a CD that is stored in one file. `EncoderOptions` stores them in a new file.

`Decoder::verify_checksum` compares all samples with the checksum that the encoder stored.

## Without `std`

The feature `std` is enabled by default. Without it, the crate needs only `alloc`, and encodes and decodes files in memory. Only `Writer` needs `std`:

```toml
tutti-flac = { version = "0.1", default-features = false }
```

```rust,no_run
use tutti_flac::{Decoder, SliceReader};

# let file: &[u8] = &[];
let decoder = Decoder::new(SliceReader::new(file))?;
# Ok::<(), tutti_flac::DecodeError>(())
```

The same code also works with `std`, for example if another crate enables the feature.

## Saving settings

With the feature `serde`, which is off by default, `CompressionLevel` implements `Serialize` and `Deserialize`.

## Supported files

- **Sample formats:** `i8`, `i16`, `I24` and `i32`. FLAC cannot store floats. Files with 4 to 32 bits per sample can be decoded, as the smallest integer that holds them.
- **Channel maps:** up to 8 channels, with speakers in the order of the WAV channel mask, or `ChannelMap::Discrete`. Ambisonics return an error.
- **Sample rates:** whole numbers up to 1048575 Hz.

A channel map that is not the default for its channel count is stored in the `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` field of the Vorbis comment.

- **Containers:** none, or Ogg for decoding. Opening an Ogg file reads the whole first stream, because a page can only be checked with the ones before it.
- **Several parts:** files whose sample rate, channel count or bit depth changes, and Ogg files that were appended to each other. `Decoder::next_part` moves to the next part. FLAC files without a container cannot be appended to each other. If the first one states its length, decoding returns an error after it, but seeking can find a position in the second one.

**Not supported:** encoding Ogg files, and Ogg files with several streams at the same time, such as audio with video. Seek tables are ignored, because every frame states its position.

The files are in the streamable subset of the format for sample rates that a frame can state and the default channel map of a channel count, so that other decoders can start at any frame. The same samples always result in the same file, also on another computer.

## Specification

- [RFC 9639: Free Lossless Audio Codec](https://www.rfc-editor.org/rfc/rfc9639) (2024). Section 10.1 describes FLAC in Ogg.
- [RFC 3533: The Ogg Encapsulation Format](https://www.rfc-editor.org/rfc/rfc3533) (2003).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
