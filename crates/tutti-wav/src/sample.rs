//! [`WavSample`], the sample formats a WAV file holds.

use tutti_buffers::{I24, Sample};

mod sealed {
    pub trait Sealed {}
}

/// A sample format a WAV file holds as it is: `u8`, `i16`, [`I24`], `i32`, `f32` or `f64`.
///
/// WAV stores integers of up to 8 bits as unsigned and wider ones as signed, so `i8`, `u16` and
/// `u32` are not among them: [`convert`](tutti_buffers::convert) to one that is.
pub trait WavSample: Sample + sealed::Sealed {}

macro_rules! wav_sample {
    ($($t:ty),*) => {
        $(
            impl sealed::Sealed for $t {}
            impl WavSample for $t {}
        )*
    };
}

wav_sample!(u8, i16, I24, i32, f32, f64);

/// The bytes one value takes.
pub(crate) const fn sample_bytes<S: Sample>() -> usize {
    (S::BITS / 8) as usize
}
