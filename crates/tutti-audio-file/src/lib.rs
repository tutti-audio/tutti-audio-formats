//! The parts that the audio file crates share, such as cover art and Ogg pages.
//!
//! The crates of the formats, such as `tutti-flac` and `tutti-wav`, are built on this one, and they
//! export the types that an application needs. An application rarely needs this crate itself. Use
//! it to write a crate for another format.
//!
//! # Examples
//!
//! Reading a small file in memory, without consuming the bytes before they are recognized:
//!
//! ```
//! use tutti_audio_file::{ByteReader, SliceReader};
//!
//! let file = b"OggS and the rest";
//! let mut reader = ByteReader::new(SliceReader::new(file))?;
//! assert!(reader.fill(4)?.starts_with(b"OggS")); // look at the first 4 bytes
//! assert_eq!(reader.offset(), 0); // they are still next
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Writing the cover of an album as the bytes that a FLAC file stores, and reading them back:
//!
//! ```
//! use tutti_audio_file::{Picture, PictureKind};
//!
//! let image = b"\x89PNG\r\n\x1A\n"; // the start of a PNG file
//! let cover = Picture::new(PictureKind::FrontCover, "image/png", image);
//! let block = cover.to_block(image).ok_or("the picture is too large")?;
//!
//! let read = Picture::parse(&block, |uri| String::from_utf8_lossy(uri).into_owned());
//! assert_eq!(read, Some(cover));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is here
//!
//! - [`Picture`]: a picture in a FLAC or Ogg Vorbis file. [`PictureKind`] and [`PictureSource`]
//!   also describe the pictures of ID3v2 tags, which have no other properties.
//! - [`SliceReader`]: reads a file in memory, also without `std`.
//! - [`io`]: the traits that the decoders read with.
//! - [`ByteReader`]: looks ahead in any of them.
//! - [`ogg`]: parses the *pages* that an Ogg file is made of.
//! - [`companding`] and [`ima_adpcm`]: decode the compressed samples that WAV and AIFF files share.
//!
//! # Specifications
//!
//! - Ogg pages: [RFC 3533](https://www.rfc-editor.org/rfc/rfc3533) (2003).
//! - Pictures: [RFC 9639](https://www.rfc-editor.org/rfc/rfc9639#section-8.8), section 8.8 (2024).
//!   The kinds are those of ID3v2.
//! - A-law and µ-law: Recommendation ITU-T G.711 (1988).
//! - IMA ADPCM: the recommended practices of the Interactive Multimedia Association (1992).
//!
//! # Crate features
//!
//! - `std` (on by default): [`io`] is `std::io`.
//!
//! Without it the crate is `no_std` and needs only `alloc`.
//!
//! [`tutti_buffers`], whose types appear here, is re-exported, so your `Cargo.toml` does not
//! have to list it.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod byte_reader;
pub mod companding;
pub mod ima_adpcm;
pub mod io;
#[cfg(not(feature = "std"))]
mod memory;
pub mod ogg;
mod picture;
mod slice_reader;

pub use byte_reader::ByteReader;
pub use picture::{Picture, PictureKind, PictureSource};
pub use slice_reader::SliceReader;

/// The sample types this crate converts to, re-exported.
pub use tutti_buffers;

// The README's examples are compiled as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
