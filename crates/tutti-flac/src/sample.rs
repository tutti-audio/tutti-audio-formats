//! The sample formats this crate can encode.

use tutti_buffers::{I24, Sample};

mod sealed {
    pub trait Sealed {
        /// Returns the sample as an integer with the same value.
        fn to_integer(self) -> i32;
    }
}

pub(crate) use sealed::Sealed;

/// A sample type that a FLAC file can store as it is.
///
/// It is implemented for `i8`, `i16`, [`I24`] and `i32`, and for no other types. FLAC cannot store
/// floats or unsigned integers, so convert those first with
/// [`convert`](tutti_buffers::convert).
///
/// # Examples
///
/// Encoding audio that is in floats, as 16-bit samples:
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::SampleRate;
///
/// let floats = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.5f32, -1.0]);
/// // This rounds each sample. Full scale, 1.0, becomes the largest integer.
/// let integers: AudioBuf<i16> = floats.map(|sample| (sample * 32_768.0) as i16);
/// let file = tutti_flac::encode(&integers)?;
/// assert_eq!(integers.as_planes().plane(0), [16_384, -32_768]);
/// # Ok::<(), tutti_flac::EncodeError>(())
/// ```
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
