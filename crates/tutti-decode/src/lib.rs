#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod channel_layout;
mod decoder;
mod error;
mod file;
mod source;

pub use decoder::Decoder;
pub use error::DecodeError;
pub use file::decode;
