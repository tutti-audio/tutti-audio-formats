//! Tests of the public API.

mod decode_files;
mod decode_frames;
mod encode;
mod encode_blocks;
mod frame;
mod id3;
mod id3_encode;
mod invalid_files;
mod layers;
mod long_codes;
mod parts;
#[cfg(feature = "std")]
mod readers;
mod several_decoders;

#[cfg(feature = "std")]
use std::io::{Read, Seek};

use tutti_buffers::InterleavedMut;
use tutti_mp3::{DecodeError, Decoder, SliceReader};
use tutti_units::Frame;

/// Files that LAME created: 44.1 kHz with checksums, 22.05 kHz with a variable bit rate, 8 kHz, and
/// 32 kHz with a bit rate that the headers do not state.
const STEREO: &[u8] = include_bytes!("../data/stereo.mp3");
const VARIABLE_RATE: &[u8] = include_bytes!("../data/variable_rate.mp3");
const LOW_RATE: &[u8] = include_bytes!("../data/low_rate.mp3");
const FREE_FORMAT: &[u8] = include_bytes!("../data/free_format.mp3");

/// Decodes a file, and returns the interleaved samples.
#[track_caller]
fn decode(file: &[u8]) -> Vec<f32> {
    let (samples, error) = decode_with(&mut Decoder::new(SliceReader::new(file)).unwrap(), 1000);
    assert!(error.is_none(), "{error:?}");
    samples
}

/// Decodes blocks of `block_len` frames until the end or an error, and returns the interleaved
/// samples before it.
fn decode_with(
    #[cfg(feature = "std")] decoder: &mut Decoder<impl Read + Seek>,
    #[cfg(not(feature = "std"))] decoder: &mut Decoder<SliceReader<'_>>,
    block_len: usize,
) -> (Vec<f32>, Option<DecodeError>) {
    let channels = decoder.spec().channels.channels();
    let mut samples = Vec::new();
    loop {
        let start = decoder.position().get();
        let mut block = vec![0.0; block_len * channels.count()];
        let result = decoder.decode(InterleavedMut::new(&mut block, channels).unwrap());
        let len = (decoder.position().get() - start) as usize;
        samples.extend_from_slice(&block[..len * channels.count()]);
        match result {
            Ok(frames) if frames.get() == 0 => return (samples, None),
            Ok(frames) => assert_eq!(frames.get(), len),
            Err(error) => return (samples, Some(error)),
        }
    }
}

/// Asserts that the largest difference is at most `tolerance` of the largest sample.
#[track_caller]
fn assert_similar(samples: &[f32], expected: &[f32], tolerance: f32) {
    assert_eq!(samples.len(), expected.len());
    let peak = expected
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    let difference = samples
        .iter()
        .zip(expected)
        .fold(0.0_f32, |largest, (sample, expected)| {
            largest.max((sample - expected).abs())
        });
    assert!(
        difference <= peak * tolerance,
        "{difference}, with a peak of {peak}"
    );
}

/// Asserts that decoding from each position returns the same samples as decoding the whole file.
#[track_caller]
fn assert_seeking_is_exact(file: &[u8], positions: impl IntoIterator<Item = u64>) {
    let expected = decode(file);
    let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
    let channels = decoder.spec().channels.channels();
    for position in positions {
        decoder.seek(Frame::new(position)).unwrap();
        let mut block = vec![0.0; 1500 * channels.count()];
        let frames = decoder.decode(InterleavedMut::new(&mut block, channels).unwrap());
        let len = frames.unwrap().get() * channels.count();
        let start = (position as usize).saturating_mul(channels.count());
        let start = expected.len().min(start);
        let end = expected.len().min(start + block.len());
        assert!(block[..len] == expected[start..end], "{position}");
        assert_eq!(
            decoder.position().get(),
            position + (len / channels.count()) as u64
        );
    }
}
