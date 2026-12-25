#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod byte_reader;
pub mod companding;
pub mod ima_adpcm;
pub mod io;
#[cfg(not(feature = "std"))]
mod memory;
pub mod ogg;
mod picture;
mod slice_reader;

pub use byte_reader::ByteReader;
pub use picture::{Picture, PictureKind, PictureSource};
pub use slice_reader::SliceReader;
