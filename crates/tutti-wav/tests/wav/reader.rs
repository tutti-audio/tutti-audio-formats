//! Tests of reading files in blocks.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::thread;

use tutti_buffers::{ChannelCount, ChannelMap, I24, InterleavedMut, Sample, SampleFormat};
use tutti_units::{Frame, Samples};
use tutti_wav::{DecodeError, Encoder, HeaderError, ReadError, Reader, WavSample, encode};

use crate::{discrete, spec, test_audio, test_samples};

use crate::parse_header::{format_chunk, wav_file};

/// The size of the header of a mono or stereo file with 16 bits.
const HEADER_LEN: usize = 44;

/// A file that counts the bytes that are read, and fails at a position.
struct TestFile<'a> {
    file: Cursor<&'a [u8]>,
    read_len: &'a Cell<usize>,
    fails_at: &'a Cell<u64>,
}

impl Read for TestFile<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let available = self.fails_at.get().saturating_sub(self.file.position());
        if available == 0 {
            return Err(io::Error::other("reading failed"));
        }
        // A reader can return fewer bytes than wanted.
        let len = buffer.len().min(available as usize).min(1001);
        let len = self.file.read(&mut buffer[..len])?;
        self.read_len.set(self.read_len.get() + len);
        Ok(len)
    }
}

impl Seek for TestFile<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

/// Decodes a block, whose samples are silent where nothing was decoded.
fn decode_block<S: WavSample>(
    reader: &mut Reader<impl Read + Seek>,
    frames: usize,
) -> (Vec<S>, Result<Samples, ReadError>) {
    let channel_count = reader.spec().channels.channels();
    let mut samples = vec![S::SILENCE; frames * channel_count.count()];
    let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
    let result = reader.decode(block);
    (samples, result)
}

fn check_blocks<S: WavSample>(channels: ChannelMap) {
    let channel_count = channels.channels();
    let frames = 30_000;
    let expected = test_samples::<S>(channel_count, frames);
    let file = encode(&test_audio::<S>(spec(channels), frames)).unwrap();
    let mut reader = Reader::new(Cursor::new(&file)).unwrap();
    assert_eq!(reader.spec(), spec(channels));
    assert_eq!(reader.sample_format(), S::FORMAT);
    assert_eq!(reader.frames(), Some(Frame::new(frames as u64)));
    assert_eq!(reader.position(), Frame::ZERO);

    let part = |start: usize, end: usize| {
        &expected[start * channel_count.count()..end * channel_count.count()]
    };
    let mut position = 0;
    for len in [1, 0, 7, 500, 20_000, 3, 9_489] {
        let (samples, result) = decode_block::<S>(&mut reader, len);
        assert_eq!(result.unwrap(), Samples::new(len));
        assert!(samples == part(position, position + len), "{position}");
        position += len;
        assert_eq!(reader.position(), Frame::new(position as u64));
    }
    assert_eq!(position, frames);
    // The end of the file, in order of the distance from the previous position.
    for start in [frames, 29_990, 29_995, 29_000, 5, 15_000, 14_999, 0] {
        reader.seek(Frame::new(start as u64)).unwrap();
        assert_eq!(reader.position(), Frame::new(start as u64));
        let len = (frames - start).min(11);
        let (samples, result) = decode_block::<S>(&mut reader, 11);
        assert_eq!(result.unwrap(), Samples::new(len));
        let (decoded, rest) = samples.split_at(len * channel_count.count());
        assert!(decoded == part(start, start + len), "{start}");
        assert!(rest.iter().all(|sample| *sample == S::SILENCE));
    }
}

#[test]
fn blocks_from_any_position() {
    check_blocks::<u8>(ChannelMap::MONO);
    check_blocks::<i16>(ChannelMap::STEREO);
    check_blocks::<I24>(discrete(5));
    check_blocks::<i32>(ChannelMap::MONO);
    check_blocks::<f32>(ChannelMap::STEREO);
    check_blocks::<f64>(discrete(3));
}

/// A frame that is larger than what is read at a time.
#[test]
fn large_frames() {
    let channel_count = ChannelCount::from(20_000);
    let expected = test_samples::<i16>(channel_count, 5);
    let file = encode(&test_audio::<i16>(spec(discrete(20_000)), 5)).unwrap();
    let mut reader = Reader::new(Cursor::new(file)).unwrap();
    let (samples, result) = decode_block::<i16>(&mut reader, 5);
    assert_eq!(result.unwrap(), Samples::new(5));
    assert!(samples == expected);
}

#[test]
fn position_after_the_end() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 10)).unwrap();
    let mut reader = Reader::new(Cursor::new(file)).unwrap();
    for position in [10, 11, u64::MAX] {
        reader.seek(Frame::new(position)).unwrap();
        assert_eq!(
            decode_block::<i16>(&mut reader, 5).1.unwrap(),
            Samples::ZERO
        );
        assert_eq!(reader.position(), Frame::new(position));
    }
}

