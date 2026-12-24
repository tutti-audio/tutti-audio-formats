//! Tests of decoding files in blocks.
//!
//! The files in `tests/data` were created with `flac` 1.5.0 from the signals that
//! [`integer_signal`] returns.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use tutti_buffers::{
    AnyAudioBuf, AudioBuf, ChannelCount, ChannelMap, I24, Interleaved, InterleavedMut, Origin,
    PlanesBuf, Sample, SampleFormat, SoundSystem, Speaker, SpeakerArrangement,
};
use tutti_flac::{DecodeError, Decoder, Encoder, FlacSample, decode, encode};
use tutti_units::Frame;

use crate::{discrete, interleave, spec, test_audio};

const I8_FLAC: &[u8] = include_bytes!("../data/i8.flac");
const I12_FLAC: &[u8] = include_bytes!("../data/i12.flac");
/// Six channels with a speaker mask of `0x60F`.
const I16_FLAC: &[u8] = include_bytes!("../data/i16.flac");
const I24_FLAC: &[u8] = include_bytes!("../data/i24.flac");
const I32_FLAC: &[u8] = include_bytes!("../data/i32.flac");

/// Returns interleaved integers of `bits` bits.
fn integer_signal(bits: u32, channel_count: usize, frames: usize) -> Vec<i64> {
    (0..frames)
        .flat_map(|frame| (0..channel_count).map(move |channel| (frame, channel)))
        .map(|(frame, channel)| match bits {
            ..=11 => ((frame * 37 + channel * 50) % 201) as i64 - 100,
            _ => {
                let value = ((frame * 37 + channel * 1000) % 2001) as i64 - 1000;
                value * ((1 << (bits - 1)) / 1001)
            }
        })
        .collect()
}

fn decode_block<S: Sample>(
    decoder: &mut Decoder<impl Read + Seek>,
    frames: usize,
) -> Result<Vec<S>, DecodeError> {
    let channel_count = decoder.spec().channels.channels();
    let mut samples = vec![S::SILENCE; frames * channel_count.count()];
    let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
    let frames = decoder.decode(block)?;
    samples.truncate(frames.get() * channel_count.count());
    Ok(samples)
}

#[test]
fn samples_are_exact() {
    let audio = decode(I8_FLAC).unwrap();
    assert_eq!(audio.format(), SampleFormat::I8);
    let samples = interleave(&audio.into_audio_buf::<i8>());
    assert!(
        samples
            .into_iter()
            .map(i64::from)
            .eq(integer_signal(8, 1, 5000))
    );

    let audio = decode(I16_FLAC).unwrap();
    assert_eq!(audio.format(), SampleFormat::I16);
    let samples = interleave(&audio.into_audio_buf::<i16>());
    assert!(
        samples
            .into_iter()
            .map(i64::from)
            .eq(integer_signal(16, 6, 5000))
    );

    let audio = decode(I24_FLAC).unwrap();
    assert_eq!(audio.format(), SampleFormat::I24);
    let samples = interleave(&audio.into_audio_buf::<I24>());
    let samples = samples.into_iter().map(|sample| i64::from(sample.get()));
    assert!(samples.eq(integer_signal(24, 2, 10_000)));

    let audio = decode(I32_FLAC).unwrap();
    assert_eq!(audio.format(), SampleFormat::I32);
    let samples = interleave(&audio.into_audio_buf::<i32>());
    assert!(
        samples
            .into_iter()
            .map(i64::from)
            .eq(integer_signal(32, 1, 5000))
    );
}

/// 12-bit samples are stored in the most significant bits.
#[test]
fn twelve_bit_samples() {
    let audio = decode(I12_FLAC).unwrap();
    assert_eq!(audio.format(), SampleFormat::I16);
    let samples = interleave(&audio.into_audio_buf::<i16>());
    let expected = integer_signal(12, 2, 5000).into_iter().map(|s| s << 4);
    assert!(samples.into_iter().map(i64::from).eq(expected));
}

