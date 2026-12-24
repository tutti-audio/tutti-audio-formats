#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
use std::io;

mod bit_reader;
mod byte_reader;
mod channel_layout;
mod checksum;
mod codebook;
mod decibel_table;
mod decoder;
mod file;
#[cfg(not(any(feature = "std", test)))]
mod float;
mod floor;
#[cfg(not(feature = "std"))]
mod io;
mod packet_decoder;
mod packet_reader;
mod page;
mod residue;
mod setup;
mod slice_reader;
mod stream_index;
mod transform;

pub use decoder::{DecodeError, Decoder};
pub use file::decode;
pub use slice_reader::SliceReader;
