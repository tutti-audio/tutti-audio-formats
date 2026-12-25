//! Tests of Layers I and II, with files of encoders and with frames that have random contents.
//!
//! The expected samples of the frames are the output of FFmpeg 8.1.3.

use std::f64::consts::TAU;

use tutti_buffers::ChannelCount;
use tutti_mp3::{DecodeError, Decoder, SliceReader};
use tutti_units::Frame;

use crate::frame::{BitWriter, Format, Random, update_checksum};
use crate::parts::{assert_parts, id3_tags};
use crate::{STEREO, assert_seeking_is_exact, assert_similar, decode, decode_with};

/// Files with a sine wave at 440 Hz. TwoLAME 0.4.0 created the first two: 44.1 kHz, and 48 kHz with
/// checksums and joint stereo in the last frame. FFmpeg created the last one, with 24 kHz.
const STEREO_FILE: &[u8] = include_bytes!("../data/layer_2_stereo.mp2");
const JOINT_FILE: &[u8] = include_bytes!("../data/layer_2_joint.mp2");
const LOW_RATE_FILE: &[u8] = include_bytes!("../data/layer_2_low_rate.mp2");

/// The channels of the frames that a test creates.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Mono,
    Stereo,
    /// The upper subbands have the same samples, starting with this one.
    Joint(usize),
}

/// The properties of the frames that a test creates.
#[derive(Clone, Copy, Debug)]
struct LayerFormat {
    layer: u8,
    /// 1 for MPEG-1, or 2 for MPEG-2.
    version: u8,
    /// The index and the number of hertz.
    sample_rate: (u8, usize),
    /// The index and the number of kilobits per second.
    bit_rate: (u8, usize),
    mode: Mode,
    has_checksum: bool,
    /// The subbands: their number, the size of an index in bits, and the numbers of levels.
    subbands: &'static [(usize, u32, &'static [u32])],
}

const LOW: &[u32] = &[
    0, 3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535,
];
const MIDDLE: &[u32] = &[
    0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 65535,
];
const HIGH: &[u32] = &[0, 3, 5, 7, 9, 15, 31, 65535];
const HIGHEST: &[u32] = &[0, 3, 5, 65535];
const LOW_BIT_RATE: &[u32] = &[
    0, 3, 5, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767,
];

const LOW_SAMPLE_RATE: &[u32] = &[
    0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383,
];
const LOW_SAMPLE_RATE_HIGH: &[u32] = &[0, 3, 5, 9];
const LOW_BIT_RATE_HIGH: &[u32] = &[0, 3, 5, 9, 15, 31, 63, 127];
const LAYER_1_LEVELS: &[u32] = LOW.split_at(15).0;

const LAYER_1: LayerFormat = LayerFormat {
    layer: 1,
    version: 1,
    sample_rate: (0, 44_100),
    bit_rate: (12, 384),
    mode: Mode::Stereo,
    has_checksum: false,
    subbands: &[(32, 4, LAYER_1_LEVELS)],
};
const LAYER_2: LayerFormat = LayerFormat {
    layer: 2,
    bit_rate: (14, 384),
    subbands: &[(3, 4, LOW), (8, 4, MIDDLE), (12, 3, HIGH), (7, 2, HIGHEST)],
    ..LAYER_1
};

impl LayerFormat {
    fn sample_count(&self) -> usize {
        if self.layer == 1 { 384 } else { 1152 }
    }

    fn frame_len(&self) -> usize {
        let slot_len = if self.layer == 1 { 4 } else { 1 };
        let slots = self.sample_count() / 8 / slot_len * self.bit_rate.1 * 1000;
        slots / self.sample_rate.1 * slot_len
    }

    fn channel_count(&self) -> usize {
        if self.mode == Mode::Mono { 1 } else { 2 }
    }

    /// Returns the number of channels with their own samples in a subband.
    fn separate_count(&self, subband: usize) -> usize {
        match self.mode {
            Mode::Joint(start) if subband >= start => 1,
            _ => self.channel_count(),
        }
    }

