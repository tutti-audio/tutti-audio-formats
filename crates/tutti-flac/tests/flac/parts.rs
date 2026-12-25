//! Tests of files whose format changes (RFC 9639, section 9).

use tutti_buffers::{ChannelMap, I24, InterleavedMut, Sample, SampleFormat, SignalSpec, Speaker};
use tutti_flac::{DecodeError, Decoder, SliceReader};
use tutti_units::{Frame, SampleRate};

use crate::decode_frames::{FrameFields, file, frame, with_codes, write_verbatim};

/// Frames with the same format. The file has mono samples with 8 bits at 48 kHz.
#[derive(Clone, Copy)]
pub(crate) struct Part {
    pub(crate) channel_count: u8,
    /// The code and the number of hertz.
    pub(crate) sample_rate: (u8, f64),
    /// The code and the number.
    pub(crate) bits_per_sample: (u8, u32),
    pub(crate) block_sizes: &'static [u16],
}

pub(crate) const FIRST: Part = Part {
    channel_count: 1,
    sample_rate: (0, 48_000.0),
    bits_per_sample: (0, 8),
    block_sizes: &[16; 2],
};
pub(crate) const OTHERS: [Part; 4] = [
    Part {
        channel_count: 2,
        ..FIRST
    },
    Part {
        channel_count: 2,
        sample_rate: (9, 44_100.0),
        ..FIRST
    },
    Part {
        channel_count: 2,
        sample_rate: (9, 44_100.0),
        bits_per_sample: (6, 24),
        block_sizes: &[16; 3],
    },
    FIRST,
];

impl Part {
    fn frames(&self) -> u64 {
        self.block_sizes.iter().map(|&size| u64::from(size)).sum()
    }

    /// Returns the samples of all channels. The value of each one depends on its position.
    fn samples(&self) -> impl Iterator<Item = i64> {
        let count = self.frames() as i64 * i64::from(self.channel_count);
        (0..count).map(|index| index * 37 % 251 - 125)
    }

    /// Returns the samples as a decoder converts them.
    pub(crate) fn expected(&self) -> Vec<i32> {
        let unused_bits = 32 - self.bits_per_sample.1;
        self.samples()
            .map(|sample| (sample as i32) << unused_bits)
            .collect()
    }

    /// Returns the frames, where `number` is the number of the first one.
    ///
    /// If `is_variable`, it is the number of its first sample.
    fn to_frames(self, is_variable: bool, mut number: u8) -> Vec<Vec<u8>> {
        let samples: Vec<i64> = self.samples().collect();
        let channel_count = usize::from(self.channel_count);
        let mut rest = &samples[..];
        let mut frames = Vec::new();
        for &block_size in self.block_sizes {
            let (block, next) = rest.split_at(usize::from(block_size) * channel_count);
            rest = next;
            let fields = FrameFields {
                is_variable,
                number,
                block_size,
                channels: self.channel_count - 1,
            };
            number += if is_variable { block_size as u8 } else { 1 };
            let frame = frame(fields, |bits| {
                for channel in 0..channel_count {
                    let samples = block.iter().skip(channel).step_by(channel_count);
                    let samples: Vec<i64> = samples.copied().collect();
                    write_verbatim(bits, &samples, self.bits_per_sample.1);
                }
            });
            frames.push(with_codes(
                frame,
                self.sample_rate.0,
                self.bits_per_sample.0,
            ));
        }
        frames
    }
}

/// Returns the frames of a file with a fixed block size.
fn fixed_frames(parts: &[Part]) -> Vec<Vec<u8>> {
    let mut frames: Vec<Vec<u8>> = Vec::new();
    for part in parts {
        frames.extend(part.to_frames(false, frames.len() as u8));
    }
    frames
}

/// Returns a file with a fixed block size.
pub(crate) fn fixed_file(parts: &[Part]) -> Vec<u8> {
    let length = parts.iter().map(Part::frames).sum();
    let block_size = parts[0].block_sizes[0];
    file([block_size; 2], 1, 8, length, &fixed_frames(parts))
}

fn decode_block<S: Sample>(
    decoder: &mut Decoder<SliceReader<'_>>,
    frames: usize,
) -> (Vec<i32>, Result<(), DecodeError>) {
    let channels = decoder.spec().channels.channels();
    let mut samples = vec![S::SILENCE; frames * channels.count()];
    let start = decoder.position().get();
    let result = decoder.decode(InterleavedMut::new(&mut samples, channels).unwrap());
    samples.truncate((decoder.position().get() - start) as usize * channels.count());
    let samples = samples.iter().map(|sample| sample.convert_to()).collect();
    (samples, result.map(drop))
}