#[test]
fn channel_maps() {
    use Speaker::*;
    let channel_map = |file| Decoder::new(Cursor::new(file)).unwrap().spec().channels;
    let surround = [
        FrontLeft,
        FrontRight,
        FrontCenter,
        LowFrequency,
        BackLeft,
        BackRight,
    ];
    assert_eq!(channel_map(I8_FLAC), ChannelMap::MONO);
    assert_eq!(channel_map(I24_FLAC), ChannelMap::STEREO);
    assert_eq!(channel_map(I16_FLAC), SoundSystem::Surround51.into());

    // Replace the mask in the file.
    let with_mask = |mask: &[u8; 5]| {
        let mut file = I16_FLAC.to_vec();
        let at = file.windows(5).position(|bytes| bytes == b"0x60F").unwrap();
        file[at..at + 5].copy_from_slice(mask);
        Decoder::new(Cursor::new(file)).unwrap().spec().channels
    };
    assert_eq!(
        with_mask(b"0x000"),
        ChannelMap::Discrete(ChannelCount::from(6u16))
    );
    assert_eq!(
        with_mask(b"0X003"),
        SpeakerArrangement::new([
            FrontLeft, FrontRight, Unassigned, Unassigned, Unassigned, Unassigned
        ])
        .unwrap()
        .into()
    );
    assert_eq!(
        with_mask(b"wrong"),
        SpeakerArrangement::new(surround).unwrap().into(),
        "the default for six channels"
    );
}

/// Decodes a file in blocks of different sizes, and from different positions in both directions.
fn check_blocks_and_seeking<S: Sample>(file: &[u8]) {
    let whole = interleave(&decode(file).unwrap().into_audio_buf::<S>());
    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    let channel_count = decoder.spec().channels.channels().count();
    let frames = whole.len() / channel_count;

    let mut samples = Vec::new();
    for len in [1, 7, 500, 4096, 5000].into_iter().cycle() {
        assert_eq!(
            decoder.position(),
            Frame::new((samples.len() / channel_count) as u64)
        );
        let block = decode_block::<S>(&mut decoder, len).unwrap();
        samples.extend_from_slice(&block);
        if block.len() < len * channel_count {
            break;
        }
    }
    assert!(samples == whole, "blocks");

    let mut positions = vec![frames - 1, 0, 1, frames - 1, frames / 2, frames / 2 - 1, 0];
    positions.extend((0..60).map(|i| i * 7919 % frames));
    for position in positions {
        decoder.seek(Frame::new(position as u64)).unwrap();
        assert_eq!(decoder.position(), Frame::new(position as u64));
        let block = decode_block::<S>(&mut decoder, 1500).unwrap();
        let end = frames.min(position + 1500);
        assert!(
            block == whole[position * channel_count..end * channel_count],
            "position {position}"
        );
    }

    for position in [frames as u64, frames as u64 + 100_000, u64::MAX] {
        decoder.seek(Frame::new(position)).unwrap();
        assert_eq!(decode_block::<S>(&mut decoder, 10).unwrap(), []);
    }
    decoder.seek(Frame::ZERO).unwrap();
    let block = decode_block::<S>(&mut decoder, 10).unwrap();
    assert_eq!(block, whole[..10 * channel_count]);
}

#[test]
fn blocks_and_seeking() {
    check_blocks_and_seeking::<i8>(I8_FLAC);
    check_blocks_and_seeking::<i16>(I16_FLAC);
    check_blocks_and_seeking::<I24>(I24_FLAC);
    check_blocks_and_seeking::<i32>(I32_FLAC);
    // This file is large enough for a binary search.
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 300_000);
    let file = encode(&audio).unwrap();
    assert!(file.len() > 200_000);
    check_blocks_and_seeking::<i16>(&file);
}

