//! Tests of readers that fail, and of what is read.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use tutti_buffers::InterleavedMut;
use tutti_units::Frame;
use tutti_vorbis::{DecodeError, Decoder};

use crate::ogg::{Options, Stream};
use crate::{MONO, STEREO, decode, decode_with};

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

/// After an error of the reader, the next part can be opened with another call.
#[test]
fn reader_error_in_next_part() {
    let mut second = Stream::from_file(STEREO);
    second.repeat(20);
    let second = second.to_file(Options::default());
    let expected = decode(&second);
    let limit = Cell::new(u64::MAX);
    let mut decoder = Decoder::new(FailingReader {
        file: Cursor::new([MONO, &second].concat()),
        limit: &limit,
    })
    .unwrap();
    decoder.seek(Frame::new(3000)).unwrap();
    // The errors are at the first page, in the headers and in the audio.
    for error_position in [0, MONO.len() as u64 + 1000, 150_000] {
        limit.set(error_position);
        assert!(matches!(decoder.next_part(), Err(DecodeError::Io(_))));
        assert_eq!(decoder.position(), Frame::new(3000));
    }
    limit.set(u64::MAX);
    let mut block = [0.0; 10];
    decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
    assert!(block == decode(MONO)[3000..3010]);
    assert!(decoder.next_part().unwrap());
    assert!(decode_with(&mut decoder, 10_000).0 == expected);
}

/// After an error of the reader, decoding and seeking continue.
#[test]
fn reader_error() {
    let mut stream = Stream::from_file(STEREO);
    stream.repeat(20);
    let file = stream.to_file(Options::default());
    let expected = decode(&file);
    let limit = Cell::new(u64::MAX);
    let mut decoder = Decoder::new(FailingReader {
        file: Cursor::new(file),
        limit: &limit,
    })
    .unwrap();
    limit.set(150_000);
    let (mut samples, error) = decode_with(&mut decoder, 10_000);
    assert!(matches!(error, Some(DecodeError::Io(_))));
    assert!(!samples.is_empty());
    limit.set(u64::MAX);
    let (rest, error) = decode_with(&mut decoder, 10_000);
    assert!(error.is_none());
    samples.extend(rest);
    assert!(samples == expected);

    for (from, to) in [(400_000, 0), (0, 400_000), (700_000, 100_000)] {
        for limit_while_seeking in [0, 40_000, 200_000] {
            decoder.seek(Frame::new(from)).unwrap();
            let mut block = [0.0; 200];
            let stereo = decoder.spec().channels.channels();
            let block = &mut block;
            let mut decode = |decoder: &mut Decoder<_>| {
                let result = decoder.decode(InterleavedMut::new(block, stereo).unwrap());
                result.map(|_| block.to_vec())
            };
            decode(&mut decoder).unwrap();
            limit.set(limit_while_seeking);
            let _ = decoder.seek(Frame::new(to));
            let _ = decode(&mut decoder);
            limit.set(u64::MAX);
            let position = decoder.position().get() as usize * 2;
            let samples = decode(&mut decoder).unwrap();
            assert!(
                samples == expected[position..position + 200],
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
    let file = STEREO;
    let decoder = Decoder::new(Cursor::new(file)).unwrap();
    let read_len = Cell::new(0);
    let reader = CountingReader {
        file: Cursor::new(file),
        read_len: &read_len,
    };
    decoder.with_reader(reader).unwrap();
    assert_eq!(read_len.get(), 0);
}
