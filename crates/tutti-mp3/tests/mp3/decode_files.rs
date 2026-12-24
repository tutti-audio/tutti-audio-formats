//! Tests of files that LAME 3.100 created, and of the data around the frames.

use std::cell::Cell;
use std::f64::consts::TAU;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use tutti_buffers::{ChannelMap, InterleavedMut, SignalSpec};
use tutti_mp3::{DecodeError, Decoder};
use tutti_units::{Frame, SampleRate};

use crate::frame::{Format, Mode};
use crate::{
    FREE_FORMAT, LOW_RATE, STEREO, VARIABLE_RATE, assert_seeking_is_exact, decode, decode_with,
};

/// Returns the samples that were encoded: a sine wave in each channel.
fn sine_waves(sample_rate: u32, channel_count: usize, frames: usize) -> Vec<f64> {
    let waves = [(0.4, 440.0), (0.3, 660.0)];
    (0..frames)
        .flat_map(|frame| {
            waves[..channel_count].iter().map(move |(level, pitch)| {
                level * (TAU * pitch * frame as f64 / f64::from(sample_rate)).sin()
            })
        })
        .collect()
}

/// The samples that encoders add at the start and the end are removed. A difference of one sample
/// would be larger than the tolerance. LAME reduces the level if the bit rate is constant.
#[test]
fn samples_match_encoded_signal() {
    for (file, sample_rate, channel_count, frames, gain) in [
        (STEREO, 44_100, 2, 20_000, 0.95),
        (VARIABLE_RATE, 22_050, 1, 15_000, 1.0),
        (LOW_RATE, 8_000, 1, 9_000, 0.95),
        (FREE_FORMAT, 32_000, 2, 14_000, 0.95),
    ] {
        let decoder = Decoder::new(Cursor::new(file)).unwrap();
        let channels = if channel_count == 1 {
            ChannelMap::MONO
        } else {
            ChannelMap::STEREO
        };
        let rate = SampleRate::new(sample_rate.into()).unwrap();
        assert_eq!(decoder.spec(), SignalSpec::new(channels, rate));
        assert_eq!(decoder.frames(), Some(Frame::new(frames as u64)));

        let samples = decode(file);
        let expected = sine_waves(sample_rate, channel_count, frames);
        assert_eq!(samples.len(), expected.len());
        let squares = samples.iter().zip(&expected);
        let squares =
            squares.map(|(&sample, expected)| (f64::from(sample) - expected * gain).powi(2));
        let error = (squares.sum::<f64>() / samples.len() as f64).sqrt();
        assert!(error < 0.001, "{sample_rate}: {error}");

        let audio = tutti_mp3::decode(file).unwrap();
        for (channel, plane) in audio.as_planes().iter().enumerate() {
            let expected = samples.iter().skip(channel).step_by(channel_count);
            assert!(plane.iter().eq(expected));
        }
    }
}

#[test]
fn blocks_of_any_size() {
    let expected = decode(STEREO);
    for block_len in [1, 7, 1152, 5000, 100_000] {
        let mut decoder = Decoder::new(Cursor::new(STEREO)).unwrap();
        let (samples, error) = decode_with(&mut decoder, block_len);
        assert!(error.is_none());
        assert!(samples == expected, "{block_len}");
    }
}

/// The data of a frame can start in previous ones, which have to be read as well.
#[test]
fn seek() {
    for file in [STEREO, VARIABLE_RATE, LOW_RATE, FREE_FORMAT] {
        let frames = Decoder::new(Cursor::new(file)).unwrap().frames().unwrap();
        let positions: Vec<_> = (0..frames.get() + 1000).step_by(233).collect();
        assert_seeking_is_exact(file, positions.iter().copied());
        assert_seeking_is_exact(file, positions.into_iter().rev());
        assert_seeking_is_exact(file, [frames.get() - 1, frames.get(), u64::MAX - 5000]);
    }
}

#[test]
fn channel_count_mismatch() {
    let mut decoder = Decoder::new(Cursor::new(STEREO)).unwrap();
    let mut block = [0.0; 4];
    assert!(matches!(
        decoder.decode(InterleavedMut::mono(&mut block)),
        Err(DecodeError::ChannelCountMismatch { .. })
    ));
}

/// Without a tag, no samples are removed.
#[test]
fn file_without_encoder_tag() {
    let format = Format::DEFAULT;
    let file = format.random_file(5);
    let decoder = Decoder::new(Cursor::new(&file)).unwrap();
    assert_eq!(decoder.frames(), Some(Frame::new(5 * 1152)));
    let format = Format {
        version: 2,
        mode: Mode::Mono,
        ..format
    };
    let decoder = Decoder::new(Cursor::new(format.random_file(5))).unwrap();
    assert_eq!(decoder.frames(), Some(Frame::new(5 * 576)));
}

