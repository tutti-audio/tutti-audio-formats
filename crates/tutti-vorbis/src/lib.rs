#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
use std::io;

mod base64;
mod bit_reader;
mod bit_writer;
mod block_plan;
mod byte_reader;
mod channel_layout;
mod checksum;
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
#[cfg(not(feature = "std"))]
mod io;
mod masking;
mod packet_decoder;
mod packet_reader;
mod page;
mod page_writer;
mod picture;
mod residue;
mod residue_builder;
mod sample_history;
mod setup;
mod slice_reader;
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
pub use picture::{Picture, PictureKind, PictureSource};
pub use slice_reader::SliceReader;
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use writer::{WriteError, Writer};
