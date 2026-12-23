#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod channel_layout;
mod encoder;
mod file;
mod frame_encoder;
mod header;
mod sample;

pub use encoder::{EncodeError, Encoder, SpecError};
pub use file::encode;
pub use frame_encoder::CompressionLevel;
pub use header::HeaderBytes;
pub use sample::FlacSample;
