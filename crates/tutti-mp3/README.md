# tutti-mp3

Encoding and decoding of MP3 files (MPEG Audio Layer III), and decoding of the older Layers I and II, as part of [Tutti](https://github.com/tutti-audio), a Rust audio stack.

- **Any storage:** the decoder reads from any `Read + Seek`, or from memory without `std`.
- **Streaming:** samples can be encoded and decoded in blocks of any size, and the block size does not change the result.
- **Exact seeking:** decoding from any position returns the same samples as decoding the whole file.
- **Exact length:** a file that this crate encoded returns the same number of samples. For other files, the samples that the encoder added at the start and the end are removed, if the file states their number in the tag of LAME.
- **Tags:** `EncoderOptions::id3v2_frames` stores the title, artist, pictures and other information, and `Decoder::id3v2_tag` and `Decoder::id3v1_tag` return them.
- **Errors instead of wrong samples:** a file that is invalid or incomplete returns an error after the frames before the damage.

## Examples

```rust,no_run
let file = std::fs::read("music.mp3")?;
let audio = tutti_mp3::decode(&file)?;
println!("{} at {:?}", audio.frames(), audio.spec());
# Ok::<(), Box<dyn std::error::Error>>(())
```

```rust,no_run
use tutti_mp3::{BitRate, EncoderOptions, Id3v2Frame, Quality};

# let audio = tutti_buffers::AudioBuf::from_mono(tutti_units::SampleRate::HZ_48000, &[0.0]);
let file = EncoderOptions::new()
    .bit_rate(BitRate::Variable(Quality::default()))
    .id3v2_frames(&[Id3v2Frame::text(*b"TIT2", "Morning")])?
    .encode(&audio)?;
std::fs::write("morning.mp3", file)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Use `Writer` to encode a file in blocks. Use `Decoder` to decode a file in blocks or from any position. `Decoder::with_reader` creates more decoders for the same file without reading it again, for example to decode its parts on several threads.

## Without `std`

The feature `std` is enabled by default. Without it, the crate needs only `alloc`, and encodes and decodes files in memory:

```toml
tutti-mp3 = { version = "0.1", default-features = false }
```

```rust,no_run
use tutti_mp3::{Decoder, SliceReader};

# let file: &[u8] = &[];
let decoder = Decoder::new(SliceReader::new(file))?;
# Ok::<(), tutti_mp3::DecodeError>(())
```

The same code also works with `std`, for example if another crate enables the feature. The samples can differ by a rounding error, because the mathematical functions are the ones of `libm`.

## Saving settings

With the feature `serde`, which is off by default, `Quality` and `BitRate` implement `Serialize` and `Deserialize`.

## Decoding

- **Samples:** `f32`, which can be outside the range from -1 to 1. They are not clipped.
- **Layers:** III, which is MP3, and also II (files that end with `.mp2`) and I.
- **Sample rates:** 8 kHz to 48 kHz. This includes MPEG-1, MPEG-2, and the MPEG-2.5 extension of Layer III.
- **Channels:** mono and stereo. Two independent channels, such as two languages, are also decoded as stereo.
- **Bit rates:** constant, variable, and free format.
- **Tags:** the `Xing` and `Info` tags of encoders are used. ID3 tags of the versions 1, 1.1, 2.2, 2.3 and 2.4 can be read, except for those that are compressed or encrypted. `VBRI`, APE and Lyrics3 tags are skipped.
- **Several parts:** files that were appended to each other, and files whose sample rate, channel count, layer or version changes. `Decoder::next_part` moves to the next part.

**Not supported:** the surround sound of MPEG-2, which other decoders also play as stereo.

Opening a file reads the whole first part to find the frames, because the format has no reliable index. The decoder is part of this crate and is written in Rust without `unsafe` code.

## Encoding

- **Samples:** `f32` from -1024 to 1024. Convert other samples first. Values outside of -1 to 1 are kept, but most decoders clip them, and FFmpeg can return wrong samples if they are more than about 100 times as loud.
- **Sample rates and channels:** the nine rates from 8 kHz to 48 kHz that the format has, in mono or stereo. `Encoder::new` returns an error for others, because it does not resample or mix.
- **Bit rates:** constant, with any rate that the format has, or variable, with a `Quality`. The default is a constant rate of 256 kbps, or 160 kbps for sample rates below 32 kHz. With the default quality, music needs about 180 kbps.
- **Tags:** ID3v2.4. An error is returned for a frame that this version does not allow.
- **Length:** the first frame states the exact length, a table for seeking, and checksums, in the same way as LAME.

The encoder uses joint stereo, short blocks before attacks, and a model of the hearing that follows the second one in the standard. High frequencies are left out if the bit rate is low, for example those above 16.8 kHz at 128 kbps in stereo. It is written for this crate from the standard, and does not contain code of other encoders.

**Not supported:** Layers I and II, free format, intensity stereo, and the checksums of frames.

Some programs only read the length of files whose encoder has a name that they know. FFmpeg 8, for example, keeps the 1105 samples of silence at the start of files of this encoder, and those at the end.

## Limits of the format

- Most files have no checksums, so damage is only found if it makes the data invalid.
- Only the tag of the encoder states the number of frames. With it, a file that is incomplete returns an error, and one that another file follows has two parts. If both are true, frames of the second file can be taken for the missing ones. Without it, a file that ends between two frames is accepted, and several files without tags that follow each other are one part.
- Damage is only found when decoding a frame. `Decoder::frames` is `None` if the structure of the file is not complete, but not for other damage. The frames after the damage can be decoded after seeking past it.
- A file that was cut from a longer one can start with frames whose data is missing. They are silent. Data before the first frame is ignored, up to 64 KiB, or 8 KiB if the headers do not state the bit rate. This includes a first frame that no other one follows.
- The field for emphasis is ignored, as in other decoders. The samples are not corrected.

## Specification

- ISO/IEC 11172-3:1993 (MPEG-1 Audio).
- ISO/IEC 13818-3:1998 (MPEG-2 Audio, lower sample rates).
- [ETSI TS 103 466](https://www.etsi.org/deliver/etsi_ts/103400_103499/103466/01.02.01_60/ts_103466v010201p.pdf) (2019), which describes Layer II for digital radio, and is free. The bit allocation for other sample rates and Layer I follow [minimp3](https://github.com/lieff/minimp3), which is in the public domain (CC0).
- ID3 tags: [version 1](https://id3.org/ID3v1), [2.2](https://id3.org/id3v2-00), [2.3](https://id3.org/id3v2.3.0) and [2.4](https://id3.org/id3v2.4.0-structure) with its [frames](https://id3.org/id3v2.4.0-frames).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
