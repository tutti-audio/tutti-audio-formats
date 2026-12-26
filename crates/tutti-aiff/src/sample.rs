//! The sample formats an AIFF file can store.

use tutti_buffers::{I24, Sample};

mod sealed {
    pub trait Sealed {}
}

/// A type of sample that an AIFF file can store as it is.
///
/// The sample type sets the bit depth of the file: `i16` gives 16 bits. This trait is sealed, and
/// implemented for `i8`, `i16`, [`I24`], `i32`, `f32` and `f64`.
///
/// AIFF stores integers as signed. So `u8`, `u16` and `u32` must first be converted with
/// [`convert`](tutti_buffers::convert).
pub trait AiffSample: Sample + sealed::Sealed {}

macro_rules! impl_aiff_sample {
    ($($sample:ty),*) => {
        $(
            impl sealed::Sealed for $sample {}
            impl AiffSample for $sample {}
        )*
    };
}

impl_aiff_sample!(i8, i16, I24, i32, f32, f64);

/// Returns the size of an encoded sample in bytes.
pub(crate) const fn bytes_per_sample<S: Sample>() -> usize {
    (S::BITS / 8) as usize
}