/// An encoder that cannot change the start of a file does not state the number of frames.
#[test]
fn unknown_frame_count() {
    let expected = decode(VARIABLE_RATE);
    let start = VARIABLE_RATE
        .windows(4)
        .position(|name| name == b"Xing")
        .unwrap();
    let mut file = VARIABLE_RATE.to_vec();
    file[start + 8..][..4].fill(0);
    assert!(decode(&file) == expected);
}

/// The first frame that was cut from a longer file can need data that is missing.
#[test]
fn file_cut_from_longer_one() {
    // The frames have two sizes, which the padding bit in the header states.
    let next = |start: usize| start + 417 + usize::from(STEREO[start + 2] >> 1 & 1);
    // The first frame with audio follows the one with the tag.
    let mut start = next(0);
    let whole = decode(&STEREO[start..]);
    for frame in 1..=6 {
        start = next(start);
        let samples = decode(&STEREO[start..]);
        let expected = &whole[frame * 2304..];
        assert_eq!(samples.len(), expected.len());
        // Two frames can need missing data, and the next one overlaps with them.
        assert!(samples[3 * 2304..] == expected[3 * 2304..]);
        assert_seeking_is_exact(&STEREO[start..], (0..6000).step_by(501));
        // The rest of a frame at the start is ignored.
        assert!(decode(&STEREO[start - 100..]) == samples);
    }
}

/// The tag is found in files with checksums whose encoder ignored their size.
#[test]
fn encoder_tag_after_checksum() {
    let mut file = STEREO.to_vec();
    let start = file.windows(4).position(|name| name == b"Info").unwrap();
    // The header, the checksum and the configuration have 38 bytes.
    let other = if start == 36 { 38 } else { 36 };
    let len = 417 - start.max(other);
    file.copy_within(start..start + len, other);
    let expected = decode(STEREO);
    assert!(decode(&file) == expected);
}

/// The fields of this tag are not used, because their meaning is not documented.
#[test]
fn vbri_tag() {
    let format = Format::DEFAULT;
    let audio = format.random_file(4);
    let mut first = format.header().to_vec();
    first.resize(36, 0);
    first.extend(b"VBRI\0\x01\x04\x74\0\x4B\0\0\x10\0");
    for count in [0_u32, 3, 4, 5, u32::MAX] {
        let mut first = first.clone();
        first.extend(count.to_be_bytes());
        first.resize(format.frame_len(), 0);
        assert!(decode(&[&first, &audio[..]].concat()) == decode(&audio));
    }
}

/// Bytes at the start of a file that look like a header are ignored, if no other one follows.
#[test]
fn data_before_first_frame() {
    let expected = decode(STEREO);
    for start in [
        &[1, 2, 3][..],
        &[0xFF, 0xFB, 0x90, 0x00],
        &[0xFF, 0xFB, 0x90, 0x00, 7, 0xFF],
    ] {
        assert!(decode(&[start, STEREO].concat()) == expected);
    }
}

/// The size of free format frames is the distance between headers, which other data can contain.
#[test]
fn false_header_in_free_format() {
    let mut file = FREE_FORMAT.to_vec();
    let header: [u8; 4] = *file.first_chunk().unwrap();
    // The end of the frame with the tag is empty.
    assert_eq!(file[300..304], [0; 4]);
    file[300..304].copy_from_slice(&header);
    assert!(decode(&file) == decode(FREE_FORMAT));
}

/// A header that does not state the size of its frame, before the first frame of a short file.
#[test]
fn free_format_header_before_first_frame() {
    let expected = decode(LOW_RATE);
    for start in [&[0xFF, 0xFB, 0, 0][..], &[1, 0xFF, 0xFB, 0, 0]] {
        let file = [start, LOW_RATE].concat();
        let decoder = Decoder::new(Cursor::new(&file)).unwrap();
        assert_eq!(decoder.spec().channels.channels().count(), 1);
        assert!(decode(&file) == expected);
    }
}

/// Without more frames, the size of a free format frame is less certain.
#[test]
fn free_format_with_few_frames() {
    let len = (100..)
        .find(|&len| FREE_FORMAT[len..][..2] == FREE_FORMAT[..2])
        .unwrap();
    // The first frame has the tag.
    let file = &FREE_FORMAT[len..];
    assert_eq!(decode(&file[..len]).len(), 1152 * 2);
    let expected = decode(&file[..2 * len]);
    assert_eq!(expected.len(), 2 * 1152 * 2);
    assert!(decode(&[&file[..2 * len], &[0; 16]].concat()) == expected);
    for (cut_len, frames) in [(len + 300, 1), (2 * len + 2, 2)] {
        let mut decoder = Decoder::new(Cursor::new(&file[..cut_len])).unwrap();
        let (samples, error) = decode_with(&mut decoder, 1000);
        assert!(matches!(error, Some(DecodeError::UnexpectedEnd { .. })));
        assert!(samples == expected[..frames * 1152 * 2]);
    }
}

