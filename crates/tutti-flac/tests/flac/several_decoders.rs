//! Tests of decoding a file with several decoders.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::thread;

use tutti_buffers::{ChannelCount, ChannelMap, InterleavedMut};
use tutti_flac::{DecodeError, Decoder};
use tutti_units::Frame;

use crate::{interleave, spec, test_audio};

/// Returns a file and its interleaved samples.
fn test_file() -> (Vec<u8>, Vec<i16>) {
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 50_000);
    (tutti_flac::encode(&audio).unwrap(), interleave(&audio))
}

/// Decodes the whole file in one block.
fn decode_all(decoder: &mut Decoder<impl Read + Seek>) -> (Vec<i16>, Option<DecodeError>) {
    let mut samples = vec![0; 100_000];
    let result = decoder.decode(InterleavedMut::new(&mut samples, ChannelCount::STEREO).unwrap());
    samples.truncate(decoder.position().get() as usize * 2);
    (samples, result.err())
}

/// Counts the bytes that are read.
struct CountingReader<'a> {
    file: Cursor<&'a [u8]>,
    read_len: &'a Cell<usize>,
}

impl Read for CountingReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let len = self.file.read(bytes)?;
        self.read_len.set(self.read_len.get() + len);
        Ok(len)
    }
}

impl Seek for CountingReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

#[test]
fn decoder_is_send_and_sync() {
    fn assert_send_and_sync<T: Send + Sync + 'static>() {}
    assert_send_and_sync::<Decoder<File>>();
    assert_send_and_sync::<Decoder<Cursor<Vec<u8>>>>();
    assert_send_and_sync::<DecodeError>();
}

#[test]
fn several_threads() {
    let (file, expected) = test_file();
    let file = &file[..];
    let decoder = Decoder::new(Cursor::new(file)).unwrap();
    let channel_count = decoder.spec().channels.channels();
    let frames = expected.len() / channel_count.count();
    for thread_count in [2, 3, 8] {
        let mut samples = vec![0i16; expected.len()];
        let part_len = frames.div_ceil(thread_count);
        thread::scope(|scope| {
            let parts = samples.chunks_mut(part_len * channel_count.count());
            for (index, part) in parts.enumerate() {
                let decoder = &decoder;
                scope.spawn(move || {
                    let mut decoder = decoder.with_reader(Cursor::new(file)).unwrap();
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
    let (file, expected) = test_file();
    let file = &file[..];
    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    decoder.seek(Frame::new(5000)).unwrap();
    let mut other = decoder.with_reader(Cursor::new(file.to_vec())).unwrap();
    assert_eq!(other.position(), Frame::ZERO);
    assert_eq!(other.spec(), decoder.spec());
    assert_eq!(other.frames(), decoder.frames());
    let (samples, error) = decode_all(&mut other);
    assert!(error.is_none(), "{error:?}");
    assert!(samples == expected);
    assert_eq!(decoder.position(), Frame::new(5000));
}

#[test]
fn file_is_not_read_again() {
    let (file, _) = test_file();
    let file = &file[..];
    let decoder = Decoder::new(Cursor::new(file)).unwrap();
    let read_len = Cell::new(0);
    let reader = CountingReader {
        file: Cursor::new(file),
        read_len: &read_len,
    };
    decoder.with_reader(reader).unwrap();
    assert_eq!(read_len.get(), 0);
}

/// The errors of a file are also shared.
#[test]
fn incomplete_file() {
    let (file, expected) = test_file();
    let file = &file[..];
    let file = &file[..file.len() * 2 / 3];
    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    let mut other = decoder.with_reader(Cursor::new(file)).unwrap();
    let (samples, error) = decode_all(&mut decoder);
    let (other_samples, other_error) = decode_all(&mut other);
    assert!(!samples.is_empty() && samples.len() < expected.len());
    assert!(samples == expected[..samples.len()]);
    assert!(other_samples == samples);
    assert_eq!(other_error.unwrap().to_string(), error.unwrap().to_string());
}

#[test]
fn file_with_different_size() {
    let (file, _) = test_file();
    let file = &file[..];
    let decoder = Decoder::new(Cursor::new(file)).unwrap();
    for other in [&file[..file.len() - 1], &[file, &[0]].concat(), &[]] {
        let error = decoder.with_reader(Cursor::new(other)).unwrap_err();
        assert!(matches!(error, DecodeError::DifferentFile));
    }
}