    /// Returns a frame whose bit allocation, scale factors and samples are random.
    fn random_frame(&self, random: &mut Random) -> Vec<u8> {
        let mode = match self.mode {
            Mode::Stereo => 0,
            Mode::Joint(start) => 0x40 | ((start / 4 - 1) as u8) << 4,
            Mode::Mono => 0xC0,
        };
        let version = if self.version == 1 { 3 } else { 2 };
        let mut frame = vec![
            0xFF,
            0xE0 | version << 3 | (4 - self.layer) << 1 | u8::from(!self.has_checksum),
            self.bit_rate.0 << 4 | self.sample_rate.0 << 2,
            mode,
        ];
        frame.extend(vec![0; if self.has_checksum { 2 } else { 0 }]);
        let part_count = self.sample_count() / 384;
        let bits = &mut BitWriter::default();

        // The allocation, which is limited by the size of the frame. The sizes include the scale
        // factors.
        let subbands = self
            .subbands
            .iter()
            .flat_map(|&(len, index_bits, level_counts)| vec![(index_bits, level_counts); len]);
        let mut free_bits = (self.frame_len() - frame.len()) * 8 - 300;
        let mut level_counts = Vec::new();
        for (subband, (index_bits, choices)) in subbands.enumerate() {
            let mut channels = [0; 2];
            for level_count in &mut channels[..self.separate_count(subband)] {
                let mut index = random.below(choices.len() as u32) as usize;
                let len = |index: usize| {
                    let bits = (choices[index] + 1).ilog2() as usize;
                    50 + bits.max(2) * 12 * part_count
                };
                if index > 0 && len(index) > free_bits {
                    index = 0;
                }
                if index > 0 {
                    free_bits -= len(index);
                }
                bits.write(index as u32, index_bits);
                *level_count = choices[index];
            }
            if self.separate_count(subband) < self.channel_count() {
                channels[1] = channels[0];
            }
            level_counts.push(channels);
        }

        let mut factor_counts = Vec::new();
        for level_count in level_counts.as_flattened() {
            let mut factor_count = usize::from(*level_count > 0);
            if self.layer == 2 && *level_count > 0 {
                let selection = random.below(4);
                bits.write(selection, 2);
                factor_count = [3, 2, 1, 2][selection as usize];
            }
            factor_counts.push(factor_count);
        }
        let checksum_bits = bits.len;
        for _ in 0..factor_counts.iter().sum::<usize>() {
            // The levels are similar, so that an error in any subband is larger than the tolerance.
            bits.write(8 + random.below(6), 6);
        }

        let group_len = if self.layer == 1 { 1 } else { 3 };
        for _ in 0..self.sample_count() / 32 / group_len {
            for (subband, channels) in level_counts.iter().enumerate() {
                for &level_count in &channels[..self.separate_count(subband)] {
                    let code_bits = match level_count {
                        0 => continue,
                        3 => 5,
                        5 => 7,
                        9 => 10,
                        _ => 0,
                    };
                    if self.layer == 2 && code_bits > 0 {
                        bits.write(random.below(level_count.pow(3)), code_bits);
                        continue;
                    }
                    for _ in 0..group_len {
                        bits.write(random.below(level_count), (level_count + 1).ilog2());
                    }
                }
            }
        }
        frame.extend_from_slice(&bits.bytes);
        assert!(frame.len() <= self.frame_len());
        frame.resize(self.frame_len(), 0);
        if self.has_checksum {
            update_checksum(&mut frame, checksum_bits);
        }
        frame
    }

    fn random_file(&self) -> Vec<u8> {
        let mut random = Random(5);
        let frame_count = 3 * 1152 / self.sample_count();
        (0..frame_count)
            .flat_map(|_| self.random_frame(&mut random))
            .collect()
    }
}

macro_rules! test_formats {
    ($($name:ident: $format:expr,)*) => {
        $(
            #[test]
            fn $name() {
                let file = $format.random_file();
                let samples = decode(&file);
                let expected = include_bytes!(concat!("../data/", stringify!($name), ".f32"));
                let expected = expected.as_chunks().0;
                let expected: Vec<_> = expected.iter().map(|&bytes| f32::from_le_bytes(bytes)).collect();
                assert_similar(&samples, &expected, 1e-5);
                assert_seeking_is_exact(&file, (0..4000).step_by(97));
            }
        )*
    };
}

