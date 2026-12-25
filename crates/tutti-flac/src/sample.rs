//! The sample formats this crate can encode.

use tutti_buffers::{I24, Sample};

mod sealed {
    pub trait Sealed {
        /// Returns the sample as an integer with the same value.
        fn to_integer(self) -> i32;
    }
}

pub(crate) use sealed::Sealed;

/// A sample format that this crate can encode without conversion.
///
/// This trait is sealed, and implemented for `i8`, `i16`, [`I24`] and `i32`. FLAC cannot store
/// floats or unsigned integers, so other formats must first be converted with
/// [`convert`](tutti_buffers::convert).
pub trait FlacSample: Sample + Sealed {}

impl Sealed for i8 {
    fn to_integer(self) -> i32 {
        self.into()
    }
}

impl Sealed for i16 {
    fn to_integer(self) -> i32 {
        self.into()
    }
}

impl Sealed for I24 {
    fn to_integer(self) -> i32 {
        self.get()
    }
}

impl Sealed for i32 {
    fn to_integer(self) -> i32 {
        self
    }
}

impl FlacSample for i8 {}
impl FlacSample for i16 {}
impl FlacSample for I24 {}
impl FlacSample for i32 {}
