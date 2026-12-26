//! The sample formats a WAV file can store.

use tutti_buffers::{I24, Sample};

mod sealed {
    pub trait Sealed {}
}

/// A type of sample that a WAV file can store as it is.
///
/// The sample type sets the bit depth of the file: `i16` gives 16 bits. This trait is sealed, and
/// implemented for `u8`, `i16`, [`I24`], `i32`, `f32` and `f64`.
///
/// WAV stores 8-bit integers as unsigned and wider integers as signed. So `i8`, `u16` and `u32`
/// must first be converted with [`convert`](tutti_buffers::convert).
pub trait WavSample: Sample + sealed::Sealed {}

macro_rules! impl_wav_sample {
    ($($sample:ty),*) => {
        $(
            impl sealed::Sealed for $sample {}
            impl WavSample for $sample {}
        )*
    };
}

impl_wav_sample!(u8, i16, I24, i32, f32, f64);

/// Returns the size of an encoded sample in bytes.
pub(crate) const fn bytes_per_sample<S: Sample>() -> usize {
    (S::BITS / 8) as usize
}