test_formats! {
    layer_1: LayerFormat { has_checksum: true, ..LAYER_1 },
    layer_1_joint: LayerFormat { sample_rate: (2, 32_000), mode: Mode::Joint(8), has_checksum: true, ..LAYER_1 },
    layer_1_second_version: LayerFormat {
        version: 2,
        sample_rate: (0, 22_050),
        bit_rate: (14, 256),
        mode: Mode::Mono,
        ..LAYER_1
    },
    layer_2: LayerFormat { has_checksum: true, ..LAYER_2 },
    layer_2_joint: LayerFormat { sample_rate: (2, 32_000), mode: Mode::Joint(16), ..LAYER_2 },
    layer_2_narrow: LayerFormat {
        bit_rate: (9, 160),
        subbands: &[(3, 4, LOW), (8, 4, MIDDLE), (12, 3, HIGH), (4, 2, HIGHEST)],
        ..LAYER_2
    },
    layer_2_48_khz: LayerFormat {
        sample_rate: (1, 48_000),
        mode: Mode::Joint(4),
        has_checksum: true,
        subbands: &[(3, 4, LOW), (8, 4, MIDDLE), (12, 3, HIGH), (4, 2, HIGHEST)],
        ..LAYER_2
    },
    layer_2_low_bit_rate: LayerFormat {
        bit_rate: (2, 48),
        mode: Mode::Mono,
        has_checksum: true,
        subbands: &[(2, 4, LOW_BIT_RATE), (6, 3, LOW_BIT_RATE_HIGH)],
        ..LAYER_2
    },
    layer_2_low_bit_rate_32_khz: LayerFormat {
        sample_rate: (2, 32_000),
        bit_rate: (6, 96),
        subbands: &[(2, 4, LOW_BIT_RATE), (10, 3, LOW_BIT_RATE_HIGH)],
        ..LAYER_2
    },
    layer_2_second_version: LayerFormat {
        version: 2,
        sample_rate: (1, 24_000),
        bit_rate: (14, 160),
        mode: Mode::Joint(12),
        has_checksum: true,
        subbands: &[(4, 4, LOW_SAMPLE_RATE), (7, 3, LOW_BIT_RATE_HIGH), (19, 2, LOW_SAMPLE_RATE_HIGH)],
        ..LAYER_2
    },
}

/// Asserts that the samples are a sine wave at 440 Hz with any phase, except at both ends.
#[track_caller]
fn assert_sine_wave(samples: &[f32], sample_rate: f64, expected_level: f64, max_noise: f64) {
    let samples = &samples[2000..samples.len() - 2000];
    let step = TAU * 440.0 / sample_rate;
    let sum = |wave: fn(f64) -> f64| {
        let products = samples.iter().enumerate();
        let products = products.map(|(time, &sample)| f64::from(sample) * wave(step * time as f64));
        products.sum::<f64>() * 2.0 / samples.len() as f64
    };
    let (sine, cosine) = (sum(f64::sin), sum(f64::cos));
    let level = sine.hypot(cosine);
    assert!((level - expected_level).abs() < 0.002, "{level}");
    let squares = samples.iter().enumerate().map(|(time, &sample)| {
        let phase = step * time as f64;
        (f64::from(sample) - sine * phase.sin() - cosine * phase.cos()).powi(2)
    });
    let noise = (squares.sum::<f64>() / samples.len() as f64).sqrt();
    assert!(noise < max_noise, "{noise}");
}

#[test]
fn files_of_encoders() {
    for (file, sample_rate, channel_count, mp3_frames, max_noise) in [
        (STEREO_FILE, 44_100.0, 2, 16, 2e-5),
        (JOINT_FILE, 48_000.0, 2, 12, 5e-5),
        // The encoder of FFmpeg is less exact.
        (LOW_RATE_FILE, 24_000.0, 1, 13, 5e-3),
    ] {
        let decoder = Decoder::new(SliceReader::new(file)).unwrap();
        assert_eq!(decoder.spec().sample_rate.get(), sample_rate);
        let channels = decoder.spec().channels.channels();
        assert_eq!(channels, ChannelCount::from_count(channel_count));
        assert_eq!(decoder.frames(), Some(Frame::new(mp3_frames * 1152)));
        let samples = decode(file);
        // The level of the signal that FFmpeg created, whose energy is divided by the channels.
        let level = 0.125 / f64::from(channel_count).sqrt();
        for channel in 0..channels.count() {
            let channel = samples.iter().skip(channel).step_by(channels.count());
            assert_sine_wave(
                &channel.copied().collect::<Vec<_>>(),
                sample_rate,
                level,
                max_noise,
            );
        }
        assert_seeking_is_exact(file, (0..mp3_frames * 1152 + 10).step_by(1151));
    }
}

