//! Tests of the decoder.

mod comments;
mod decode_files;
mod decode_packets;
mod encode;
mod encode_blocks;
mod invalid_files;
mod ogg;
mod parts;
mod pictures;
#[cfg(feature = "std")]
mod readers;
mod several_decoders;

#[cfg(feature = "std")]
use std::io::{Read, Seek};

use lewton::inside_ogg::OggStreamReader;
use tutti_buffers::InterleavedMut;
use tutti_units::Frame;
use tutti_vorbis::{DecodeError, Decoder, SliceReader};

const MONO: &[u8] = include_bytes!("../data/mono.ogg");
const STEREO: &[u8] = include_bytes!("../data/stereo.ogg");
/// Encoded by libvorbis through FFmpeg 8, with a title, an artist and another field.
const COMMENTS: &[u8] = include_bytes!("../data/comments.ogg");
const SURROUND: &[u8] = include_bytes!("../data/surround.ogg");

/// Decodes a file, and returns the interleaved samples and the error at the end.
fn decode_with(
    #[cfg(feature = "std")] decoder: &mut Decoder<impl Read + Seek>,
    #[cfg(not(feature = "std"))] decoder: &mut Decoder<SliceReader<'_>>,
    frames_per_block: usize,
) -> (Vec<f32>, Option<DecodeError>) {
    let channel_count = decoder.spec().channels.channels();
    let mut samples = Vec::new();
    loop {
        let start = decoder.position().get();
        let mut block = vec![0.0; frames_per_block * channel_count.count()];
        let result = decoder.decode(InterleavedMut::new(&mut block, channel_count).unwrap());
        let frames = (decoder.position().get() - start) as usize;
        samples.extend(&block[..frames * channel_count.count()]);
        match result {
            Ok(count) if count.get() == 0 => return (samples, None),
            Ok(count) => assert_eq!(count.get(), frames),
            Err(error) => return (samples, Some(error)),
        }
    }
}

fn decode(file: &[u8]) -> Vec<f32> {
    let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
    let (samples, error) = decode_with(&mut decoder, 1000);
    assert!(error.is_none(), "{error:?}");
    let frames = samples.len() / decoder.spec().channels.channels().count();
    assert_eq!(decoder.frames(), Some(Frame::new(frames as u64)));
    samples
}

/// Decodes a file with another implementation.
fn decode_with_lewton(file: &[u8]) -> Vec<f32> {
    let mut reader = OggStreamReader::new(std::io::Cursor::new(file)).unwrap();
    let mut samples = Vec::new();
    while let Some(channels) = reader.read_dec_packet_generic::<Vec<Vec<f32>>>().unwrap() {
        for frame in 0..channels[0].len() {
            samples.extend(channels.iter().map(|channel| channel[frame]));
        }
    }
    samples
}

/// Checks that two implementations return the same samples, except for rounding.
///
/// `lewton` removes a different number of samples in the last packet.
#[track_caller]
fn assert_similar(samples: &[f32], expected: &[f32]) {
    assert!(samples.len().abs_diff(expected.len()) < 2048);
    assert!(!samples.is_empty());
    let peak = expected
        .iter()
        .fold(1f32, |peak, sample| peak.max(sample.abs()));
    for (index, (sample, expected)) in samples.iter().zip(expected).enumerate() {
        assert!(
            (sample - expected).abs() <= 1e-5 * peak,
            "sample {index}: {sample}, {expected}"
        );
    }
}

/// Checks that decoding from any position returns the same samples as decoding the whole file.
#[track_caller]
fn assert_seeking_is_exact(file: &[u8], positions: impl IntoIterator<Item = u64>) {
    let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
    let channel_count = decoder.spec().channels.channels();
    let (samples, _) = decode_with(&mut decoder, 4096);
    for position in positions {
        decoder.seek(Frame::new(position)).unwrap();
        assert_eq!(decoder.position(), Frame::new(position));
        let mut block = vec![0.0; 100 * channel_count.count()];
        let frames = decoder
            .decode(InterleavedMut::new(&mut block, channel_count).unwrap())
            .unwrap();
        let start = (position as usize * channel_count.count()).min(samples.len());
        let end = (start + block.len()).min(samples.len());
        assert_eq!(frames.get() * channel_count.count(), end - start);
        assert_eq!(block[..end - start], samples[start..end], "{position}");
    }
}