/// The text in a tag can look like the end of another one.
#[test]
fn id3v1_with_ends_of_other_tags() {
    let expected = decode(STEREO);
    for text in [
        &b"3DIO"[..],
        b"3DI\x04\0\0\0\0\x01\0",
        b"LYRICSEND",
        b"000009LYRICS200",
    ] {
        let start = match text {
            b"3DIO" => 118,
            text => 128 - text.len(),
        };
        let mut tag = id3v1();
        tag[start..start + text.len()].copy_from_slice(text);
        assert!(decode(&[STEREO, &tag].concat()) == expected);
    }
    let mut tag = id3v1();
    tag[96..104].copy_from_slice(b"APETAGEX");
    assert!(decode(&[STEREO, &tag].concat()) == expected);
}

/// The end of an APE tag without a header, in the text of another tag.
#[test]
fn lyrics_with_end_of_ape_tag() {
    let mut contents = b"LYRICSBEGIN".to_vec();
    contents.extend(&ape(100, false)[100..117]);
    let tag = [&contents[..], b"000028LYRICS200"].concat();
    assert!(tag[tag.len() - 32..].starts_with(b"APETAGEX"));
    assert!(decode(&[STEREO, &tag].concat()) == decode(STEREO));
}

/// Free format files can also be cut from longer ones.
#[test]
fn free_format_cut_from_longer_file() {
    let whole = decode(FREE_FORMAT);
    let cut = decode(&FREE_FORMAT[1..]);
    // The first frame has the tag, without which nothing is trimmed.
    let start = 1105 * 2;
    assert!(cut[start..start + 10_000] == whole[..10_000]);
    let junk = [&[1, 2, 3], FREE_FORMAT].concat();
    assert!(decode(&junk) == whole);
}

fn id3v2(len: usize, has_footer: bool) -> Vec<u8> {
    let flags = if has_footer { 0x10 } else { 0 };
    let sizes = [21, 14, 7, 0].map(|shift| (len >> shift & 0x7F) as u8);
    let mut tag = [&b"ID3\x04\x00"[..], &[flags], &sizes].concat();
    // The contents can look like a frame.
    tag.extend(STEREO.iter().cycle().take(len));
    if has_footer {
        tag.extend([&b"3DI\x04\x00"[..], &[flags], &sizes].concat());
    }
    tag
}

fn id3v1() -> Vec<u8> {
    let mut tag = b"TAG".to_vec();
    tag.resize(128, b'x');
    tag
}

/// An APE tag, which always has a footer. The first version has no header.
fn ape(len: u32, has_header: bool) -> Vec<u8> {
    let part = |flags: u32| {
        let mut part = b"APETAGEX".to_vec();
        for number in [2000, len + 32, 1, flags, 0, 0] {
            part.extend(number.to_le_bytes());
        }
        part
    };
    let mut tag = if has_header {
        part(0xA000_0000)
    } else {
        vec![]
    };
    tag.resize(tag.len() + len as usize, 0xFF);
    tag.extend(part(if has_header { 0x8000_0000 } else { 0 }));
    tag
}

/// The two versions of Lyrics3 tags.
fn lyrics(is_first_version: bool) -> Vec<u8> {
    if is_first_version {
        b"LYRICSBEGIN[00:01]Text\xFF\xFBLYRICSEND".to_vec()
    } else {
        b"LYRICSBEGININD0000210000021LYRICS200".to_vec()
    }
}

fn id3v1_with_extension() -> Vec<u8> {
    let mut tag = b"TAG+".to_vec();
    tag.resize(227, 0xFF);
    [tag, id3v1()].concat()
}

#[test]
fn tags() {
    let expected = decode(STEREO);
    let starts = [
        vec![],
        id3v2(0, false),
        id3v2(1000, false),
        id3v2(100_000, true),
        [id3v2(300, false), id3v2(20, true), ape(70_000, true)].concat(),
    ];
    let ends = [
        vec![],
        id3v1(),
        [ape(200, true), id3v1()].concat(),
        ape(200, false),
        [ape(9000, false), id3v1()].concat(),
        [lyrics(true), id3v1()].concat(),
        [lyrics(false), id3v1()].concat(),
        id3v1_with_extension(),
        // The name of the first part of the tag is where an ID3v1 tag would start.
        ape(67 - 3, true),
        ape(67, true),
        ape(67 + 3, true),
        [ape(67, true), id3v1()].concat(),
        [ape(50, false), lyrics(false), id3v1_with_extension()].concat(),
        id3v2(500, false),
        id3v2(500, true),
        [ape(50, false), id3v2(500, true)].concat(),
        vec![0; 3000],
        [vec![0; 10], id3v1()].concat(),
    ];
    for start in &starts {
        for end in &ends {
            let file = [start, STEREO, end].concat();
            assert!(decode(&file) == expected);
        }
        assert_seeking_is_exact(&[start, STEREO].concat(), [19_000, 0, 7000]);
    }
}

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
