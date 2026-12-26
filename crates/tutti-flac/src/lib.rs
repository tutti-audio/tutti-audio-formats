//! Reads and writes FLAC files: audio stored in less space, with every sample unchanged.
//!
//! FLAC is *lossless*: a file is smaller than the raw audio, and decoding it gives back exactly the
//! samples that were encoded. Formats such as MP3 are *lossy*: their files are much smaller, but
//! the decoded samples are only similar to the original.
//!
//! This crate reads and writes whole files in memory, or block by block. It also reads and writes
//! the title, the artist, pictures and the tracks of a CD.
//!
//! In this documentation a *frame* is one time step of audio: one sample for each channel. A FLAC
//! file also stores its audio in compressed blocks of many frames, which the format calls frames
//! too. You do not have to deal with those.
//!
//! # Quick start
//!
//! Encoding 16-bit samples as a file in memory, and getting the same samples back:
//!
//! ```
//! use tutti_flac::tutti_buffers::AudioBuf;
//! use tutti_flac::tutti_units::SampleRate;
//!
//! // Three frames of one channel, at 48 000 frames per second.
//! let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[100i16, -200, 300]);
//! let file = tutti_flac::encode(&audio)?;
//!
//! // A file can hold samples of several sizes, so `decode` returns a buffer of any of them.
//! let decoded = AudioBuf::<i16>::try_from(tutti_flac::decode(&file)?)?;
//! assert_eq!(decoded.spec().sample_rate, SampleRate::HZ_48000);
//! assert_eq!(decoded.as_planes().plane(0), [100, -200, 300]); // the first channel
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! For a file on disk, read its bytes with `std::fs::read` and write them with
//! `std::fs::write`.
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
//! The size of the blocks never changes the result, in reading or in writing. Decoding from any
//! position of an undamaged file gives the same samples as decoding the whole file.
//!
//! To store a title, a cover or the tracks of a CD, use [`EncoderOptions`]. To read them, use
//! [`Decoder::vorbis_comment`], [`Decoder::pictures`] and [`Decoder::cue_sheets`].
//!
//! To check that a file is intact, use [`Decoder::verify_checksum`].
//!
//! To get the data that other programs stored in a file, such as the chunks of the WAV file it was
//! made from, use [`Decoder::application_blocks`].
//!
//! # Supported files
//!
//! Samples are never converted. Audio that a FLAC file cannot hold as it is gives an error.
//!
//! - **Samples:** `i8`, `i16`, [`I24`](tutti_buffers::I24) and `i32`. Files with 4 to 32 bits per
//!   sample can be decoded, as the smallest of these integers that holds them. FLAC cannot store
//!   floats.
//! - **Channels:** up to 8, with speakers in the order of the WAV channel mask (the standard order
//!   in which WAV files list speakers), or without speakers. Ambisonics (surround sound stored as a
//!   sound field instead of one channel per speaker) are an error.
//! - **Sample rates:** whole numbers up to 1048575 Hz.
//! - **Containers:** a plain FLAC file, or for decoding only, FLAC inside an Ogg file. Opening an
//!   Ogg file reads its whole first stream, because a page can only be checked with the ones
//!   before it.
//!
//! **Not supported:** encoding Ogg files, and Ogg files with several streams at the same time, such
//! as audio with video. Seek tables are ignored, because every FLAC frame states its position.
//!
//! # Files with several parts
//!
//! A file has a new *part* where its sample rate, channel count or bits per sample change, and
//! where one Ogg file was appended to another. [`Decoder::next_part`] moves to the next one.
//!
//! FLAC files without a container cannot be appended to each other. If the first one states its
//! length, decoding returns an error after it, but seeking can find a position in the second one.
//!
//! # Other decoders
//!
//! A channel map other than the default for its channel count is stored in the
//! `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` field of the Vorbis comment (RFC 9639, section 8.6.2).
//!
//! For a sample rate that a FLAC frame can state and the default channel map, a file is in the
//! *streamable subset* of the format, so that other decoders can start at any FLAC frame.
//!
//! The same samples always give the same file, also on another computer.
//!
//! # Specification
//!
//! - [RFC 9639: Free Lossless Audio Codec](https://www.rfc-editor.org/rfc/rfc9639) (2024).
//!   Section 10.1 describes FLAC in Ogg.
//! - [RFC 3533: The Ogg Encapsulation Format](https://www.rfc-editor.org/rfc/rfc3533) (2003).
//!
//! # Crate features
//!
//! - `std` (default): `Writer`, and reading from any `std::io` reader that can seek. Without it a
//!   [`Decoder`] reads from a [`SliceReader`], which also works when another crate of the build
//!   turns the feature on.
//! - `serde` (off by default): `Serialize` and `Deserialize` for [`CompressionLevel`].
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

mod application_block;
mod bit_reader;
mod bit_writer;
mod byte_reader;
mod channel_layout;
mod checksum;
mod cue_sheet;
mod decoder;
mod encoder;
mod encoder_options;
mod file;
mod frame_decoder;
mod frame_encoder;
mod header;
mod linear_prediction;
mod metadata;
mod ogg;
mod residual_coding;
mod sample;
mod subframe;
mod vorbis_comment;
#[cfg(feature = "std")]
mod writer;

pub use application_block::ApplicationBlock;
pub use cue_sheet::{CueSheet, CueTrack, IndexPoint};
pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, SpecError};
pub use encoder_options::{EncoderOptions, MetadataError};
pub use file::{decode, encode};
pub use frame_encoder::CompressionLevel;
pub use header::HeaderBytes;
pub use sample::FlacSample;
pub use tutti_audio_file::{Picture, PictureKind, PictureSource, SliceReader};
pub use vorbis_comment::{CommentField, VorbisComment};
#[cfg(feature = "std")]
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