#[test]
fn block_does_not_match() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 10)).unwrap();
    let mut reader = Reader::new(Cursor::new(file)).unwrap();
    let error = decode_block::<f32>(&mut reader, 1).1.unwrap_err();
    let expected = DecodeError::SampleFormatMismatch {
        expected: SampleFormat::F32,
        found: SampleFormat::I16,
    };
    assert!(matches!(error, ReadError::Decode(error) if error == expected));

    let mut samples = [9i16; 3];
    let error = reader
        .decode(InterleavedMut::mono(&mut samples))
        .unwrap_err();
    let expected = DecodeError::ChannelCountMismatch {
        expected: ChannelCount::STEREO,
        found: ChannelCount::MONO,
    };
    assert!(matches!(error, ReadError::Decode(error) if error == expected));
    assert_eq!(samples, [9; 3]);
    assert_eq!(reader.position(), Frame::ZERO);
}

/// All complete frames of a file that was cut off can be decoded.
#[test]
fn incomplete_file() {
    let expected = test_samples::<i16>(ChannelCount::STEREO, 20_000);
    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 20_000)).unwrap();
    let file = &file[..HEADER_LEN + 4 * 15_000 + 3];
    let mut reader = Reader::new(Cursor::new(file)).unwrap();
    assert_eq!(reader.frames(), None);
    assert_eq!(reader.header().frames(), Frame::new(20_000));
    let (samples, result) = decode_block::<i16>(&mut reader, 14_000);
    assert_eq!(result.unwrap(), Samples::new(14_000));
    assert!(samples == expected[..28_000]);

    let (samples, result) = decode_block::<i16>(&mut reader, 1_001);
    let is_end = |result| {
        matches!(result, Err(ReadError::UnexpectedEnd { expected, found })
            if expected == Frame::new(20_000) && found == Frame::new(15_000))
    };
    assert!(is_end(result));
    assert!(samples[..2_000] == expected[28_000..30_000]);
    assert_eq!(samples[2_000..], [0, 0]);
    assert_eq!(reader.position(), Frame::new(15_000));
    assert!(is_end(decode_block::<i16>(&mut reader, 1).1));
    reader.seek(Frame::new(16_000)).unwrap();
    assert!(is_end(decode_block::<i16>(&mut reader, 1).1));
    reader.seek(Frame::new(20_000)).unwrap();
    assert_eq!(
        decode_block::<i16>(&mut reader, 1).1.unwrap(),
        Samples::ZERO
    );
}

/// After an error of the file, decoding continues where it stopped.
#[test]
fn error_of_the_file() {
    let expected = test_samples::<I24>(ChannelCount::STEREO, 30_000);
    let file = encode(&test_audio::<I24>(spec(ChannelMap::STEREO), 30_000)).unwrap();
    let (read_len, fails_at) = (Cell::new(0), Cell::new(100_000));
    let mut reader = Reader::new(TestFile {
        file: Cursor::new(&file),
        read_len: &read_len,
        fails_at: &fails_at,
    })
    .unwrap();
    let (samples, result) = decode_block::<I24>(&mut reader, 30_000);
    assert!(matches!(result, Err(ReadError::Io(_))));
    let position = reader.position().get() as usize;
    assert_eq!(position, (100_000 - 68) / 6);
    assert!(samples[..position * 2] == expected[..position * 2]);
    assert!(
        samples[position * 2..]
            .iter()
            .all(|sample| *sample == <I24 as Sample>::SILENCE)
    );
    assert!(matches!(
        decode_block::<I24>(&mut reader, 1).1,
        Err(ReadError::Io(_))
    ));
    fails_at.set(u64::MAX);
    let (samples, result) = decode_block::<I24>(&mut reader, 30_000);
    assert_eq!(result.unwrap(), Samples::new(30_000 - position));
    assert!(samples[..(30_000 - position) * 2] == expected[position * 2..]);
}

/// Only the start of the file is read to parse the header, and nothing to create other readers.
#[test]
fn file_is_not_read_completely() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 500_000)).unwrap();
    let (read_len, fails_at) = (Cell::new(0), Cell::new(u64::MAX));
    let test_file = || TestFile {
        file: Cursor::new(&file),
        read_len: &read_len,
        fails_at: &fails_at,
    };
    let reader = Reader::new(test_file()).unwrap();
    assert!((HEADER_LEN..=1 << 16).contains(&read_len.get()));
    read_len.set(0);
    let mut other = reader.with_reader(test_file()).unwrap();
    assert_eq!(read_len.get(), 0);
    other.seek(Frame::new(400_000)).unwrap();
    // Short blocks do not read the same bytes again.
    for _ in 0..1000 {
        decode_block::<i16>(&mut other, 10).1.unwrap();
    }
    assert!((40_000..=40_000 + (1 << 16)).contains(&read_len.get()));
}

