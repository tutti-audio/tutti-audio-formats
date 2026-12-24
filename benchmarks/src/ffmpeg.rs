//! The libraries of FFmpeg, as an independent implementation of all formats.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::marker::PhantomData;
use std::ptr::{NonNull, null_mut};

#[repr(C)]
struct RawReference {
    _private: [u8; 0],
}

type Append = extern "C" fn(*mut c_void, *const f64, usize);

unsafe extern "C" {
    fn reference_open(
        bytes: *const u8,
        len: usize,
        channels: *mut c_int,
        sample_rate: *mut c_int,
    ) -> *mut RawReference;
    fn reference_decode(
        reference: *mut RawReference,
        append: Option<Append>,
        context: *mut c_void,
        errors: *mut i64,
    ) -> i64;
    fn reference_close(reference: *mut RawReference);
    fn reference_codec_name(reference: *const RawReference) -> *const c_char;
    fn reference_version() -> *const c_char;
    fn reference_thread_time() -> f64;
}

/// Returns the version of FFmpeg.
#[must_use]
pub fn version() -> String {
    // SAFETY: the function returns a constant string.
    let version = unsafe { CStr::from_ptr(reference_version()) };
    version.to_string_lossy().into_owned()
}

/// Returns the processor time of this thread in seconds.
///
/// Unlike the time of a clock, it does not include the time in which other programs run.
#[must_use]
pub fn thread_time() -> f64 {
    // SAFETY: the function has no requirements.
    unsafe { reference_thread_time() }
}

/// A decoder of FFmpeg for a file in memory, which uses one thread.
#[derive(Debug)]
pub struct Decoder<'a> {
    reference: NonNull<RawReference>,
    channel_count: usize,
    sample_rate: u32,
    file: PhantomData<&'a [u8]>,
}

impl<'a> Decoder<'a> {
    /// Opens `file`, or returns `None` if FFmpeg cannot.
    #[must_use]
    pub fn new(file: &'a [u8]) -> Option<Self> {
        let (mut channel_count, mut sample_rate) = (0, 0);
        // SAFETY: the lifetime of the decoder ensures that it does not outlive the bytes.
        let reference = unsafe {
            reference_open(
                file.as_ptr(),
                file.len(),
                &mut channel_count,
                &mut sample_rate,
            )
        };
        Some(Self {
            reference: NonNull::new(reference)?,
            channel_count: usize::try_from(channel_count).ok()?,
            sample_rate: u32::try_from(sample_rate).ok()?,
            file: PhantomData,
        })
    }

    #[must_use]
    pub fn channel_count(&self) -> usize {
        self.channel_count
    }

    #[must_use]
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Returns the name of the codec, such as `mp3float`.
    #[must_use]
    pub fn codec_name(&self) -> String {
        // SAFETY: the name is a constant string.
        let name = unsafe { CStr::from_ptr(reference_codec_name(self.reference.as_ptr())) };
        name.to_string_lossy().into_owned()
    }

    /// Decodes the file without copying the samples, and returns the number of frames.
    pub fn count_frames(self) -> usize {
        let mut errors = 0;
        // SAFETY: without a function, the context is not used.
        let frames =
            unsafe { reference_decode(self.reference.as_ptr(), None, null_mut(), &mut errors) };
        frames as usize
    }

    /// Returns the interleaved samples of the file and the number of errors.
    #[must_use]
    pub fn samples(self) -> (Vec<f64>, usize) {
        extern "C" fn append(context: *mut c_void, samples: *const f64, len: usize) {
            // SAFETY: `context` is the vector below, and there are `len` samples.
            let (all, samples) = unsafe {
                (
                    &mut *context.cast::<Vec<f64>>(),
                    std::slice::from_raw_parts(samples, len),
                )
            };
            all.extend_from_slice(samples);
        }
        let mut samples = Vec::new();
        let mut errors = 0;
        let context: *mut Vec<f64> = &mut samples;
        // SAFETY: `append` expects this type, and nothing else uses the vector during the call.
        unsafe {
            reference_decode(
                self.reference.as_ptr(),
                Some(append),
                context.cast(),
                &mut errors,
            );
        }
        (samples, errors as usize)
    }
}

impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        // SAFETY: nothing uses the pointer after this.
        unsafe { reference_close(self.reference.as_ptr()) };
    }
}
