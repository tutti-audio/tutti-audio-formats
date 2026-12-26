//! Reading and writing of WAV files, a common format for uncompressed audio.
//!
//! A WAV file stores sound as *samples*, numbers that give the level of the signal at one moment. A
//! *frame* is one sample for each channel, such as left and right. The *sample rate* is the number
//! of frames per second, and the *bit depth* is the number of bits of a sample: 16 on a CD.
//!
//! # Examples
//!
//! Writing a short recording of one channel, and reading it back:
//!
//! ```
//! use tutti_wav::tutti_buffers::{AnyAudioBuf, AudioBuf};
//! use tutti_wav::tutti_units::SampleRate;
//!
//! let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000]);
//! let file: Vec<u8> = tutti_wav::encode(&audio)?; // then `std::fs::write("a.wav", &file)`
//!
//! // Decoding returns the samples, in the sample format of the file.
//! let AnyAudioBuf::I16(read) = tutti_wav::decode(&file)? else {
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
//! use tutti_buffers::{AudioBuf, ChannelMap, SampleFormat};
//! use tutti_units::{Frame, SampleRate};
//! use tutti_wav::Header;
//!
//! # let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000]))?;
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
//! - [`Instrument`]: the note and the loops for a sampler.
//! - [`Markers`]: named positions and regions.
//! - [`BroadcastExtension`]: where a recording comes from, and where it belongs on a timeline.
//! - [`Info`]: the title, artist and other texts.
//! - [`chunks`](fn@chunks): every chunk, also those that this crate does not parse.
//!
//! [`Encoder`] and `Writer` can also store the first four, after the samples.
//!
//! # Which files are supported?
//!
//! - **Sample formats:** `u8`, `i16`, [`I24`](tutti_buffers::I24), `i32`, `f32` and `f64`. See
//!   [`WavSample`].
//! - **Compressed formats:** those of [`Compression`] are decoded as `i16`, but not encoded. ADPCM
//!   with an extensible header is not supported.
//! - **Wave lists:** a file with several `data` chunks and silence between them is read with
//!   [`segments`](fn@segments), not with [`decode`] and `Reader`.
//! - **Sample rates:** whole numbers of hertz.
//! - **File size:** up to 4 GiB. Larger files use the RF64 variant of the format, which
//!   [`Encoder::new_rf64`] writes. BW64 files can be decoded.
//!
//! # What is inside a file?
//!
//! Inside, a WAV file is a list of *chunks*. Each chunk has a name of four characters, a size, and
//! that many bytes of data.
//!
//! This is the file of the first example, written out chunk by chunk:
//!
//! ```
//! use tutti_buffers::AudioBuf;
//! use tutti_units::SampleRate;
//!
//! // The file starts with its size and type.
//! let mut file = b"RIFF\x28\0\0\0WAVE".to_vec();
//! // The `fmt ` chunk: integers, 1 channel, 48000 frames and 96000 bytes per second,
//! // 2 bytes per frame and 16 bits per sample.
//! file.extend_from_slice(b"fmt \x10\0\0\0\x01\0\x01\0\x80\xBB\0\0\0\x77\x01\0\x02\0\x10\0");
//! // The `data` chunk: the samples 1000 and -1000.
//! file.extend_from_slice(b"data\x04\0\0\0\xE8\x03\x18\xFC");
//!
//! let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1000i16, -1000]);
//! assert_eq!(tutti_wav::encode(&audio)?, file);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Channels and speakers
//!
//! A [`ChannelMap`](tutti_buffers::ChannelMap) says which speaker each channel is for. A file can
//! store these:
//!
//! - Speakers in the order of the WAV *channel mask*, a number with one bit for each speaker.
//! - `ChannelMap::Discrete`, channels without speakers.
//! - Furse-Malham *ambisonics*, which describes a whole sound field, up to third order, also with
//!   fewer or no vertical components. Such files should have the extension `.amb`.
//!
//! Other channel maps return an error. This includes `SoundSystem::Surround71`, which has its side
//! speakers before its back speakers.
//!
//! A plain PCM file does not say which speakers its channels are for. With more than two channels,
//! it is decoded as `ChannelMap::Discrete`.
//!
//! # Specifications
//!
//! - [Multimedia Programming Interface and Data Specifications 1.0][riffmci] (1991): the RIFF
//!   structure, the PCM format and the `INFO` list.
//! - [New Multimedia Data Types and Data Techniques][riffnew] (1994): the `fact` and `smpl` chunks,
//!   and the compressed formats.
//! - [Recommendation ITU-T G.711](https://www.itu.int/rec/T-REC-G.711) (1988): A-law and µ-law.
//! - [Multiple Channel Audio Data and WAVE Files][extensible]: `WAVE_FORMAT_EXTENSIBLE` and the
//!   channel mask.
//! - [EBU Tech 3306](https://tech.ebu.ch/docs/tech/tech3306v1_1.pdf) (2009): RF64, for files over
//!   4 GiB.
//! - [EBU Tech 3285](https://tech.ebu.ch/docs/tech/tech3285.pdf) version 2 (2011): the Broadcast
//!   Wave Format and its `bext` chunk.
//! - [Recommendation ITU-R BS.2088](https://www.itu.int/rec/R-REC-BS.2088): the BW64 variant. Only
//!   its `ds64` chunk is read, by the rules of RF64.
//! - [The AMB Ambisonic File Format][amb], by Richard Dobson: ambisonics.
//!
//! [riffmci]: https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/Docs/riffmci.pdf
//! [riffnew]: https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/Docs/RIFFNEW.pdf
//! [extensible]: https://learn.microsoft.com/en-us/previous-versions/windows/hardware/design/dn653308(v=vs.85)
//! [amb]: https://web.archive.org/web/20130522012313/http://people.bath.ac.uk/masrwd/bformat.html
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

mod broadcast;
mod channel_layout;
mod chunk;
mod chunks;
mod compression;
mod decoder;
mod encoder;
mod file;
mod header;
mod info;
mod instrument;
mod markers;
mod metadata;
#[cfg(feature = "std")]
mod reader;
mod sample;
mod segments;
#[cfg(feature = "std")]
mod writer;

pub use broadcast::{
    BroadcastError, BroadcastExtension, BroadcastFault, Date, Loudness, LoudnessKind, Time,
};
pub use chunk::ChunkError;
pub use chunks::{Chunk, Chunks, chunks};
pub use compression::Compression;
pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, HeaderBytes, SpecError};
pub use file::{decode, encode};
pub use header::{Header, HeaderError};
pub use info::{Info, InfoFault, InfoId, InfoText};
pub use instrument::{Instrument, InstrumentError, InstrumentFault, Loop, LoopKind};
pub use markers::{Marker, MarkerError, MarkerFault, Markers};
pub use metadata::MetadataError;
#[cfg(feature = "std")]
pub use reader::{ReadError, Reader};
pub use sample::WavSample;
pub use segments::{Segment, Segments, segments};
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
