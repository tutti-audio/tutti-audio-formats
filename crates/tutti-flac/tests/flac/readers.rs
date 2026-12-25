//! Tests of readers that fail, and of what is read.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use tutti_buffers::{ChannelCount, ChannelMap, InterleavedMut};
use tutti_flac::{DecodeError, Decoder, encode};
use tutti_units::Frame;

use crate::decode_blocks::decode_block;
use crate::parts::{FIRST, OTHERS, Part, fixed_file};
use crate::several_decoders::test_file;
use crate::{interleave, spec, test_audio};

/// A reader that fails once it reaches a position.
struct FailingReader<'a> {
    file: Cursor<Vec<u8>>,
    limit: &'a Cell<u64>,
}

impl Read for FailingReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.file.position() >= self.limit.get() {
            return Err(io::Error::other("reading failed"));
        }
        let len = buf.len().min(1000);
        self.file.read(&mut buf[..len])
    }
}

impl Seek for FailingReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

/// After an error of the reader, decoding continues where it stopped.
#[test]
fn reader_error() {
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 100_000);
    let expected = interleave(&audio);
    let limit = Cell::new(60_000);
    let mut decoder = Decoder::new(FailingReader {
        file: Cursor::new(encode(&audio).unwrap()),
        limit: &limit,
    })
    .unwrap();
    let mut samples = vec![0; expected.len()];
    let block = InterleavedMut::new(&mut samples, ChannelCount::STEREO).unwrap();
    assert!(matches!(decoder.decode(block), Err(DecodeError::Io(_))));
    let position = decoder.position().get() as usize * 2;
    assert!(position > 0);
    assert!(samples[..position] == expected[..position]);
    limit.set(u64::MAX);
    assert!(decode_block::<i16>(&mut decoder, 100_000).unwrap() == expected[position..]);
}

/// After an error while finding the next part, the decoder is at the same position.
#[test]
fn reader_error_in_next_part() {
    let parts = [FIRST, OTHERS[0]].map(|part| Part {
        block_sizes: &[2000; 40],
        ..part
    });
    let limit = Cell::new(u64::MAX);
    let mut decoder = Decoder::new(FailingReader {
        file: Cursor::new(fixed_file(&parts)),
        limit: &limit,
    })
    .unwrap();
    decoder.seek(Frame::new(3000)).unwrap();
    let mut block = decode_block::<i8>(&mut decoder, 10).unwrap();
    for error_position in [0, 40_000, 70_000] {
        limit.set(error_position);
        assert!(matches!(decoder.next_part(), Err(DecodeError::Io(_))));
        limit.set(u64::MAX);
        assert_eq!(decoder.spec().channels, ChannelMap::MONO);
        block.extend(decode_block::<i8>(&mut decoder, 10).unwrap());
    }
    let expected: Vec<i8> = parts[0].expected()[3000..3040]
        .iter()
        .map(|sample| (sample >> 24) as i8)
        .collect();
    assert_eq!(block, expected);
    assert!(decoder.next_part().unwrap());
    assert_eq!(decoder.position(), Frame::ZERO);
    assert_eq!(decoder.spec().channels, ChannelMap::STEREO);
}

/// After an error while seeking, decoding seeks again.
#[test]
fn reader_error_while_seeking() {
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 100_000);
    let expected = interleave(&audio);
    let limit = Cell::new(u64::MAX);
    let mut decoder = Decoder::new(FailingReader {
        file: Cursor::new(encode(&audio).unwrap()),
        limit: &limit,
    })
    .unwrap();
    for (from, to) in [(50_000, 0), (0, 50_000), (99_000, 20_000), (20_000, 20_001)] {
        for limit_while_seeking in [0, 30_000, 150_000] {
            decoder.seek(Frame::new(from)).unwrap();
            decode_block::<i16>(&mut decoder, 10).unwrap();
            limit.set(limit_while_seeking);
            // The position can also be in the buffer, or before the limit.
            let _ = decoder.seek(Frame::new(to));
            let _ = decode_block::<i16>(&mut decoder, 1000);
            limit.set(u64::MAX);
            let position = decoder.position().get() as usize * 2;
            let block = decode_block::<i16>(&mut decoder, 100).unwrap();
            assert!(
                block == expected[position..position + 200],
                "{from} to {to}"
            );
        }
    }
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

/// Data after the last frame is only searched for audio once.
#[test]
fn reads_at_the_end() {
    let file = [fixed_file(&[FIRST]), vec![0; 200_000]].concat();
    let read_len = Cell::new(0);
    let mut decoder = Decoder::new(CountingReader {
        file: Cursor::new(&file[..]),
        read_len: &read_len,
    })
    .unwrap();
    assert_eq!(decode_block::<i8>(&mut decoder, 100).unwrap().len(), 32);
    assert!(read_len.get() >= 200_000);
    read_len.set(0);
    for _ in 0..10 {
        assert!(decode_block::<i8>(&mut decoder, 100).unwrap().is_empty());
    }
    assert_eq!(read_len.get(), 0);
}
