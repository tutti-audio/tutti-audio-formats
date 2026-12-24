#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
use std::io;

mod application_block;
mod bit_reader;
mod byte_reader;
mod channel_layout;
mod checksum;
mod decoder;
#[cfg(feature = "std")]
mod encoder;
#[cfg(feature = "std")]
mod encoder_options;
mod file;
mod frame_decoder;
#[cfg(feature = "std")]
mod frame_encoder;
#[cfg(feature = "std")]
mod header;
#[cfg(not(feature = "std"))]
mod io;
mod metadata;
mod ogg;
mod picture;
#[cfg(feature = "std")]
mod sample;
mod slice_reader;
mod vorbis_comment;
#[cfg(feature = "std")]
mod writer;

pub use application_block::ApplicationBlock;
pub use decoder::{DecodeError, Decoder};
#[cfg(feature = "std")]
pub use encoder::{EncodeError, Encoder, SpecError};
#[cfg(feature = "std")]
pub use encoder_options::{EncoderOptions, MetadataError};
pub use file::decode;
#[cfg(feature = "std")]
pub use file::encode;
#[cfg(feature = "std")]
pub use frame_encoder::CompressionLevel;
#[cfg(feature = "std")]
pub use header::HeaderBytes;
pub use picture::{Picture, PictureKind, PictureSource};
#[cfg(feature = "std")]
pub use sample::FlacSample;
pub use slice_reader::SliceReader;
pub use vorbis_comment::{CommentField, VorbisComment};
#[cfg(feature = "std")]
pub use writer::{WriteError, Writer};