#[test]
fn several_readers() {
    fn assert_send_and_sync<T: Send + Sync + 'static>() {}
    assert_send_and_sync::<Reader<std::fs::File>>();

    let expected = test_samples::<i16>(ChannelCount::STEREO, 10_000);
    let file = &encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 10_000)).unwrap();
    let mut reader = Reader::new(Cursor::new(file)).unwrap();
    reader.seek(Frame::new(77)).unwrap();
    let reader = &reader;
    let parts: Vec<Vec<i16>> = thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|index| {
                scope.spawn(move || {
                    let mut reader = reader.with_reader(Cursor::new(file)).unwrap();
                    assert_eq!(reader.position(), Frame::ZERO);
                    reader.seek(Frame::new(index * 2_500)).unwrap();
                    decode_block::<i16>(&mut reader, 2_500).0
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    assert!(parts.concat() == expected);

    let other = Cursor::new(&file[..file.len() - 1]);
    let error = reader.with_reader(other).unwrap_err();
    assert!(matches!(error, ReadError::DifferentFile));
}

/// The file ends in a chunk before the samples, after more bytes than are read at first.
#[test]
fn incomplete_header() {
    let mut file = b"RIFF\0\0\x20\0WAVEJUNK\0\0\x10\0".to_vec();
    file.resize(100_000, 0);
    let error = Reader::new(Cursor::new(file)).unwrap_err();
    let needed = 20 + (1 << 20) + 8;
    assert!(matches!(
        error,
        ReadError::Decode(DecodeError::Header(HeaderError::Truncated { needed: found }))
            if found == needed
    ));
}

#[test]
fn invalid_header() {
    let error = |file: &[u8]| match Reader::new(Cursor::new(file)).unwrap_err() {
        ReadError::Decode(DecodeError::Header(error)) => error,
        error => panic!("{error}"),
    };
    assert_eq!(error(b""), HeaderError::Truncated { needed: 20 });
    assert_eq!(error(&[b'x'; 100_000]), HeaderError::NotWav);
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 1)).unwrap();
    let truncated = |error| matches!(error, HeaderError::Truncated { .. });
    assert!(truncated(error(&file[..HEADER_LEN - 10])));
}

#[test]
fn long_metadata_before_the_samples() {
    let metadata = vec![1; 200_000];
    let file = wav_file(&[
        (b"JUNK", &metadata),
        (b"fmt ", &format_chunk(1, 1, 2, 16)),
        (b"LIST", &metadata),
        (b"data", &[1, 0, 2, 0]),
        (b"LIST", &metadata),
    ]);
    let mut reader = Reader::new(Cursor::new(&file)).unwrap();
    assert_eq!(decode_block::<i16>(&mut reader, 3).0, [1, 2, 0]);
}

/// A file of 6 GB, whose samples are the number of the frame.
struct LargeFile {
    header: Vec<u8>,
    position: u64,
}

const LARGE_FILE_FRAMES: u64 = 1_500_000_000;

impl Read for LargeFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let header_len = self.header.len() as u64;
        let len = buffer
            .len()
            .min((header_len + LARGE_FILE_FRAMES * 4 - self.position) as usize);
        for byte in &mut buffer[..len] {
            *byte = match self.position.checked_sub(header_len) {
                None => self.header[self.position as usize],
                Some(offset) => ((offset / 4) as i32).to_le_bytes()[(offset % 4) as usize],
            };
            self.position += 1;
        }
        Ok(len)
    }
}

impl Seek for LargeFile {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let len = self.header.len() as u64 + LARGE_FILE_FRAMES * 4;
        self.position = match position {
            SeekFrom::Start(position) => position,
            SeekFrom::End(offset) => len.checked_add_signed(offset).unwrap(),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset).unwrap(),
        };
        Ok(self.position)
    }
}

#[test]
fn more_than_4_gib() {
    let frames = Frame::new(LARGE_FILE_FRAMES);
    let encoder = Encoder::<i32>::resume_rf64(spec(ChannelMap::MONO), frames).unwrap();
    let header = encoder.header().as_bytes().to_vec();
    let mut reader = Reader::new(LargeFile {
        header,
        position: 0,
    })
    .unwrap();
    assert_eq!(reader.frames(), Some(frames));
    for position in [0, 1_499_999_998, 3, 1_200_000_000] {
        reader.seek(Frame::new(position)).unwrap();
        let (samples, _) = decode_block::<i32>(&mut reader, 2);
        assert_eq!(samples, [position as i32, position as i32 + 1]);
    }
}

