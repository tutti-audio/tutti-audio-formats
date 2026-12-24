#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod broadcast;
mod channel_layout;
mod chunk;
mod decoder;
mod encoder;
mod file;
mod header;
mod instrument;
mod markers;
mod sample;

pub use broadcast::{
    BroadcastError, BroadcastExtension, BroadcastFault, Date, Loudness, LoudnessKind, Time,
};
pub use decoder::{DecodeError, Decoder};
pub use encoder::{EncodeError, Encoder, HeaderBytes, SpecError};
pub use file::{decode, encode};
pub use header::{Header, HeaderError};
pub use instrument::{Instrument, InstrumentError, InstrumentFault, Loop, LoopKind};
pub use markers::{Marker, MarkerError, MarkerFault, Markers};
pub use sample::WavSample;
