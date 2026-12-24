//! Tests of decoding a file with several decoders.

use std::thread;

use tutti_buffers::InterleavedMut;
use tutti_units::Frame;
use tutti_vorbis::{DecodeError, Decoder, SliceReader};

use crate::{STEREO, decode, decode_with};

#[test]
fn decoder_is_send_and_sync() {
    fn assert_send_and_sync<T: Send + Sync + 'static>() {}
    assert_send_and_sync::<Decoder<SliceReader<'static>>>();
    #[cfg(feature = "std")]
    assert_send_and_sync::<Decoder<std::fs::File>>();
    assert_send_and_sync::<DecodeError>();
}

#[test]
fn several_threads() {
    let file = STEREO;
    let expected = decode(file);
    let decoder = Decoder::new(SliceReader::new(file)).unwrap();
    let channel_count = decoder.spec().channels.channels();
    let frames = expected.len() / channel_count.count();
    for thread_count in [2, 3, 8] {
        let mut samples = vec![0.0f32; expected.len()];
        let part_len = frames.div_ceil(thread_count);
        thread::scope(|scope| {
            let parts = samples.chunks_mut(part_len * channel_count.count());
            for (index, part) in parts.enumerate() {
                let decoder = &decoder;
                scope.spawn(move || {
                    let mut decoder = decoder.with_reader(SliceReader::new(file)).unwrap();
                    let start = Frame::new((index * part_len) as u64);
                    decoder.seek(start).unwrap();
                    let len = part.len() / channel_count.count();
                    let block = InterleavedMut::new(part, channel_count).unwrap();
                    assert_eq!(decoder.decode(block).unwrap().get(), len);
                });
            }
        });
        assert!(samples == expected);
    }
}

/// The position of a decoder does not affect the others.
#[test]
fn starts_at_first_frame() {
    let file = STEREO;
    let expected = decode(file);
    let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
    decoder.seek(Frame::new(5000)).unwrap();
    let copy = file.to_vec();
    let mut other = decoder.with_reader(SliceReader::new(&copy)).unwrap();
    assert_eq!(other.position(), Frame::ZERO);
    assert_eq!(other.spec(), decoder.spec());
    assert_eq!(other.frames(), decoder.frames());
    let (samples, error) = decode_with(&mut other, 1000);
    assert!(error.is_none(), "{error:?}");
    assert!(samples == expected);
    assert_eq!(decoder.position(), Frame::new(5000));
}

/// The errors of a file are also shared.
#[test]
fn incomplete_file() {
    let file = STEREO;
    let expected = decode(file);
    // The last page is missing.
    let file = &file[..file.len() - 1];
    let mut decoder = Decoder::new(SliceReader::new(file)).unwrap();
    let mut other = decoder.with_reader(SliceReader::new(file)).unwrap();
    let (samples, error) = decode_with(&mut decoder, 1000);
    let (other_samples, other_error) = decode_with(&mut other, 1000);
    assert!(!samples.is_empty() && samples.len() < expected.len());
    assert!(samples == expected[..samples.len()]);
    assert!(other_samples == samples);
    assert_eq!(other_error.unwrap().to_string(), error.unwrap().to_string());
}

#[test]
fn file_with_different_size() {
    let file = STEREO;
    let decoder = Decoder::new(SliceReader::new(file)).unwrap();
    for other in [&file[..file.len() - 1], &[file, &[0]].concat(), &[]] {
        let error = decoder.with_reader(SliceReader::new(other)).unwrap_err();
        assert!(matches!(error, DecodeError::DifferentFile));
    }
}
