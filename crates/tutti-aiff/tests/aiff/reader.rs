//! Tests of reading files in blocks.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::thread;

use tutti_aiff::{AiffSample, DecodeError, HeaderError, ReadError, Reader, encode};
use tutti_buffers::{ChannelCount, ChannelMap, I24, InterleavedMut, Sample, SampleFormat};
use tutti_units::{Frame, Samples};

use crate::compression::{IMA_ADPCM, STEREO_PACKET_LEN};
use crate::{discrete, spec, test_audio, test_samples};

/// The size of the header of a mono or stereo file with integer samples.
const HEADER_LEN: usize = 54;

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
fn decode_block<S: AiffSample>(
    reader: &mut Reader<impl Read + Seek>,
    frames: usize,
) -> (Vec<S>, Result<Samples, ReadError>) {
    let channel_count = reader.spec().channels.channels();
    let mut samples = vec![S::SILENCE; frames * channel_count.count()];
    let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
    let result = reader.decode(block);
    (samples, result)
}

fn check_blocks<S: AiffSample>(channels: ChannelMap) {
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
    check_blocks::<i8>(ChannelMap::MONO);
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
    assert_eq!(position, (100_000 - HEADER_LEN) / 6);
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
    let mut file = b"FORM\0\x20\0\0AIFFJUNK\0\x10\0\0".to_vec();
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
    assert_eq!(error(b""), HeaderError::Truncated { needed: 12 });
    assert_eq!(error(&[b'x'; 100_000]), HeaderError::NotAiff);
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 1)).unwrap();
    let truncated = |error| matches!(error, HeaderError::Truncated { .. });
    assert!(truncated(error(&file[..HEADER_LEN - 10])));
}

/// The `COMM` chunk can follow the samples, even if the header states that the file ends before it.
#[test]
fn format_after_the_samples() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 100_000)).unwrap();
    // The `COMM` chunk is at byte 12 and has 26 bytes.
    let mut moved = [&file[..12], &file[38..], &file[12..38]].concat();
    for stated in [file.len() as u32 - 8, 50, 4] {
        moved[4..8].copy_from_slice(&stated.to_be_bytes());
        let mut reader = Reader::new(Cursor::new(&moved)).unwrap();
        assert_eq!(reader.frames(), Some(Frame::new(100_000)));
        let (samples, _) = decode_block::<i16>(&mut reader, 100_000);
        assert!(samples == test_samples::<i16>(ChannelCount::MONO, 100_000));
    }
}

/// The second packet of ADPCM cannot be read, or is damaged. The frames before it are returned.
#[test]
fn errors_in_compressed_files() {
    let second_packet = IMA_ADPCM.len() - 24 * STEREO_PACKET_LEN;
    let mut damaged = IMA_ADPCM.to_vec();
    damaged[second_packet + 1] = 89;
    let audio = tutti_aiff::decode(IMA_ADPCM)
        .unwrap()
        .into_audio_buf::<i16>();
    let left = audio.as_planes().plane(0);
    for file in [IMA_ADPCM, &damaged] {
        let (read_len, fails_at) = (Cell::new(0), Cell::new(u64::MAX));
        let mut reader = Reader::new(TestFile {
            file: Cursor::new(file),
            read_len: &read_len,
            fails_at: &fails_at,
        })
        .unwrap();
        let is_damaged = file == damaged;
        if !is_damaged {
            fails_at.set(second_packet as u64 + 40);
        }
        for start in [0, 5, 64, 70] {
            // Leave the buffer of the reader.
            reader.seek(Frame::new(1599)).unwrap();
            reader.seek(Frame::new(start as u64)).unwrap();
            let (block, result) = decode_block::<i16>(&mut reader, 100);
            match result {
                Err(ReadError::Decode(DecodeError::InvalidPacket { position })) if is_damaged => {
                    assert_eq!(position, Frame::new(64));
                }
                Err(ReadError::Io(_)) if !is_damaged => {}
                result => panic!("{result:?}"),
            }
            let end = start.max(64);
            assert_eq!(reader.position(), Frame::new(end as u64));
            let decoded: Vec<i16> = block.iter().copied().step_by(2).collect();
            assert_eq!(decoded[..end - start], left[start..end]);
            assert!(decoded[end - start..].iter().all(|&sample| sample == 0));
        }
        fails_at.set(u64::MAX);
        reader.seek(Frame::new(130)).unwrap();
        let (block, result) = decode_block::<i16>(&mut reader, 1);
        result.unwrap();
        assert_eq!(block[0], left[130]);
    }
}

/// Blocks of any size return the same samples, also if the file ends within a packet.
#[test]
fn compressed_blocks() {
    let audio = tutti_aiff::decode(IMA_ADPCM)
        .unwrap()
        .into_audio_buf::<i16>();
    let left = audio.as_planes().plane(0);
    for frames in [1, 63, 64, 65, 200, 2000] {
        let mut reader = Reader::new(Cursor::new(IMA_ADPCM)).unwrap();
        let mut decoded: Vec<i16> = Vec::new();
        loop {
            let (block, result) = decode_block::<i16>(&mut reader, frames);
            let len = result.unwrap().get();
            if len == 0 {
                break;
            }
            decoded.extend(block[..2 * len].iter().step_by(2));
        }
        assert_eq!(decoded, left, "{frames}");
    }
    let mut reader = Reader::new(Cursor::new(&IMA_ADPCM[..IMA_ADPCM.len() - 1])).unwrap();
    let (block, result) = decode_block::<i16>(&mut reader, 2000);
    assert!(matches!(
        result,
        Err(ReadError::UnexpectedEnd { expected, found })
            if expected == Frame::new(1600) && found == Frame::new(1536)
    ));
    let decoded: Vec<i16> = block.iter().copied().step_by(2).collect();
    assert_eq!(decoded[..1536], left[..1536]);
    assert!(decoded[1536..].iter().all(|&sample| sample == 0));
}
