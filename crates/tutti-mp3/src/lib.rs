#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
use std::io;

mod allocation;
mod bands;
mod bit_reader;
mod byte_reader;
mod checksum;
mod decoder;
mod encoder_tag;
mod file;
#[cfg(not(any(feature = "std", test)))]
mod float;
mod frame_decoder;
mod frame_index;
mod header;
mod huffman;
mod huffman_codes;
mod id3v1;
mod id3v2;
#[cfg(not(feature = "std"))]
mod io;
mod picture;
mod scale_factors;
mod side_info;
mod slice_reader;
mod stereo;
mod subbands;
mod synthesis;
mod synthesis_window;
mod tags;
mod transform;

pub use decoder::{DecodeError, Decoder};
pub use file::decode;
pub use id3v1::Id3v1Tag;
pub use id3v2::{Id3v2Contents, Id3v2Fault, Id3v2Frame, Id3v2Tag};
pub use picture::{Picture, PictureKind, PictureSource};
pub use slice_reader::SliceReader;