#[test]
fn incomplete_file() {
    let file = &I24_FLAC[..I24_FLAC.len() * 3 / 4];
    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    let mut samples = vec![I24::SILENCE; 10_000 * 2];
    let block = InterleavedMut::new(&mut samples, ChannelCount::STEREO).unwrap();
    let error = decoder.decode(block).unwrap_err();
    let found = decoder.position();
    assert!(
        matches!(error, DecodeError::UnexpectedEnd { expected, found: end }
            if expected == Frame::new(10_000) && end == found),
        "{error}"
    );
    let valid = found.get() as usize * 2;
    assert!(valid > 0);
    let samples = samples[..valid]
        .iter()
        .map(|sample| i64::from(sample.get()));
    assert!(samples.eq(integer_signal(24, 2, 10_000).into_iter().take(valid)));
    assert!(decode(file).is_err());

    // The error states the end of the file, not the position.
    decoder.seek(Frame::new(9999)).unwrap();
    assert!(matches!(
        decode_block::<I24>(&mut decoder, 1),
        Err(DecodeError::UnexpectedEnd { found: end, .. }) if end == found
    ));
}

/// The seek table refers to positions that are not in the file.
#[test]
fn seek_in_incomplete_file() {
    let table = I24_FLAC.windows(4).position(|bytes| bytes == [3, 0, 0, 18]);
    let first_frame = I24_FLAC.windows(2).position(|bytes| bytes == [0xFF, 0xF8]);
    let mut file = I24_FLAC.to_vec();
    // Change the byte offset of the only entry.
    file[table.expect("the file has a seek table") + 4 + 8..][..8].fill(0x7F);
    for len in [first_frame.unwrap() + 10, file.len() / 2, file.len()] {
        for file in [&I24_FLAC[..len], &file[..len]] {
            let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
            decoder.seek(Frame::new(9000)).unwrap();
            let result = decode_block::<I24>(&mut decoder, 100);
            assert_eq!(result.is_ok(), len == I24_FLAC.len());
        }
    }
}

#[test]
fn block_shape_mismatch() {
    let mut decoder = Decoder::new(Cursor::new(I24_FLAC)).unwrap();
    assert!(matches!(
        decode_block::<i32>(&mut decoder, 1),
        Err(DecodeError::SampleFormatMismatch {
            expected: SampleFormat::I32,
            found: SampleFormat::I24
        })
    ));
    let mut samples = [I24::SILENCE; 2];
    assert!(matches!(
        decoder.decode(InterleavedMut::mono(&mut samples)),
        Err(DecodeError::ChannelCountMismatch {
            expected: ChannelCount::STEREO,
            found: ChannelCount::MONO
        })
    ));
    assert_eq!(decoder.position(), Frame::ZERO);
}

#[test]
fn decode_encoded_files() {
    fn check<S: FlacSample>()
    where
        AnyAudioBuf: From<AudioBuf<S>>,
    {
        let speakers = SpeakerArrangement::new([Speaker::LowFrequency, Speaker::Unassigned]);
        let mut channel_maps: Vec<ChannelMap> = (1..=8).map(discrete).collect();
        channel_maps.extend([
            ChannelMap::MONO,
            ChannelMap::STEREO,
            SoundSystem::Surround51.into(),
            speakers.unwrap().into(),
        ]);
        for channel_map in channel_maps {
            for frames in [0, 1, 5, 4096, 9000] {
                let audio = test_audio::<S>(spec(channel_map), frames);
                assert!(decode(&encode(&audio).unwrap()).unwrap() == audio.into());
            }
        }
    }
    check::<i8>();
    check::<i16>();
    check::<I24>();
}

/// The length is unknown if the header is not updated at the end.
#[test]
fn unknown_length() {
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 10_000);
    let mut file = encode(&audio).unwrap();
    let header = Encoder::<i16>::new(audio.spec()).unwrap().header();
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    assert_eq!(Decoder::new(Cursor::new(&file)).unwrap().frames(), None);
    assert!(decode(&file).unwrap() == audio.into());
    check_blocks_and_seeking::<i16>(&file);
    file.pop();
    assert!(matches!(
        decode(&file),
        Err(DecodeError::InvalidData("the last frame is incomplete"))
    ));
}