/// Decodes blocks of 11 frames until the end or an error.
pub(crate) fn decode_part(
    decoder: &mut Decoder<SliceReader<'_>>,
) -> (Vec<i32>, Option<DecodeError>) {
    let mut samples = Vec::new();
    loop {
        let (block, result) = match decoder.sample_format() {
            SampleFormat::I8 => decode_block::<i8>(decoder, 11),
            SampleFormat::I24 => decode_block::<I24>(decoder, 11),
            format => panic!("no part has {format:?}"),
        };
        samples.extend_from_slice(&block);
        match result {
            Ok(()) if block.is_empty() => return (samples, None),
            Ok(()) => {}
            Err(error) => return (samples, Some(error)),
        }
    }
}

/// Asserts that the decoder is at the start of `parts[0]`, which the other ones follow.
pub(crate) fn assert_parts(decoder: &mut Decoder<SliceReader<'_>>, parts: &[Part]) {
    for (index, part) in parts.iter().enumerate() {
        let rate = SampleRate::new(part.sample_rate.1).unwrap();
        // The file has no speaker mask.
        let channels = if part.channel_count == 1 {
            ChannelMap::MONO
        } else {
            ChannelMap::STEREO
        };
        assert_eq!(decoder.spec(), SignalSpec::new(channels, rate));
        assert_eq!(decoder.position(), Frame::ZERO);
        let rest: u64 = parts[index..].iter().map(Part::frames).sum();
        assert!(
            decoder
                .frames()
                .is_none_or(|frames| frames == Frame::new(rest))
        );
        let (samples, error) = decode_part(decoder);
        assert!(samples == part.expected(), "part {index}");
        assert_eq!(decoder.position(), Frame::new(part.frames()));
        let is_last = index == parts.len() - 1;
        assert_eq!(error.is_none(), is_last);
        assert_eq!(matches!(error, Some(DecodeError::PartEnd)), !is_last);
        assert_eq!(decoder.next_part().unwrap(), !is_last);
    }
    assert!(!decoder.next_part().unwrap());
    assert!(matches!(decode_part(decoder), (samples, None) if samples.is_empty()));
}

/// Each change of the channel count, the sample rate or the bit depth starts another part.
#[test]
fn format_changes() {
    let parts = [&[FIRST][..], &OTHERS].concat();
    let complete = fixed_file(&parts);
    let unknown_length = file([16; 2], 1, 8, 0, &fixed_frames(&parts));
    for file in [complete, unknown_length] {
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        assert_parts(&mut decoder, &parts);
        assert!(matches!(
            tutti_flac::decode(&file),
            Err(DecodeError::PartEnd)
        ));
    }
}

/// The first frame can already have another format than the metadata.
#[test]
fn change_at_the_start() {
    let file = fixed_file(&OTHERS);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let (samples, error) = decode_part(&mut decoder);
    assert!(samples.is_empty() && matches!(error, Some(DecodeError::PartEnd)));
    assert!(decoder.next_part().unwrap());
    assert_parts(&mut decoder, &OTHERS);
}

/// The first frame of a part can be smaller than that of the file.
#[test]
fn variable_block_sizes() {
    let parts = [&[40, 16][..], &[17, 16, 16], &[16, 1]].map(|block_sizes| Part {
        block_sizes,
        ..FIRST
    });
    let parts = [
        parts[0],
        Part {
            channel_count: 2,
            ..parts[1]
        },
        parts[2],
    ];
    let mut start = 0;
    let mut frames = Vec::new();
    for part in &parts {
        frames.extend(part.to_frames(true, start as u8));
        start += part.frames();
    }
    let file = file([16, 40], 1, 8, start, &frames);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert_parts(&mut decoder, &parts);

    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert!(decoder.next_part().unwrap());
    let expected = parts[1].expected();
    for position in (0..parts[1].frames()).rev() {
        decoder.seek(Frame::new(position)).unwrap();
        let (samples, _) = decode_part(&mut decoder);
        assert_eq!(samples, expected[2 * position as usize..]);
    }
}

