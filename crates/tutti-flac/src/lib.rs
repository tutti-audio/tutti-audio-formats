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
#[cfg(not(feature = "std"))]
mod io;
mod linear_prediction;
mod metadata;
mod ogg;
mod picture;
mod residual_coding;
mod sample;
mod slice_reader;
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
pub use picture::{Picture, PictureKind, PictureSource};
pub use sample::FlacSample;
pub use slice_reader::SliceReader;
pub use vorbis_comment::{CommentField, VorbisComment};
#[cfg(feature = "std")]
pub use writer::{WriteError, Writer};
