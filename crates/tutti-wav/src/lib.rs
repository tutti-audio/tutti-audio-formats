#![doc = include_str!("../README.md")]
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
