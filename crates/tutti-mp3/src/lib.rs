//! Reads and writes MP3 files: small audio files that play almost everywhere.
//!
//! MP3 is *lossy*: the encoder leaves out what a listener is unlikely to hear, so that the file is
//! much smaller and the decoded samples are only similar to the original. Formats such as FLAC are
//! *lossless* and give back the same samples.
//!
//! This crate reads and writes whole files in memory, or block by block, with their title, artist
//! and pictures. It also reads the two older formats of the same family, MPEG Audio Layers I and II
//! (files that end with `.mp2`).
//!
//! In this documentation a *frame* is one time step of audio: one sample for each channel. An MP3
//! file is made of compressed blocks of 576 or 1152 frames each, which are called *MP3 frames*.
//!
//! # Quick start
//!
//! One second of a 440 Hz tone, written as an MP3 file in memory and read back:
//!
//! ```
//! use core::f32::consts::TAU;
//! use tutti_mp3::tutti_buffers::AudioBuf;
//! use tutti_mp3::tutti_units::SampleRate;
//!
//! let tone: Vec<f32> = (0..48_000)
//!     .map(|n| 0.5 * (TAU * 440.0 * n as f32 / 48_000.0).sin())
//!     .collect();
//! let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &tone);
//! let file = tutti_mp3::encode(&audio)?;
//! // Much smaller than the 96 000 bytes of the same audio in 16-bit samples.
//! assert!(file.len() < 48_000);
//!
//! let decoded = tutti_mp3::decode(&file)?;
//! assert_eq!(decoded.frames(), audio.frames()); // the same length
//! // Lossy: close to the original, but not equal to it.
//! let samples = decoded.as_planes().plane(0);
//! assert_ne!(samples, tone);
//! assert!(samples.iter().zip(&tone).all(|(a, b)| (a - b).abs() < 0.05));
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
//! To choose the size of a file or to store a title and a cover, use [`EncoderOptions`]. To read
//! them, use [`Decoder::id3v2_tag`] and [`Decoder::id3v1_tag`]. (A *tag* is text and pictures
//! stored before or after the audio; ID3 is the usual one.)
//!
//! The size of the blocks never changes the result, in reading or in writing. Decoding from any
//! position gives the same samples as decoding the whole file.
//!
//! # Why a decoded file can start with silence
//!
//! An MP3 encoder and decoder work on overlapping blocks of audio, so the output comes out later
//! than the input. For a file of this crate that is 1105 frames of extra silence at the start.
//! The end is padded too, to fill the last MP3 frame.
//!
//! Encoders that follow LAME, a widely used one, state both amounts in the first MP3 frame of the
//! file, and the decoder here removes them. So a file that this crate wrote decodes to exactly as
//! many frames as were encoded. A file that does not state them keeps the silence.
//!
//! This crate writes that first frame when the file is finished. A file that still has its initial
//! header keeps the silence:
//!
//! ```
//! use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
//! use tutti_mp3::Encoder;
//! use tutti_units::SampleRate;
//!
//! let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
//! let mut encoder = Encoder::new(spec)?;
//! let mut file = encoder.header().as_bytes().to_vec();
//! encoder.encode(Interleaved::mono(&[0.0; 4800]), &mut file)?;
//! let _header = encoder.finish(&mut file); // not written over the initial one
//!
//! // Six whole MP3 frames of 1152: the silence, the 4800 frames and the padding.
//! assert_eq!(tutti_mp3::decode(&file)?.frames().get(), 6 * 1152);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Some programs only read the amounts from files whose encoder has a name that they know.
//! FFmpeg 8, for example, keeps the 1105 frames at the start of files of this crate, and the
//! padding at the end.
//!
//! # Reading: what is supported
//!
//! - **Samples:** `f32`, which can be outside the range from -1 to 1. They are not clipped.
//! - **Layers:** III, which is MP3, and also II and I.
//! - **Sample rates:** 8 kHz to 48 kHz. This includes MPEG-1, MPEG-2, and the MPEG-2.5 extension
//!   of Layer III.
//! - **Channels:** mono and stereo. Two independent channels, such as two languages, are also
//!   decoded as stereo.
//! - **Bit rates** (bits of file for each second of audio): constant, variable, and *free format*
//!   (a rate that the MP3 frames do not state).
//! - **Tags:** ID3 of the versions 1, 1.1, 2.2, 2.3 and 2.4, except for compressed or encrypted
//!   parts. The `Xing` and `Info` tags of encoders are used. `VBRI`, APE and Lyrics3 tags are
//!   skipped.
//! - **Several parts:** files that were appended to each other, and files whose sample rate,
//!   channel count, layer or version changes. [`Decoder::next_part`] moves to the next part.
//!
//! **Not supported:** the surround sound of MPEG-2, which other decoders also play as stereo.
//!
//! Opening a file reads the whole first part to find its MP3 frames, because the format has no
//! reliable index.
//!
//! # Writing: what is supported
//!
//! - **Samples:** `f32` from -1024 to 1024. Convert other samples first. Values outside of -1 to 1
//!   are kept, but most decoders clip them, and FFmpeg can return wrong samples if they are more
//!   than about 100 times as loud.
//! - **Sample rates and channels:** the nine rates from 8 kHz to 48 kHz that the format has, in
//!   mono or stereo. Others are an error, because nothing resamples or mixes.
//! - **Bit rates:** constant, with any rate that the format has, or variable, with a [`Quality`].
//!   See [`BitRate`]. With the default quality, music needs about 180 kbps.
//! - **Tags:** ID3v2.4.
//! - **Length:** the first MP3 frame states the exact length, a table for seeking, and checksums,
//!   in the same way as LAME.
//!
//! The encoder uses joint stereo (it stores what the two channels share once), short blocks before
//! sudden sounds, and a model of hearing that follows the second one in the standard. High
//! frequencies are left out if the bit rate is low, for example those above 16.8 kHz at 128 kbps
//! in stereo. It is written from the standard, and contains no code of other encoders.
//!
//! **Not supported:** writing Layers I and II, free format, intensity stereo, and the checksums of
//! MP3 frames.
//!
//! # Damaged and incomplete files
//!
//! A [`Decoder`] returns the frames before the damage, and then an error. The format limits what
//! can be noticed:
//!
//! - Most files have no checksums, so damage is only found if it makes the data invalid.
//! - Only the tag of the encoder states the number of frames. With it, an incomplete file is an
//!   error, and a file that another one follows has two parts. If both are true, MP3 frames of the
//!   second file can be taken for the missing ones.
//! - Without that tag, a file that ends between two MP3 frames is accepted, and several such files
//!   that follow each other are one part.
//! - Damage is only found when decoding an MP3 frame. [`Decoder::frames`] is `None` if the
//!   structure of the file is not complete, but not for other damage. The frames after the damage
//!   can be decoded after seeking past it.
//! - A file that was cut from a longer one can start with MP3 frames whose data is missing. They
//!   are silent.
//! - Data before the first MP3 frame is ignored, up to 64 KiB, or 8 KiB if the file does not state
//!   its bit rates. This includes a first MP3 frame that no other one follows.
//! - The field for emphasis (treble that was raised before encoding) is ignored, as in other
//!   decoders. The samples are not corrected.
//!
//! # Specification
//!
//! - ISO/IEC 11172-3:1993 (MPEG-1 Audio).
//! - ISO/IEC 13818-3:1998 (MPEG-2 Audio, lower sample rates).
//! - [ETSI TS 103 466](https://www.etsi.org/deliver/etsi_ts/103400_103499/103466/01.02.01_60/ts_103466v010201p.pdf)
//!   (2019), which describes Layer II for digital radio, and is free. The bit allocation for other
//!   sample rates and Layer I follow [minimp3](https://github.com/lieff/minimp3), which is in the
//!   public domain (CC0).
//! - ID3 tags: [version 1](https://id3.org/ID3v1), [2.2](https://id3.org/id3v2-00),
//!   [2.3](https://id3.org/id3v2.3.0) and [2.4](https://id3.org/id3v2.4.0-structure) with its
//!   [frames](https://id3.org/id3v2.4.0-frames).
//!
//! # Crate features
//!
//! - `std` (default): `Writer`, reading from any `std::io` reader that can seek, and the
//!   mathematical functions of the standard library. Without it a [`Decoder`] reads from a
//!   [`SliceReader`], which also works when another crate of the build turns the feature on, and
//!   samples can differ by a rounding error, because the functions are those of `libm`.
//! - `serde` (off by default): `Serialize` and `Deserialize` for [`Quality`] and [`BitRate`].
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

