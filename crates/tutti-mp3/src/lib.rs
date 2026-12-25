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
mod analysis;
mod bands;
mod bit_rate;
mod bit_reader;
mod bit_writer;
mod block_plan;
mod byte_reader;
mod checksum;
mod decoder;
mod encoder;
mod encoder_options;
mod encoder_tag;
mod file;
#[cfg(not(any(feature = "std", test)))]
mod float;
mod fourier;
mod frame_decoder;
mod frame_index;
mod frame_writer;
mod header;
mod huffman;
mod huffman_codes;
mod huffman_encoder;
mod id3v1;
mod id3v2;
mod id3v2_writer;
#[cfg(not(feature = "std"))]
mod io;
mod masking;
mod picture;
mod quantizer;
mod rate_control;
mod scale_factor_encoder;
mod scale_factors;
mod side_info;
mod slice_reader;
mod stereo;
mod subbands;
mod synthesis;
mod synthesis_window;
mod tags;
mod transform;
#[cfg(feature = "std")]
mod writer;

pub use bit_rate::{BitRate, Quality};
pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, HeaderBytes, SpecError, encode};
pub use encoder_options::EncoderOptions;
pub use file::decode;
pub use id3v1::Id3v1Tag;
pub use id3v2::{Id3v2Contents, Id3v2Fault, Id3v2Frame, Id3v2Tag};
pub use id3v2_writer::MetadataError;
pub use picture::{Picture, PictureKind, PictureSource};
pub use slice_reader::SliceReader;
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use writer::{WriteError, Writer};
