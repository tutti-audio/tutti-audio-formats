//! Tests of readers that fail, and of what is read.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use tutti_buffers::InterleavedMut;
use tutti_mp3::{DecodeError, Decoder};
use tutti_units::Frame;

use crate::frame::Format;
use crate::{STEREO, decode, decode_with};

/// A reader that returns few bytes at a time, and errors when `errors_in` reaches zero.
struct TestReader<'a> {
    file: Cursor<&'a [u8]>,
    errors_in: &'a Cell<usize>,
}

impl TestReader<'_> {
    fn count(&self) -> io::Result<()> {
        let count = self.errors_in.get();
        self.errors_in.set(count.wrapping_sub(1));
        if count == 0 {
            return Err(io::Error::other("a test error"));
        }
        Ok(())
    }
}

impl Read for TestReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.count()?;
        let len = bytes.len().min(701);
        self.file.read(&mut bytes[..len])
    }
}

impl Seek for TestReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.count()?;
        self.file.seek(position)
    }
}

/// After an error while a tag is read, the tag and the samples can still be read.
#[test]
fn reader_errors_in_tags() {
    // The tags are far from the frames that are decoded, so that they are not in memory.
    let audio = Format {
        bit_rate: 14,
        ..Format::DEFAULT
    }
    .random_file(100);
    let mut last_tag = [0; 128];
    last_tag[..3].copy_from_slice(b"TAG");
    let first_tag = b"ID3\x03\0\0\0\0\0\x0CTIT2\0\0\0\x02\0\0\0a";
    let file = [&first_tag[..], &audio, &last_tag].concat();
    let errors_in = Cell::new(usize::MAX);
    let reader = TestReader {
        file: Cursor::new(&file),
        errors_in: &errors_in,
    };
    let mut decoder = Decoder::new(reader).unwrap();
    let position = Frame::new(50_000);
    decoder.seek(position).unwrap();
    // Reading a tag needs a seek and at least one read.
    for count in [0, 1] {
        errors_in.set(count);
        assert!(matches!(decoder.id3v2_tag(), Err(DecodeError::Io(_))));
        errors_in.set(count);
        assert!(matches!(decoder.id3v1_tag(), Err(DecodeError::Io(_))));
        errors_in.set(usize::MAX);
        assert_eq!(decoder.position(), position);
    }
    let tag = decoder.id3v2_tag().unwrap().unwrap();
    assert_eq!(tag.text(*b"TIT2"), Some("a"));
    assert!(decoder.id3v1_tag().unwrap().is_some());
    let (samples, error) = decode_with(&mut decoder, 500);
    assert!(error.is_none());
    let expected = decode(&file);
    let start = expected.len() - samples.len();
    assert_eq!(
        start as u64,
        position.get() * u64::from(u16::from(decoder.spec().channels.channels()))
    );
    assert!(samples == expected[start..]);
}

/// After an error of the reader, decoding continues with the same samples.
#[test]
fn reader_errors() {
    // The file is larger than the data that is read at a time.
    let file = Format {
        bit_rate: 14,
        ..Format::DEFAULT
    }
    .random_file(100);
    let expected = decode(&file);
    let mut error_count = 0;
    for errors_in in (0..700).step_by(23) {
        let count = Cell::new(errors_in);
        let reader = TestReader {
            file: Cursor::new(&file),
            errors_in: &count,
        };
        let mut decoder = match Decoder::new(reader) {
            Ok(decoder) => decoder,
            Err(error) => {
                assert!(matches!(error, DecodeError::Io(_)));
                continue;
            }
        };
        let (mut samples, error) = decode_with(&mut decoder, 500);
        if let Some(error) = error {
            assert!(matches!(error, DecodeError::Io(_)));
            error_count += 1;
            let (rest, error) = decode_with(&mut decoder, 500);
            assert!(error.is_none());
            samples.extend(rest);
        }
        assert!(samples == expected);
    }
    assert!(error_count > 5, "{error_count}");
}

/// After an error of the reader when seeking, decoding starts at the new position.
#[test]
fn reader_errors_when_seeking() {
    let file = Format {
        bit_rate: 14,
        ..Format::DEFAULT
    }
    .random_file(100);
    let expected = decode(&file);
    let count = Cell::new(usize::MAX);
    let reader = TestReader {
        file: Cursor::new(&file),
        errors_in: &count,
    };
    let mut decoder = Decoder::new(reader).unwrap();
    let mut error_count = 0;
    for errors_in in 0..12 {
        for position in [100_000, 30_000] {
            count.set(errors_in);
            error_count += usize::from(decoder.seek(Frame::new(position)).is_err());
            count.set(usize::MAX);
            assert_eq!(decoder.position(), Frame::new(position));
            let mut block = vec![0.0; 2 * 2000];
            decoder
                .decode(
                    InterleavedMut::new(&mut block, decoder.spec().channels.channels()).unwrap(),
                )
                .unwrap();
            assert!(block == expected[position as usize * 2..][..4000]);
        }
    }
    assert!(error_count > 1, "{error_count}");
}

/// A file can become smaller after its size was read.
struct ShortReader<'a>(Cursor<&'a [u8]>);

impl Read for ShortReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}

impl Seek for ShortReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        match position {
            SeekFrom::End(_) => Ok(STEREO.len() as u64),
            position => self.0.seek(position),
        }
    }
}

#[test]
fn reader_with_wrong_size() {
    let expected = decode(STEREO);
    for len in (0..STEREO.len() - 1).step_by(103) {
        let reader = ShortReader(Cursor::new(&STEREO[..len]));
        let Ok(mut decoder) = Decoder::new(reader) else {
            assert!(len < 500);
            continue;
        };
        assert_eq!(decoder.frames(), None);
        let (samples, error) = decode_with(&mut decoder, 500);
        assert!(matches!(error, Some(DecodeError::UnexpectedEnd { .. })));
        let len = samples.len().min(expected.len());
        assert!(samples[..len] == expected[..len]);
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