mod allocation;
mod analysis;
mod bands;
mod bit_rate;
mod bit_reader;
mod bit_writer;
mod block_plan;
mod checksum;
mod decoder;
mod encoder;
mod encoder_options;
mod encoder_tag;
mod file;
#[cfg(not(any(feature = "std", test)))]
mod float;
mod fourier;
mod frame_decoder;
mod frame_index;
mod frame_writer;
mod header;
mod huffman;
mod huffman_codes;
mod huffman_encoder;
mod id3v1;
mod id3v2;
mod id3v2_writer;
mod masking;
mod picture;
mod quantizer;
mod rate_control;
mod scale_factor_encoder;
mod scale_factors;
mod side_info;
mod stereo;
mod subbands;
mod synthesis;
mod synthesis_window;
mod tags;
mod transform;
#[cfg(feature = "std")]
mod writer;

pub use bit_rate::{BitRate, Quality};
pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, HeaderBytes, SpecError, encode};
pub use encoder_options::EncoderOptions;
pub use file::decode;
pub use id3v1::Id3v1Tag;
pub use id3v2::{Id3v2Contents, Id3v2Fault, Id3v2Frame, Id3v2Tag};
pub use id3v2_writer::MetadataError;
pub use picture::Picture;
pub use tutti_audio_file::{PictureKind, PictureSource, SliceReader};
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
