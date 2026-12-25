//! Integration tests for `tutti-flac`.

mod application_blocks;
mod channel_layout;
mod checksum;
mod cue_sheets;
mod decode_blocks;
mod decode_encoded;
mod decode_frames;
mod encoded_header;
mod encoder_options;
mod encoding;
mod limits;
mod metadata;
mod ogg;
mod parts;
#[cfg(feature = "std")]
mod readers;
mod round_trip;
#[cfg(feature = "std")]
mod several_decoders;
#[cfg(feature = "std")]
mod writer;

use tutti_buffers::{AudioBuf, Sample};

use encoding::{decode, discrete, spec, test_audio, test_samples};

fn interleave<S: Sample>(audio: &AudioBuf<S>) -> Vec<S> {
    let mut samples = vec![S::SILENCE; audio.frames().get() * audio.channels().count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    samples
}
