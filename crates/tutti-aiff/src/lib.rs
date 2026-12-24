#![doc = include_str!("../README.md")]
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