/// Every length of the blocks gives the same samples, although ADPCM is stored in larger blocks. Each
/// of those is only read once.
#[test]
fn compressed_files() {
    for file in [
        &include_bytes!("../data/a_law.wav")[..],
        include_bytes!("../data/mu_law.wav"),
        include_bytes!("../data/microsoft_adpcm.wav"),
        include_bytes!("../data/ima_adpcm.wav"),
    ] {
        let audio = tutti_wav::decode(file).unwrap().into_audio_buf::<i16>();
        let channel_count = audio.channels().count();
        let mut expected = vec![0; audio.frames().get() * channel_count];
        audio.as_planes().interleave_into(&mut expected).unwrap();
        for block_len in [1, 7, 249, 250, 1000, 3000] {
            let (read_len, fails_at) = (Cell::new(0), Cell::new(u64::MAX));
            let mut reader = Reader::new(TestFile {
                file: Cursor::new(file),
                read_len: &read_len,
                fails_at: &fails_at,
            })
            .unwrap();
            let mut samples = Vec::new();
            loop {
                let (block, frames) = decode_block::<i16>(&mut reader, block_len);
                let frames = frames.unwrap().get();
                samples.extend_from_slice(&block[..frames * channel_count]);
                if frames < block_len {
                    break;
                }
            }
            assert!(samples == expected, "blocks of {block_len} frames");
            // The header is read once more.
            assert!(read_len.get() <= 2 * file.len(), "{} bytes", read_len.get());

            for position in [300, 299, 500, 0, 498, 1951, 1700] {
                reader.seek(Frame::new(position)).unwrap();
                let (block, _) = decode_block::<i16>(&mut reader, 1);
                let start = position as usize * channel_count;
                assert_eq!(block, expected[start..start + channel_count]);
            }
        }
    }
}

/// The second block of ADPCM cannot be read, or is damaged. The frames before it are returned.
#[test]
fn errors_in_compressed_files() {
    let original = include_bytes!("../data/ima_adpcm.wav");
    let second_block = original.len() - 7 * 256;
    let mut damaged = original.to_vec();
    damaged[second_block + 2] = 89;
    let audio = tutti_wav::decode(original).unwrap().into_audio_buf::<i16>();
    for file in [&original[..], &damaged] {
        let (read_len, fails_at) = (Cell::new(0), Cell::new(u64::MAX));
        let mut reader = Reader::new(TestFile {
            file: Cursor::new(file),
            read_len: &read_len,
            fails_at: &fails_at,
        })
        .unwrap();
        let is_damaged = file == damaged;
        if !is_damaged {
            fails_at.set(second_block as u64 + 100);
        }
        // Leave the buffer of the reader.
        reader.seek(Frame::new(1800)).unwrap();
        reader.seek(Frame::ZERO).unwrap();
        for _ in 0..2 {
            let (block, result) = decode_block::<i16>(&mut reader, 300);
            match result {
                Err(ReadError::Decode(DecodeError::InvalidBlock { position })) if is_damaged => {
                    assert_eq!(position, Frame::new(249));
                }
                Err(ReadError::Io(_)) if !is_damaged => {}
                result => panic!("{result:?}"),
            }
            assert_eq!(reader.position(), Frame::new(249));
            assert_eq!(block[2 * 249..], [0; 2 * 51]);
            reader.seek(Frame::ZERO).unwrap();
        }
        fails_at.set(u64::MAX);
        reader.seek(Frame::new(500)).unwrap();
        let (block, result) = decode_block::<i16>(&mut reader, 1);
        result.unwrap();
        assert_eq!(block[0], audio.as_planes().plane(0)[500]);
    }
}

/// The file ends within a block, whose first frames can be decoded.
#[test]
fn incomplete_compressed_file() {
    let file = include_bytes!("../data/ima_adpcm.wav");
    let audio = tutti_wav::decode(file).unwrap().into_audio_buf::<i16>();
    // The state and two groups of 8 frames of the last block.
    let file = &file[..file.len() - 256 + 8 + 16 + 5];
    let mut reader = Reader::new(Cursor::new(file)).unwrap();
    assert_eq!(reader.frames(), None);
    let (block, result) = decode_block::<i16>(&mut reader, 2000);
    match result {
        Err(ReadError::UnexpectedEnd { expected, found }) => {
            assert_eq!(expected, Frame::new(8 * 249));
            assert_eq!(found, Frame::new(7 * 249 + 17));
        }
        result => panic!("{result:?}"),
    }
    let left: Vec<i16> = block.iter().copied().step_by(2).collect();
    let frames = 7 * 249 + 17;
    assert_eq!(left[..frames], audio.as_planes().plane(0)[..frames]);
    assert!(left[frames..].iter().all(|&sample| sample == 0));
}
