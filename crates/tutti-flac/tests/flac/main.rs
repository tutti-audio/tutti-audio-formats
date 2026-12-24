//! Integration tests for `tutti-flac`.

mod application_blocks;
#[cfg(feature = "std")]
mod channel_layout;
mod decode_blocks;
#[cfg(feature = "std")]
mod decode_encoded;
mod decode_frames;
#[cfg(feature = "std")]
mod encoded_header;
#[cfg(feature = "std")]
mod encoder_options;
#[cfg(feature = "std")]
mod encoding;
#[cfg(feature = "std")]
mod limits;
mod metadata;
mod ogg;
mod parts;
#[cfg(feature = "std")]
mod readers;
#[cfg(feature = "std")]
mod round_trip;
#[cfg(feature = "std")]
mod several_decoders;
#[cfg(feature = "std")]
mod writer;

use tutti_buffers::{AudioBuf, Sample};

#[cfg(feature = "std")]
use encoding::{decode, discrete, spec, test_audio, test_samples};

fn interleave<S: Sample>(audio: &AudioBuf<S>) -> Vec<S> {
    let mut samples = vec![S::SILENCE; audio.frames().get() * audio.channels().count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    samples
}
