#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod bands;
mod bit_reader;
mod byte_reader;
mod checksum;
mod decoder;
mod encoder_tag;
mod file;
mod frame_decoder;
mod frame_index;
mod header;
mod huffman;
mod huffman_codes;
mod scale_factors;
mod side_info;
mod stereo;
mod synthesis;
mod synthesis_window;
mod tags;
mod transform;

pub use decoder::{DecodeError, Decoder};
pub use file::decode;
