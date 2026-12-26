//! Reads and writes Ogg Vorbis files: small audio files in a free and open format.
//!
//! Vorbis is *lossy*: the encoder leaves out what a listener is unlikely to hear, so that the file
//! is much smaller and the decoded samples are only similar to the original. Formats such as FLAC
//! are *lossless* and give back the same samples. *Ogg* is the container, the layout of the file
//! that carries the Vorbis audio.
//!
//! This crate reads and writes whole files in memory, or block by block, with their title, artist
//! and pictures.
//!
//! In this documentation a *frame* is one time step of audio: one sample for each channel. A Vorbis
//! file stores compressed pieces of audio called *packets*, grouped into the *pages* of Ogg. You do
//! not have to deal with those.
//!
//! # Quick start
//!
//! One second of a 440 Hz tone, written as a file in memory and read back:
//!
//! ```
//! use core::f32::consts::TAU;
//! use tutti_vorbis::Quality;
//! use tutti_vorbis::tutti_buffers::AudioBuf;
//! use tutti_vorbis::tutti_units::SampleRate;
//!
//! let tone: Vec<f32> = (0..48_000)
//!     .map(|n| 0.5 * (TAU * 440.0 * n as f32 / 48_000.0).sin())
//!     .collect();
//! let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &tone);
//! let file = tutti_vorbis::encode(&audio, Quality::default())?;
//! // Much smaller than the 96 000 bytes of the same audio in 16-bit samples.
//! assert!(file.len() < 48_000);
//!
//! let decoded = tutti_vorbis::decode(&file)?;
//! assert_eq!(decoded.frames(), audio.frames()); // the same length
//! // Lossy: close to the original, but not equal to it.
//! let samples = decoded.as_planes().plane(0);
//! assert_ne!(samples, tone);
//! assert!(samples.iter().zip(&tone).all(|(a, b)| (a - b).abs() < 0.1));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! For a file on disk, read its bytes with `std::fs::read` and write them with `std::fs::write`.
//!
//! # Which should you use?
//!
//! For a whole file that fits in memory, use [`encode`] and [`decode`].
//!
//! To read a long file piece by piece, or to start in the middle of it, use a [`Decoder`].
//! [`Decoder::with_reader`] makes more of them for one file, for example to decode it on several
//! threads.
//!
//! To write a file piece by piece, use `Writer`, or [`Encoder`] to get the bytes and write them
//! yourself. `Writer` needs the feature `std`.
//!
//! To store a title or a cover, use [`EncoderOptions`]. To read them, use
//! [`Decoder::comment_header`].
//!
//! The size of the blocks never changes the result, in reading or in writing. Decoding from any
//! position gives the same samples as decoding the whole file.
//!
//! # Writing a file takes a while to produce bytes
//!
//! The headers of a file contain *codebooks*, the tables that the compressed audio refers to. This
//! encoder makes them for each file, which keeps files small, also short ones. To do that it keeps
//! the start of the audio in memory before it writes anything. See
//! [`Encoder`](Encoder#memory) for how much.
//!
//! # Supported files
//!
//! - **Samples:** `f32`, which can be outside the range from -1 to 1. They are not clipped.
//! - **Channels:** the speakers that the specification defines for 1 to 8 channels. Files with
//!   more channels have the map
//!   [`ChannelMap::Discrete`](tutti_buffers::ChannelMap::Discrete), which names no speakers.
//! - **Features:** all features of Vorbis I, including both floor types and all three residue
//!   types (the ways in which the format stores a spectrum).
//! - **Several parts:** files that were appended to each other, also with different channel maps
//!   and sample rates. [`Decoder::next_part`] moves to the next one.
//!
//! **Not supported:** files with several streams that alternate, such as audio with video. They are
//! an error.
//!
//! # Damaged files
//!
//! Opening a file reads its whole first part, because an Ogg page can only be checked with the ones
//! before it. The checksum and the order of all pages, and the positions that they state, are
//! checked then. A [`Decoder`] returns the frames before the damage of a damaged or incomplete
//! file, and then an error.
//!
//! # Specification
//!
//! - [Vorbis I specification](https://xiph.org/vorbis/doc/Vorbis_I_spec.html) (2020).
//! - [RFC 3533: The Ogg Encapsulation Format Version 0](https://www.rfc-editor.org/rfc/rfc3533)
//!   (2003).
//! - Pictures:
//!   [METADATA_BLOCK_PICTURE](https://wiki.xiph.org/VorbisComment#METADATA_BLOCK_PICTURE),
//!   [RFC 9639: FLAC](https://www.rfc-editor.org/rfc/rfc9639#section-8.8) (2024) and
//!   [RFC 4648: Base64](https://www.rfc-editor.org/rfc/rfc4648#section-4) (2006).
//!
//! # Crate features
//!
//! - `std` (default): `Writer`, reading from any `std::io` reader that can seek, and the
//!   mathematical functions of the standard library. Without it a [`Decoder`] reads from a
//!   [`SliceReader`], which also works when another crate of the build turns the feature on, and
//!   samples can differ by a rounding error, because the functions are those of `libm`.
//! - `serde` (off by default): `Serialize` and `Deserialize` for [`Quality`].
//!
//! The other crates whose types appear here are re-exported, such as [`tutti_units`], so your
//! `Cargo.toml` does not have to list them.
//!
//! The crate is `no_std` and needs `alloc`. It has no `unsafe` code.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod base64;
mod bit_reader;
mod bit_writer;
mod block_plan;
mod channel_layout;
mod codebook;
mod codebook_builder;
mod comment_header;
mod decibel_table;
mod decoder;
mod encoder;
mod encoder_options;
mod file;
#[cfg(not(any(feature = "std", test)))]
mod float;
mod floor;
mod floor_builder;
mod masking;
mod packet_decoder;
mod packet_reader;
mod page_writer;
mod picture;
mod residue;
mod residue_builder;
mod sample_history;
mod setup;
mod stream_builder;
mod stream_index;
mod transform;
#[cfg(feature = "std")]
mod writer;

pub use comment_header::{CommentField, CommentHeader};
pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, Quality, SpecError, encode};
pub use encoder_options::{EncoderOptions, MetadataError};
pub use file::decode;
pub use tutti_audio_file::{Picture, PictureKind, PictureSource, SliceReader};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use writer::{WriteError, Writer};

/// The reading and seeking traits, [`io`](tutti_audio_file::io), that this crate's decoders take,
/// re-exported.
pub use tutti_audio_file;

/// The audio buffers, sample types and channel maps this crate takes and returns, re-exported.
pub use tutti_buffers;

/// The sample rates, frame positions and levels this crate takes and returns, re-exported.
pub use tutti_units;

// The README's examples are compiled as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
