#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod bit_reader;
mod byte_reader;
mod channel_layout;
mod checksum;
mod codebook;
mod decibel_table;
mod decoder;
mod file;
mod floor;
mod packet_decoder;
mod packet_reader;
mod page;
mod residue;
mod setup;
mod stream_index;
mod transform;

pub use decoder::{DecodeError, Decoder};
pub use file::decode;
