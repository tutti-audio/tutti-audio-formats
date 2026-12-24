#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod bit_reader;
mod byte_reader;
mod channel_layout;
mod checksum;
mod decoder;
mod encoder;
mod file;
mod frame_decoder;
mod frame_encoder;
mod header;
mod metadata;
mod sample;

pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, SpecError};
pub use file::{decode, encode};
pub use frame_encoder::CompressionLevel;
pub use header::HeaderBytes;
pub use sample::FlacSample;
