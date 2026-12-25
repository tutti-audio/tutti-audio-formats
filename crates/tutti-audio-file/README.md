# tutti-audio-file

What the formats of audio files have in common. The crates of the formats, such as `tutti-flac` and `tutti-wav`, are built on it, and they export the types that an application needs. An application rarely needs this crate itself.

- `Picture` is a picture in a FLAC or Ogg Vorbis file. `PictureKind` and `PictureSource` are also those of the pictures in ID3v2 tags, which have no other properties.
- `SliceReader` reads a file in memory, also without `std`.
- `io` has the traits that the decoders read with: those of `std::io` with the feature `std`, and small ones for memory without it.
- `ByteReader` is a buffer over them.
- `ogg` parses the pages of Ogg files.
- `companding` and `ima_adpcm` decode the compressed samples that WAV and AIFF files share.

## Features

- `std` (default): `io` is `std::io`. Without it the crate is `no_std` and needs only `alloc`.

## Specifications

- Ogg pages: [RFC 3533](https://www.rfc-editor.org/rfc/rfc3533) (2003).
- Pictures: [RFC 9639](https://www.rfc-editor.org/rfc/rfc9639#section-8.8), section 8.8 (2024). The kinds are those of ID3v2.
- A-law and µ-law: Recommendation ITU-T G.711 (1988).
- IMA ADPCM: the recommended practices of the Interactive Multimedia Association (1992).

## License

MIT or Apache-2.0, at your option.