/// Every bit of the bit allocation and the selection of the scale factors has a checksum.
#[test]
fn checksums() {
    for format in [LAYER_1, LAYER_2] {
        let format = LayerFormat {
            has_checksum: true,
            ..format
        };
        let file = format.random_file();
        // Layer I has 256 bits for the allocation. Layer II has at least 188, and 1 selection.
        let checked_bits = if format.layer == 1 { 256 } else { 190 };
        for bit in (0..checked_bits).step_by(7) {
            let mut file = file.clone();
            let start = format.frame_len() + 6;
            file[start + bit / 8] ^= 0x80 >> (bit % 8);
            let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
            let (samples, error) = decode_with(&mut decoder, 1000);
            assert_eq!(samples.len(), 2 * format.sample_count());
            assert!(matches!(
                error,
                Some(DecodeError::InvalidData("a frame has the wrong checksum"))
            ));
        }
        // The checksum does not contain the samples.
        let mut file = file;
        let end = format.frame_len() / 2;
        file[end] ^= 1;
        assert_eq!(decode(&file).len(), 2 * 3 * 1152);
    }
}

/// Returns the error of a file with one frame, whose bits after the header are all ones.
fn error_of_ones(format: LayerFormat, len: usize) -> &'static str {
    let mut frame = format.random_frame(&mut Random(1));
    frame[4..].fill(0);
    frame[4..4 + len].fill(0xFF);
    let mut decoder = Decoder::new(SliceReader::new(&frame)).unwrap();
    match decode_with(&mut decoder, 1000) {
        (samples, Some(DecodeError::InvalidData(reason))) if samples.is_empty() => reason,
        result => panic!("{result:?}"),
    }
}

#[test]
fn invalid_frames() {
    // The last index of an allocation in Layer I is not allowed.
    let message = "a frame has an invalid bit allocation";
    assert_eq!(error_of_ones(LAYER_1, 1), message);
    // The ones are the allocation of all subbands (94 bits for each channel), the selection of the
    // scale factors and the first of them, which is reserved.
    let message = "a frame has an invalid scale factor";
    assert_eq!(error_of_ones(LAYER_2, 60), message);

    // A mono frame where only the first subband has samples, with 3 levels.
    let format = LayerFormat {
        mode: Mode::Mono,
        ..LAYER_2
    };
    let mut bits = BitWriter::default();
    bits.write(1, 4);
    bits.write(0, 30);
    bits.write(0, 32);
    bits.write(0, 28);
    // One scale factor for the frame.
    bits.write(2, 2);
    bits.write(3, 6);
    let mut frame = format.random_frame(&mut Random(1));
    frame[4..].fill(0);
    let valid_len = bits.len;
    for (code, is_valid) in [(26, true), (27, false)] {
        let mut bits = BitWriter {
            bytes: bits.bytes.clone(),
            len: valid_len,
        };
        bits.write(code, 5);
        frame[4..4 + bits.bytes.len()].copy_from_slice(&bits.bytes);
        let mut decoder = Decoder::new(SliceReader::new(&frame)).unwrap();
        let (samples, error) = decode_with(&mut decoder, 1000);
        assert_eq!(samples.len() == 1152, is_valid);
        match error {
            None => assert!(is_valid),
            Some(DecodeError::InvalidData("a frame has an invalid sample")) if !is_valid => {}
            error => panic!("{error:?}"),
        }
    }

    // All samples have 15 bits, which are more than the frame has.
    let mut frame = LAYER_1.random_frame(&mut Random(1));
    frame[4..].fill(0);
    frame[4..36].fill(0xEE);
    let mut decoder = Decoder::new(SliceReader::new(&frame)).unwrap();
    let (samples, error) = decode_with(&mut decoder, 1000);
    assert!(samples.is_empty());
    assert!(matches!(
        error,
        Some(DecodeError::InvalidData(
            "the samples of a frame are incomplete"
        ))
    ));
}

/// The headers do not state the bit rate. The samples are the same as with the highest one.
#[test]
fn free_format() {
    for format in [LAYER_1, LAYER_2] {
        let expected = format.random_file();
        let mut file = expected.clone();
        for frame in file.chunks_mut(format.frame_len()) {
            frame[2] &= 0x0F;
        }
        assert!(decode(&file) == decode(&expected));
    }
}

/// Frames with padding are larger by one slot, which has 4 bytes in Layer I.
#[test]
fn padding() {
    for (format, slot_len) in [(LAYER_1, 4), (LAYER_2, 1)] {
        let expected = format.random_file();
        let mut file = Vec::new();
        for (index, frame) in expected.chunks(format.frame_len()).enumerate() {
            let start = file.len();
            file.extend_from_slice(frame);
            if index % 3 != 1 {
                file[start + 2] |= 2;
                file.resize(file.len() + slot_len, 0);
            }
        }
        assert!(decode(&file) == decode(&expected));
    }
}