/// The parts are larger than the ranges in which the decoder looks for frames one by one.
#[test]
fn seek_in_part() {
    let parts = [FIRST, OTHERS[0], FIRST].map(|part| Part {
        block_sizes: &[2000; 40],
        ..part
    });
    let file = fixed_file(&parts);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    for (index, part) in parts.iter().enumerate() {
        let expected = part.expected();
        let channel_count = usize::from(part.channel_count);
        // The end of the part is not known at first.
        for position in [70_001, 1999, 0, 79_999] {
            decoder.seek(Frame::new(position)).unwrap();
            assert_eq!(decoder.position(), Frame::new(position));
            let (samples, _) = decode_block::<i8>(&mut decoder, 1);
            let start = position as usize * channel_count;
            assert_eq!(samples, expected[start..start + channel_count]);
        }
        // The next part is found from any position, also within a frame.
        decoder.seek(Frame::new(30_003)).unwrap();
        decode_block::<i8>(&mut decoder, 5).1.unwrap();
        let mut other = decoder.with_reader(SliceReader::new(&file)).unwrap();
        assert_parts(&mut other, &parts[index..]);

        let has_next_part = decoder.next_part().unwrap();
        assert_eq!(has_next_part, index < 2);
        if index == 0 {
            // Now the end of the first part is known.
            let mut first = Decoder::new(SliceReader::new(&file)).unwrap();
            first.seek(Frame::new(79_000)).unwrap();
            decode_part(&mut first);
            decode_until_end(&mut first);
            let mut other = first.with_reader(SliceReader::new(&file)).unwrap();
            for position in [80_000, 100_000, 170_000, 1 << 40] {
                for decoder in [&mut first, &mut other] {
                    decoder.seek(Frame::new(position)).unwrap();
                    let (samples, error) = decode_part(decoder);
                    assert!(samples.is_empty());
                    assert_eq!(error.is_none(), position > 240_000);
                }
            }
            // Frames after the next part, which have the same format as this one, do not hide it.
            let mut first = Decoder::new(SliceReader::new(&file)).unwrap();
            first.seek(Frame::new(170_000)).unwrap();
            decode_block::<i8>(&mut first, 1).1.unwrap();
            assert!(first.next_part().unwrap());
            assert_parts(&mut first, &parts[1..]);
        }
    }
    // The decoder continues at the same position if there is no other part.
    assert_eq!(decoder.position(), Frame::new(30_008));
    let (samples, _) = decode_block::<i8>(&mut decoder, 1);
    assert_eq!(samples, parts[2].expected()[30_008..30_009]);
}

/// The frames of an appended file have the same positions, but another format.
#[test]
fn seek_before_appended_file() {
    let parts = [FIRST, OTHERS[0]].map(|part| Part {
        block_sizes: &[2000; 40],
        ..part
    });
    let [first, second] = parts.map(|part| fixed_file(&[part]));
    let expected = parts[0].expected();
    for file in [[first.clone(), second].concat(), first] {
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        for position in (0..80_000).step_by(1999) {
            decoder.seek(Frame::new(position)).unwrap();
            let (samples, result) = decode_block::<i8>(&mut decoder, 3);
            assert!(result.is_ok());
            assert_eq!(samples, expected[position as usize..][..samples.len()]);
            assert_eq!(samples.len(), 3.min(80_000 - position as usize));
        }
    }
}

/// The format does not allow audio after the number of frames that the file states.
#[test]
fn audio_after_the_last_frame() {
    const FILE: &str = "the file is invalid: another FLAC file follows the last frame";
    const FRAMES: &str = "the file is invalid: the file has more frames than its metadata states";
    let first = fixed_file(&[FIRST]);
    let expected = FIRST.expected();
    let mut id3v1 = [0; 128];
    id3v1[..3].copy_from_slice(b"TAG");
    let id3v2 = *b"ID3\x04\0\0\0\0\0\x05abcde";
    for (rest, message) in [
        (first.clone(), Some(FILE)),
        (fixed_file(&[OTHERS[1]]), Some(FILE)),
        ([&id3v2[..], &first].concat(), Some(FILE)),
        ([&id3v1[..], &first].concat(), Some(FILE)),
        ([&id3v2[..], &id3v1, &id3v2, &first].concat(), Some(FILE)),
        ([b"junk", &first[..]].concat(), Some(FILE)),
        (
            [&[0; 30_000][..], &fixed_file(&[OTHERS[1]])].concat(),
            Some(FILE),
        ),
        (fixed_frames(&[FIRST]).concat(), Some(FRAMES)),
        (Vec::new(), None),
        (id3v1.to_vec(), None),
        (id3v2.to_vec(), None),
        (b"fLaC".to_vec(), None),
        (b"junk".to_vec(), None),
        (vec![0; 30_000], None),
    ] {
        let file = [&first[..], &rest].concat();
        let check = |result: Result<bool, DecodeError>| match message {
            Some(message) => assert_eq!(result.unwrap_err().to_string(), message),
            None => assert!(!result.unwrap()),
        };
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        // All frames can be decoded, and then there is an error each time.
        let (samples, result) = decode_block::<i8>(&mut decoder, expected.len());
        assert!(result.is_ok());
        assert_eq!(samples, expected);
        for _ in 0..2 {
            let (samples, result) = decode_block::<i8>(&mut decoder, 1);
            assert!(samples.is_empty());
            check(result.map(|_| false));
        }
        // The same error is not returned again.
        assert!(!decoder.next_part().unwrap());

        // The error is also returned if the end was not decoded.
        let mut decoder = decoder.with_reader(SliceReader::new(&file)).unwrap();
        check(decoder.next_part());
        assert!(!decoder.next_part().unwrap());
        assert_eq!(decoder.position(), Frame::ZERO);
        let (samples, result) = decode_block::<i8>(&mut decoder, expected.len());
        assert!(result.is_ok());
        assert_eq!(samples, expected);
        assert_eq!(
            tutti_flac::decode(&file)
                .map_err(|error| error.to_string())
                .err()
                .as_deref(),
            message
        );
    }
}