/// Frames before and after damaged data can be decoded.
#[test]
fn damaged_file() {
    let expected = interleave(&decode(I24_FLAC).unwrap().into_audio_buf::<I24>());
    let mut file = I24_FLAC.to_vec();
    let middle = file.len() / 2;
    file[middle..middle + 10].fill(0);
    assert!(decode(&file).is_err());

    let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
    let mut samples = vec![I24::SILENCE; 10_000 * 2];
    let block = InterleavedMut::new(&mut samples, ChannelCount::STEREO).unwrap();
    decoder.decode(block).unwrap_err();
    let damaged = decoder.position();
    let valid = damaged.get() as usize * 2;
    assert!(valid > 0);
    assert!(samples[..valid] == expected[..valid]);

    // Decoding continues to fail until the position changes.
    decode_block::<I24>(&mut decoder, 1).unwrap_err();
    assert_eq!(decoder.position(), damaged);
    decoder.seek(damaged).unwrap();
    decode_block::<I24>(&mut decoder, 1).unwrap_err();

    // The file has frames of 4096 samples.
    let next = damaged.get() + 4096;
    decoder.seek(Frame::new(next)).unwrap();
    let block = decode_block::<I24>(&mut decoder, 100).unwrap();
    assert!(block == expected[next as usize * 2..][..200]);
}

/// Some software adds a tag to the start of a file. The most significant bits of its size are ignored.
#[test]
fn id3_tag() {
    let tag = [b"ID3\x04\0\0\0\0\x81\x02".as_slice(), &[0xFF; 130]].concat();
    let file = [&tag, I16_FLAC].concat();
    assert!(decode(&file).unwrap() == decode(I16_FLAC).unwrap());
    check_blocks_and_seeking::<i16>(&file);
}

#[test]
fn other_files() {
    for file in [
        &b""[..],
        b"fLa",
        b"RIFF\x24\0\0\0WAVE",
        b"ID3",
        &[0; 100_000],
    ] {
        assert!(matches!(decode(file), Err(DecodeError::NotFlac)));
    }
    // Every length of the metadata, and some lengths of the frames.
    for len in (4..300).chain((300..I16_FLAC.len()).step_by(499)) {
        assert!(!matches!(
            decode(&I16_FLAC[..len]),
            Ok(_) | Err(DecodeError::NotFlac)
        ));
    }
}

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

/// Checks that the frames before the error are the same after seeking.
fn check_seeking_before_error(file: &[u8], frames: usize) {
    let mut whole = Decoder::new(Cursor::new(file)).unwrap();
    let samples = decode_block::<i8>(&mut whole, frames).unwrap();
    assert_eq!(samples.len(), frames);
    let error = decode_block::<i8>(&mut whole, 1).unwrap_err();
    assert!(matches!(error, DecodeError::InvalidData(_)));

    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    for position in [0, 1, 904, 905, frames - 1] {
        decoder.seek(Frame::new(position as u64)).unwrap();
        let block = decode_block::<i8>(&mut decoder, 1).unwrap();
        assert_eq!(block, samples[position..=position], "frame {position}");
    }
}

#[test]
fn seek_with_wrong_block_size() {
    // Different minimum and maximum block sizes: the position of the second frame is then 1.
    let mut file = I8_FLAC.to_vec();
    file[10..12].copy_from_slice(&0x1033_u16.to_be_bytes());
    check_seeking_before_error(&file, 4096);

    // The same without the number of frames.
    file[21] &= 0xF0;
    file[22..26].fill(0);
    check_seeking_before_error(&file, 4096);
}

#[test]
fn seek_to_start_with_file_after_end() {
    // One frame each that is too large to be found without the binary search.
    let spec = spec(discrete(8));
    let file = |seed: u32| {
        let mut value = seed;
        let samples: Vec<i16> = (0..4096 * 8)
            .map(|_| {
                value = value.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (value >> 16) as i16
            })
            .collect();
        let block = Interleaved::new(&samples, spec.channels.channels()).unwrap();
        let planes = PlanesBuf::from_interleaved(block);
        let audio = AudioBuf::from_parts(planes, spec, Origin::Stated).unwrap();
        (samples, encode(&audio).unwrap())
    };
    let (samples, mut bytes) = file(1);
    bytes.extend(file(2).1);

    let mut decoder = Decoder::new(Cursor::new(&bytes)).unwrap();
    for position in [0, 1, 4095] {
        decoder.seek(Frame::new(position as u64)).unwrap();
        let block = decode_block::<i16>(&mut decoder, 1).unwrap();
        assert_eq!(block, samples[position * 8..][..8]);
    }
}