/// Another layer is another part.
#[test]
fn parts_with_different_layers() {
    let files = [
        LAYER_1.random_file(),
        LAYER_2.random_file(),
        Format::DEFAULT.random_file(3),
        LAYER_1.random_file(),
        STEREO.to_vec(),
    ];
    let file = files.concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    for (index, part) in files.iter().enumerate() {
        let (samples, error) = decode_with(&mut decoder, 1000);
        assert!(samples == decode(part), "part {index}");
        let has_next_part = index + 1 < files.len();
        assert_eq!(matches!(error, Some(DecodeError::PartEnd)), has_next_part);
        assert_eq!(decoder.next_part().unwrap(), has_next_part);
    }
}

/// MPEG-2.5 only extends Layer III.
#[test]
fn layers_of_the_extension() {
    for format in [LAYER_1, LAYER_2] {
        let mut file = format.random_file();
        for frame in file.chunks_mut(format.frame_len()) {
            frame[1] &= 0xE7;
            // The size of the frames does not depend on the version.
            frame[2] &= 0x0F;
        }
        assert!(matches!(
            Decoder::new(SliceReader::new(&file)),
            Err(DecodeError::NotMp3)
        ));
    }
}

/// A file or a part can have only one frame, also if its header looks like a byte order mark.
#[test]
fn single_frames() {
    let with_checksum = LayerFormat {
        has_checksum: true,
        ..LAYER_1
    };
    assert_eq!(
        with_checksum.random_frame(&mut Random(1))[..2],
        [0xFF, 0xFE]
    );
    let (tag, _) = id3_tags(b'a');
    for format in [LAYER_1, LAYER_2, with_checksum] {
        let frame = format.random_frame(&mut Random(1));
        let expected = decode(&frame);
        assert_eq!(expected.len(), 2 * format.sample_count());
        assert!(decode(&[&frame[..], &[0; 100]].concat()) == expected);
        assert_parts(&[&frame[..], STEREO].concat(), &[&frame, STEREO]);
        assert_parts(&[&frame, &tag, STEREO].concat(), &[&frame, STEREO]);
        assert_parts(
            &[STEREO, &frame, STEREO].concat(),
            &[STEREO, &frame, STEREO],
        );
        if format.has_checksum {
            // The checksum contains the bit rate.
            continue;
        }
        let mut free_format = frame;
        free_format[2] &= 0x0F;
        assert!(decode(&free_format) == expected);
        assert_parts(
            &[STEREO, &tag, &[0; 5], &free_format].concat(),
            &[STEREO, &free_format],
        );
    }
}

/// The byte order mark of UTF-16 is also a valid header of Layer I.
#[test]
fn text_file() {
    for text in ["Text in UTF-16, ".repeat(100), "\n0".to_owned()] {
        let units = "\u{FEFF}".encode_utf16().chain(text.encode_utf16());
        let file: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
        assert_eq!(file[..2], [0xFF, 0xFE]);
        assert!(matches!(
            Decoder::new(SliceReader::new(&file)),
            Err(DecodeError::NotMp3)
        ));
    }
}

/// The sizes of frames without audio at each bit rate.
#[test]
fn bit_rates() {
    let formats = [LAYER_1, LAYER_2].map(|format| {
        // The smallest frames only have space for one channel.
        let format = LayerFormat {
            mode: Mode::Mono,
            ..format
        };
        let second_version = LayerFormat {
            version: 2,
            sample_rate: (0, 22_050),
            ..format
        };
        [format, second_version]
    });
    // ISO/IEC 11172-3, 2.4.2.3, and ISO/IEC 13818-3, 2.4.2.3, in kbit/s.
    let bit_rates: [[usize; 14]; 4] = [
        [
            32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
        ],
        [
            32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
        ],
        [
            32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
        ],
        [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    ];
    for (format, bit_rates) in formats.into_iter().flatten().zip(bit_rates) {
        for (index, bit_rate) in (1..).zip(bit_rates) {
            let mut frame = format.random_frame(&mut Random(1));
            frame.truncate(4);
            frame[2] = index << 4 | frame[2] & 0x0F;
            let format = LayerFormat {
                bit_rate: (index, bit_rate),
                ..format
            };
            frame.resize(format.frame_len(), 0);
            let samples = decode(&frame.repeat(3));
            assert_eq!(samples.len(), 3 * format.sample_count(), "{bit_rate}");
            assert!(samples.iter().all(|&sample| sample == 0.0));
        }
    }
}