/// The second file is found wherever it starts, also at the end of the buffer of the reader.
#[test]
fn appended_file_after_padding() {
    let first = fixed_file(&[FIRST]);
    for padding in (0..100).chain(32_600..32_800).chain(65_300..65_600) {
        let file = [&first[..], &vec![0; padding], &first].concat();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        let error = decoder.next_part().unwrap_err();
        let message = "the file is invalid: another FLAC file follows the last frame";
        assert_eq!(error.to_string(), message, "{padding} bytes");
    }
}

/// Decodes a part from its start.
fn decode_until_end(decoder: &mut Decoder<SliceReader<'_>>) {
    decoder.seek(Frame::ZERO).unwrap();
    assert!(matches!(decode_part(decoder).1, Some(DecodeError::PartEnd)));
}

/// Any frame around the change is damaged. The frames of the next part after it are found.
#[test]
fn damaged_frames() {
    let parts = [FIRST, OTHERS[2]];
    let file = fixed_file(&parts);
    let expected = parts[1].expected();
    let frame_lens = fixed_frames(&parts)
        .iter()
        .map(Vec::len)
        .collect::<Vec<_>>();
    for damaged in 0..4 {
        let mut file = file.clone();
        let start = 42 + frame_lens[..damaged].iter().sum::<usize>();
        file[start + frame_lens[damaged] / 2] ^= 1;
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        assert!(decoder.next_part().unwrap());
        assert_eq!(decoder.sample_format(), SampleFormat::I24);
        let (samples, error) = decode_part(&mut decoder);
        match damaged {
            0 | 1 => assert!(samples == expected && error.is_none()),
            2 => assert!(samples == expected[32..] && error.is_none()),
            _ => {
                assert!(samples == expected[..32]);
                assert!(matches!(error, Some(DecodeError::InvalidData(_))));
            }
        }
    }
}

/// The last frame of a part is missing, which changes no other part.
#[test]
fn missing_frame() {
    let parts = [FIRST, OTHERS[2]];
    let mut frames = fixed_frames(&parts);
    frames.remove(1);
    let file = file([16; 2], 1, 8, 80, &frames);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let (samples, error) = decode_part(&mut decoder);
    assert!(samples == parts[0].expected()[..16]);
    assert!(matches!(
        error,
        Some(DecodeError::InvalidData("a frame has the wrong position"))
    ));
    assert!(decoder.next_part().unwrap());
    assert_parts(&mut decoder, &parts[1..]);
}

/// The end of the file is missing, whose position is relative to the part.
#[test]
fn incomplete_part() {
    let parts = [FIRST, OTHERS[2]];
    let file = fixed_file(&parts);
    let mut decoder = Decoder::new(SliceReader::new(&file[..file.len() - 1])).unwrap();
    assert!(decoder.next_part().unwrap());
    let (samples, error) = decode_part(&mut decoder);
    assert!(samples == parts[1].expected()[..64]);
    let Some(DecodeError::UnexpectedEnd { expected, found }) = error else {
        panic!("{error:?}");
    };
    assert_eq!((expected, found), (Frame::new(48), Frame::new(32)));
}

/// The speaker mask of the file is that of the parts with the same number of channels.
#[test]
fn channel_maps() {
    let mut file = fixed_file(&[FIRST, OTHERS[0], FIRST]);
    let field = b"WAVEFORMATEXTENSIBLE_CHANNEL_MASK=0x8";
    let len = field.len() as u8;
    let mut comment = vec![0x84, 0, 0, len + 12, 0, 0, 0, 0, 1, 0, 0, 0, len, 0, 0, 0];
    comment.extend(field);
    file[4] = 0;
    file.splice(42..42, comment);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    for (speakers, has_next_part) in [
        (&[Speaker::LowFrequency][..], true),
        (&[Speaker::FrontLeft, Speaker::FrontRight], true),
        (&[Speaker::LowFrequency], false),
    ] {
        let ChannelMap::Speakers(found) = decoder.spec().channels else {
            panic!("{:?}", decoder.spec());
        };
        assert_eq!(found.as_slice(), speakers);
        assert_eq!(decoder.next_part().unwrap(), has_next_part);
    }
}
