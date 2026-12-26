//! Reading and writing of AIFF files, the common format for uncompressed audio on Apple computers.
//!
//! An AIFF file stores sound as *samples*, numbers that give the level of the signal at one moment.
//! A *frame* is one sample for each channel, such as left and right. The *sample rate* is the
//! number of frames per second, and the *bit depth* is the number of bits of a sample: 16 on a CD.
//!
//! AIFF-C is a variant of AIFF that can also store floating-point and compressed samples, and this
//! crate reads both.
//!
//! # Examples
//!
//! Writing a short recording of one channel, and reading it back:
//!
//! ```
//! use tutti_aiff::tutti_buffers::{AnyAudioBuf, AudioBuf};
//! use tutti_aiff::tutti_units::SampleRate;
//!
//! let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000]);
//! let file: Vec<u8> = tutti_aiff::encode(&audio)?; // then `std::fs::write("a.aiff", &file)`
//!
//! // Decoding returns the samples, in the sample format of the file.
//! let AnyAudioBuf::I16(read) = tutti_aiff::decode(&file)? else {
//!     return Err("not a 16-bit file".into());
//! };
//! assert_eq!(read.as_planes().plane(0), [1000, -1000]);
//! assert_eq!(read, audio);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Looking at a file before decoding it:
//!
//! ```
//! use tutti_aiff::Header;
//! use tutti_buffers::{AudioBuf, ChannelMap, SampleFormat};
//! use tutti_units::{Frame, SampleRate};
//!
//! # let file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000]))?;
//! let header = Header::parse(&file)?;
//! assert_eq!(header.spec().sample_rate, SampleRate::HZ_48000);
//! assert_eq!(header.spec().channels, ChannelMap::MONO);
//! assert_eq!(header.sample_format(), SampleFormat::I16);
//! assert_eq!(header.frames(), Frame::new(2)); // the length
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Samples are stored and loaded exactly. Nothing converts them or adds *dither*, the faint noise
//! used when the bit depth is reduced.
//!
//! # Which type should you use?
//!
//! For a whole file in memory, use [`encode`] and [`decode`].
//!
//! For a file that is read or written a block at a time, such as a long recording:
//!
//! - `Reader` reads anything that implements `Read` and `Seek`, such as a file.
//! - `Writer` writes to anything that implements `Write` and `Seek`.
//!
//! To do the input and output yourself, for example on a socket or without `std`:
//!
//! - [`Header`] parses the start of a file.
//! - [`Decoder`] decodes any range of its frames.
//! - [`Encoder`] turns blocks of samples into bytes.
//!
//! For what a file says about its sound:
//!
//! - [`Instrument`]: the note, the loops and other settings for a sampler.
//! - [`Markers`]: named positions.
//! - [`TextChunks`]: the name, author, copyright and annotations.
//! - [`chunks`](fn@chunks): every chunk, also those that this crate does not parse.
//!
//! [`Encoder`] and `Writer` can also store the first three, after the samples.
//!
//! # Which files are supported?
//!
//! - **Sample formats:** `i8`, `i16`, [`I24`](tutti_buffers::I24), `i32`, `f32` and `f64`. See
//!   [`AiffSample`]. Floats are written as AIFF-C. Files of the `sowt` type, which have
//!   little-endian samples, can be decoded.
//! - **Compressed formats:** those of [`Compression`] are decoded as `i16`, but not encoded.
//! - **Sample rates:** any positive number, also with a fraction.
//! - **File size:** up to 2 GiB when encoding, because AIFF stores sizes as signed 32-bit integers.
//!
//! # What is inside a file?
//!
//! Inside, the file is a list of *chunks*. Each chunk has a name of four characters, a size, and
//! that many bytes of data.
//!
//! This is the file of the first example, written out chunk by chunk:
//!
//! ```
//! use tutti_buffers::AudioBuf;
//! use tutti_units::SampleRate;
//!
//! // The file starts with its size and type.
//! let mut file = b"FORM\0\0\0\x32AIFF".to_vec();
//! // The `COMM` chunk: 1 channel, 2 frames, 16 bits per sample, and 48000 frames per second as an
//! // 80-bit float.
//! file.extend_from_slice(b"COMM\0\0\0\x12\0\x01\0\0\0\x02\0\x10\x40\x0E\xBB\x80\0\0\0\0\0\0");
//! // The `SSND` chunk: 8 bytes that are zero in most files, then the samples 1000 and -1000.
//! file.extend_from_slice(b"SSND\0\0\0\x0C\0\0\0\0\0\0\0\0\x03\xE8\xFC\x18");
//!
//! let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000]);
//! assert_eq!(tutti_aiff::encode(&audio)?, file);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Channels and speakers
//!
//! A [`ChannelMap`](tutti_buffers::ChannelMap) says which speaker each channel is for. A file can
//! store speakers in any order, `ChannelMap::Discrete` (channels without speakers), and first-order
//! Furse-Malham *ambisonics*, which describes a whole sound field. Other ambisonics return an
//! error.
//!
//! A channel map that is not the default for its channel count is stored in a `CHAN` chunk, which
//! Apple added to the format.
//!
//! When decoding, a channel can have a label that names no speaker, such as one of a mid-side
//! recording. It is a `Speaker::Unknown` with the label of the Core Audio Format specification. A
//! channel without a label is `Speaker::Unassigned`.
//!
//! # Specifications
//!
//! - [Audio Interchange File Format, version 1.3][aiff] (1989).
//! - [Audio Interchange File Format AIFF-C][aifc] (1991).
//! - [Apple Core Audio Format Specification][caf]: the contents of the `CHAN` chunk.
//! - [Recommendation ITU-T G.711](https://www.itu.int/rec/T-REC-G.711) (1988): A-law and µ-law.
//! - [Apple Technical Note TN1081][tn1081] (1996): the packets of IMA ADPCM.
//!
//! [aiff]: https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/AIFF/Docs/AIFF-1.3.pdf
//! [aifc]: https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/AIFF/Docs/AIFF-C.9.26.91.pdf
//! [caf]: https://developer.apple.com/library/archive/documentation/MusicAudio/Reference/CAFSpec/CAF_spec/CAF_spec.html
//! [tn1081]: https://web.archive.org/web/20041011221853/http://developer.apple.com/technotes/tn/tn1081.html
//!
//! # Crate features
//!
//! - `std` (on by default): `Reader` and `Writer`.
//!
//! Without it the crate is `no_std` and needs only `alloc`.
//!
//! The other crates whose types appear here are re-exported, such as [`tutti_units`], so your
//! `Cargo.toml` does not have to list them.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod channel_layout;
mod chunk;
mod chunks;
mod compression;
mod decoder;
mod encoder;
mod extended;
mod file;
mod header;
mod instrument;
mod markers;
mod metadata;
#[cfg(feature = "std")]
mod reader;
mod sample;
mod text_chunks;
#[cfg(feature = "std")]
mod writer;

pub use chunks::{Chunk, ChunkError, Chunks, chunks};
pub use compression::Compression;
pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, HeaderBytes, SpecError};
pub use file::{decode, encode};
pub use header::{Header, HeaderError};
pub use instrument::{Instrument, InstrumentError, InstrumentFault, Loop, LoopError, LoopKind};
pub use markers::{Marker, MarkerError, MarkerFault, Markers};
pub use metadata::MetadataError;
#[cfg(feature = "std")]
pub use reader::{ReadError, Reader};
pub use sample::AiffSample;
pub use text_chunks::{TextChunkFault, TextChunks};
#[cfg(feature = "std")]
pub use writer::{WriteError, Writer};

/// The audio buffers, sample types and channel maps this crate takes and returns, re-exported.
pub use tutti_buffers;

/// The sample rates, frame positions and levels this crate takes and returns, re-exported.
pub use tutti_units;

// The README's examples are compiled as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
