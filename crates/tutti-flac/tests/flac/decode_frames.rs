//! Tests that frames are decoded according to RFC 9639.

use md5::{Digest, Md5};
use tutti_buffers::{InterleavedMut, Sample, SampleFormat};
use tutti_flac::{DecodeError, Decoder, SliceReader, decode};
use tutti_units::Frame;

use crate::interleave;

/// The files of appendix D. The checksum of the samples is in the header.
const EXAMPLE_1: &str = "
    664c6143 80000022 10001000 00000f00 000f0ac4 42f00000 00013e84 b41807dc 69030758 6a3dad1a
    2e0ffff8 69180000 bf0358fd 03128baa 9a";
const EXAMPLE_2: &str = "
    664c6143 00000022 00100010 00001700 00440ac4 42f00000 0013d5b0 564975e9 8b8d8b93 0422757b
    81030300 00120000 00000000 00000000 00000000 00000010 0400003a 20000000 72656665 72656e63
    65206c69 62464c41 4320312e 332e3320 32303139 30383034 01000000 0e000000 5449544c 453dd7a9
    d79cd795 d79d8100 00060000 00000000 fff86998 000f9912 08670162 3d144299 8f5df70d 6fe00c17
    caeb2100 0ee7a77a 24a1590c 1217b603 097b784f aa9a33d2 85e070ad 5b1b4851 b4010d99 d2cd1a68
    f1e6b810 fff86918 0102a402 c382c40b c14a03ee 48dd03b6 7c1330";
const EXAMPLE_3: &str = "
    664c6143 80000022 10001000 00001f00 001f07d0 00700000 0018f8f9 e396f5cb cfc6dc80 7f997790
    6b32fff8 68020017 e944004f 6f313d10 47d227cb 6d090831 452bdc28 22228057 a3";

fn from_hex(text: &str) -> Vec<u8> {
    let digits: Vec<char> = text.split_whitespace().flat_map(str::chars).collect();
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(&String::from_iter(pair), 16).unwrap())
        .collect()
}

#[test]
fn specification_examples() {
    for (example, frames) in [(EXAMPLE_1, 1), (EXAMPLE_2, 19), (EXAMPLE_3, 24)] {
        let file = from_hex(example);
        let audio = decode(&file).unwrap();
        assert_eq!(audio.frames().get(), frames);
        let bytes: Vec<u8> = match audio.format() {
            SampleFormat::I8 => interleave(&audio.into_audio_buf::<i8>())
                .into_iter()
                .flat_map(i8::to_le_bytes)
                .collect(),
            _ => interleave(&audio.into_audio_buf::<i16>())
                .into_iter()
                .flat_map(i16::to_le_bytes)
                .collect(),
        };
        assert_eq!(Md5::digest(bytes)[..], file[26..42]);
    }
    let audio = decode(&from_hex(EXAMPLE_1)).unwrap();
    assert_eq!(interleave(&audio.into_audio_buf::<i16>()), [25588, 10416]);
}

/// Writes numbers with any number of bits.
#[derive(Clone, Default)]
pub(crate) struct BitWriter(Vec<bool>);

impl BitWriter {
    fn write(&mut self, value: i64, bits: u32) -> &mut Self {
        self.0
            .extend((0..bits).rev().map(|bit| value >> bit & 1 == 1));
        self
    }

    fn write_unary(&mut self, value: u32) -> &mut Self {
        self.0.extend((0..value).map(|_| false));
        self.write(1, 1)
    }

    fn write_rice(&mut self, residual: i64, parameter: u32) -> &mut Self {
        let folded = residual << 1 ^ residual >> 63;
        self.write_unary((folded >> parameter) as u32)
            .write(folded, parameter)
    }

    fn to_bytes(&self) -> Vec<u8> {
        self.0
            .chunks(8)
            .map(|bits| {
                let byte = bits.iter().fold(0, |byte, &bit| byte << 1 | u8::from(bit));
                byte << (8 - bits.len())
            })
            .collect()
    }
}

pub(crate) fn crc(bytes: &[u8], bits: u32, polynomial: u32) -> u32 {
    let crc = bytes.iter().fold(0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte) << (bits - 8), |crc, _| {
            crc << 1
                ^ if crc >> (bits - 1) & 1 == 1 {
                    polynomial
                } else {
                    0
                }
        })
    });
    crc & ((1 << bits) - 1)
}

/// The properties of a frame that a test creates.
#[derive(Clone, Copy)]
pub(crate) struct FrameFields {
    /// Whether the frame is marked as one of different sizes.
    pub(crate) is_variable: bool,
    /// The frame number or the sample number, which must be less than 128.
    pub(crate) number: u8,
    pub(crate) block_size: u16,
    /// The value of the channels bits (table 16).
    pub(crate) channels: u8,
}

/// Returns a frame with the bit depth of the file.
pub(crate) fn frame(fields: FrameFields, write_subframes: impl FnOnce(&mut BitWriter)) -> Vec<u8> {
    let mut frame = vec![0xFF, 0xF8 | u8::from(fields.is_variable), 0x70];
    frame.extend([fields.channels << 4, fields.number]);
    frame.extend((fields.block_size - 1).to_be_bytes());
    frame.push(crc(&frame, 8, 0x07) as u8);
    let mut subframes = BitWriter::default();
    write_subframes(&mut subframes);
    frame.extend(subframes.to_bytes());
    let checksum = crc(&frame, 16, 0x8005) as u16;
    frame.extend(checksum.to_be_bytes());
    frame
}

/// Changes the codes of the sample rate (table 15) and the bit depth (table 17) in a frame.
pub(crate) fn with_codes(mut frame: Vec<u8>, sample_rate: u8, bits_per_sample: u8) -> Vec<u8> {
    frame[2] = 0x70 | sample_rate;
    frame[3] = frame[3] & 0xF0 | bits_per_sample << 1;
    frame[7] = crc(&frame[..7], 8, 0x07) as u8;
    let len = frame.len() - 2;
    let checksum = crc(&frame[..len], 16, 0x8005) as u16;
    frame[len..].copy_from_slice(&checksum.to_be_bytes());
    frame
}

/// Returns a file at 48 kHz with the given range of block sizes.
pub(crate) fn file(
    block_sizes: [u16; 2],
    channel_count: u8,
    bits_per_sample: u8,
    length: u64,
    frames: &[Vec<u8>],
) -> Vec<u8> {
    let mut file = b"fLaC\x80\0\0\x22".to_vec();
    file.extend(block_sizes.iter().flat_map(|size| size.to_be_bytes()));
    file.extend([0; 6]);
    let packed = 48_000 << 44
        | u64::from(channel_count - 1) << 41
        | u64::from(bits_per_sample - 1) << 36
        | length;
    file.extend(packed.to_be_bytes());
    file.extend([0; 16]);
    file.extend(frames.concat());
    file
}

pub(crate) fn write_verbatim(bits: &mut BitWriter, samples: &[i64], bits_per_sample: u32) {
    bits.write(0b0000_0010, 8);
    for &sample in samples {
        bits.write(sample, bits_per_sample);
    }
}

fn decode_as<S: Sample>(file: &[u8]) -> Vec<S> {
    interleave(&decode(file).unwrap().into_audio_buf::<S>())
}

/// The differences of 32-bit samples have 33 bits.
#[test]
fn stereo_coding() {
    let signal = [
        (i32::MIN, i32::MAX),
        (i32::MAX, i32::MIN),
        (i32::MIN, i32::MIN),
        (0, -1),
        (-1, 0),
        (-3, 4),
        (7, 7),
    ];
    let expected: Vec<i32> = signal.iter().flat_map(|&(l, r)| [l, r]).collect();
    let pairs = signal.map(|(left, right)| (i64::from(left), i64::from(right)));
    let left = pairs.map(|(left, _)| left);
    let right = pairs.map(|(_, right)| right);
    let side = pairs.map(|(left, right)| left - right);
    let mid = pairs.map(|(left, right)| (left + right) >> 1);
    for (channels, first, second) in [
        (0b0001, (left, 32), (right, 32)),
        (0b1000, (left, 32), (side, 33)),
        (0b1001, (side, 33), (right, 32)),
        (0b1010, (mid, 32), (side, 33)),
    ] {
        let fields = FrameFields {
            is_variable: false,
            number: 0,
            block_size: 7,
            channels,
        };
        let frame = frame(fields, |bits| {
            write_verbatim(bits, &first.0, first.1);
            write_verbatim(bits, &second.0, second.1);
        });
        assert_eq!(
            decode_as::<i32>(&file([16; 2], 2, 32, 7, &[frame])),
            expected
        );
    }
}

/// Uses the highest order, parameters with 5 bits, an empty escaped partition and wasted bits.
#[test]
fn linear_prediction() {
    const ORDER: usize = 32;
    const SHIFT: u32 = 3;
    let mut coefficients = [0i64; ORDER];
    (coefficients[0], coefficients[1], coefficients[ORDER - 1]) = (2, -1, 1);
    let mut signal: Vec<i64> = (0..128).map(|i| (i * i * 77) % 30_011 - 15_000).collect();
    let mut residuals = vec![0; signal.len()];
    for index in ORDER..signal.len() {
        let sum: i64 = (0..ORDER)
            .map(|lag| signal[index - 1 - lag] * coefficients[lag])
            .sum();
        // The residuals of the last partition are zero.
        if index >= 96 {
            signal[index] = sum >> SHIFT;
        }
        residuals[index] = signal[index] - (sum >> SHIFT);
    }

    let fields = FrameFields {
        is_variable: false,
        number: 0,
        block_size: 128,
        channels: 0,
    };
    let frame = frame(fields, |bits| {
        bits.write(0b0111_1111, 8).write_unary(3); // Order 32, with 4 wasted bits.
        for &sample in &signal[..ORDER] {
            bits.write(sample, 28);
        }
        bits.write(6 - 1, 4).write(SHIFT.into(), 5);
        for &coefficient in &coefficients {
            bits.write(coefficient, 6);
        }
        bits.write(0b01, 2).write(2, 4); // Four partitions of 32 samples.
        bits.write(0, 5); // The first partition only has samples that are not predicted.
        for (partition, parameter) in residuals[32..96].chunks(32).zip([18, 10]) {
            bits.write(parameter.into(), 5);
            for &residual in partition {
                bits.write_rice(residual, parameter);
            }
        }
        bits.write(0b11111, 5).write(0, 5);
    });
    let expected: Vec<i32> = signal.iter().map(|&sample| (sample << 4) as i32).collect();
    assert_eq!(
        decode_as::<i32>(&file([128; 2], 1, 32, 128, &[frame])),
        expected
    );
}

/// Frames of different sizes store the position of their first sample. Before 2007, they were not
/// marked, and only the header of the file shows that the size is not fixed.
#[test]
fn variable_block_size() {
    let sizes = [16u16, 40, 17, 3];
    for is_variable in [true, false] {
        let mut start = 0;
        let frames = sizes.map(|block_size| {
            let fields = FrameFields {
                is_variable,
                number: start,
                block_size,
                channels: 0,
            };
            let samples: Vec<i64> = (start.into()..).take(block_size.into()).collect();
            start += block_size as u8;
            frame(fields, |bits| write_verbatim(bits, &samples, 8))
        });
        let file = file([16, 40], 1, 8, start.into(), &frames);
        let expected: Vec<i8> = (0..start.cast_signed()).collect();
        assert_eq!(decode_as::<i8>(&file), expected);

        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        for position in (0..usize::from(start)).rev() {
            decoder.seek(Frame::new(position as u64)).unwrap();
            let mut samples = vec![0i8; expected.len() - position];
            decoder.decode(InterleavedMut::mono(&mut samples)).unwrap();
            assert_eq!(samples, expected[position..]);
        }
    }
}

/// Returns the error for a file with two frames of 16 samples.
fn error_of(fields: [FrameFields; 2], length: u64) -> Option<&'static str> {
    let frames = fields.map(|fields| {
        let channel_count = if fields.channels < 8 {
            fields.channels + 1
        } else {
            2
        };
        frame(fields, |bits| {
            for _ in 0..channel_count {
                write_verbatim(bits, &[1; 16], 8);
            }
        })
    });
    match decode(&file([16; 2], 1, 8, length, &frames)) {
        Ok(_) => None,
        Err(DecodeError::InvalidData(reason)) => Some(reason),
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn contradictory_files() {
    let first = FrameFields {
        is_variable: false,
        number: 0,
        block_size: 16,
        channels: 0,
    };
    let second = FrameFields { number: 1, ..first };
    assert_eq!(error_of([first, second], 32), None);
    assert_eq!(error_of([first, second], 0), None, "an unknown length");
    let error = error_of([first, second], 16).unwrap();
    assert_eq!(error, "the file has more frames than its metadata states");
    let error = error_of([first, second], 31).unwrap();
    assert_eq!(error, "a frame ends after the length of the file");
    let missing = FrameFields { number: 2, ..first };
    let error = error_of([first, missing], 48).unwrap();
    assert_eq!(error, "a frame has the wrong position");
    let stereo = FrameFields {
        channels: 1,
        ..second
    };
    let missing = FrameFields {
        number: 2,
        ..stereo
    };
    let error = error_of([first, missing], 48).unwrap();
    assert_eq!(error, "a frame has the wrong position");
}

/// The samples after the fixed block size would be those of the next frame. Decoding from the start
/// and seeking would then return different ones.
#[test]
fn larger_than_fixed_block_size() {
    let frames = [16u16, 24, 16].map(|block_size| (block_size, vec![1; block_size.into()]));
    let mut number = 0;
    let frames = frames.map(|(block_size, samples)| {
        let fields = FrameFields {
            is_variable: false,
            number,
            block_size,
            channels: 0,
        };
        number += 1;
        frame(fields, |bits| write_verbatim(bits, &samples, 8))
    });
    let file = file([16; 2], 1, 8, 48, &frames);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let mut samples = [0i8; 16];
    decoder.decode(InterleavedMut::mono(&mut samples)).unwrap();
    assert_eq!(samples, [1; 16]);
    for _ in 0..2 {
        let error = decoder.decode(InterleavedMut::mono(&mut samples));
        assert!(matches!(
            error,
            Err(DecodeError::InvalidData(
                "a frame is larger than the fixed block size"
            ))
        ));
        decoder.seek(Frame::new(16)).unwrap();
    }
}

/// A difference that is too large results in a sample that does not fit in the bit depth.
#[test]
fn sample_out_of_range() {
    let fields = FrameFields {
        is_variable: false,
        number: 0,
        block_size: 1,
        channels: 0b1000,
    };
    let frame = frame(fields, |bits| {
        write_verbatim(bits, &[127], 8);
        write_verbatim(bits, &[-1], 9);
    });
    assert!(matches!(
        decode(&file([16; 2], 2, 8, 1, &[frame])),
        Err(DecodeError::InvalidData("a sample has too many bits"))
    ));
}

const MONO_BLOCK: FrameFields = FrameFields {
    is_variable: false,
    number: 0,
    block_size: 16,
    channels: 0,
};

/// Decodes a file with one frame of 16 samples of 8 bits.
fn decode_subframe(write_subframe: impl FnOnce(&mut BitWriter)) -> Result<Vec<i8>, String> {
    let frame = frame(MONO_BLOCK, write_subframe);
    decode(&file([16; 2], 1, 8, 16, &[frame]))
        .map(|audio| interleave(&audio.into_audio_buf::<i8>()))
        .map_err(|error| error.to_string())
}

/// A poor choice of the Rice parameter results in a frame that is larger than its samples, and than
/// the number of bytes that the decoder reads at a time.
#[test]
fn frame_larger_than_uncompressed_samples() {
    let samples = [100i8, -100].repeat(1000);
    let fields = FrameFields {
        block_size: 2000,
        ..MONO_BLOCK
    };
    let frame = frame(fields, |bits| {
        bits.write(0b0001_0000, 8)
            .write(0, 2)
            .write(0, 4)
            .write(0, 4);
        for &sample in &samples {
            bits.write_rice(sample.into(), 0);
        }
    });
    assert!(frame.len() > 40_000);
    let file = file([2000; 2], 1, 8, 2000, &[frame]);
    assert_eq!(decode_as::<i8>(&file), samples);
}

#[test]
fn invalid_subframes() {
    let error = |write_subframe: fn(&mut BitWriter)| decode_subframe(write_subframe).unwrap_err();
    assert_eq!(
        error(|bits| {
            // Order 4, and eight partitions of 2 samples.
            bits.write(0b0001_1000, 8).write(0, 32);
            bits.write(0, 2).write(3, 4).write(0, 32);
        }),
        "the file is invalid: a residual has an invalid partition order"
    );
    assert_eq!(
        error(|bits| {
            bits.write(0b0100_0000, 8).write(0, 8);
            bits.write(0b1111, 4).write(0, 64);
        }),
        "the file is invalid: a predictor has a forbidden precision"
    );
    assert_eq!(
        error(|bits| {
            bits.write(0b0100_0000, 8).write(0, 8);
            bits.write(0, 4).write(-1, 5).write(0, 64);
        }),
        "the file is invalid: a predictor has a negative shift"
    );
}

#[test]
fn damaged_samples() {
    let mut frame = frame(MONO_BLOCK, |bits| write_verbatim(bits, &[1; 16], 8));
    frame[12] ^= 1;
    assert!(matches!(
        decode(&file([16; 2], 1, 8, 16, &[frame])),
        Err(DecodeError::InvalidData(
            "the checksum of a frame does not match"
        ))
    ));
}

/// Seeking finds the frames after a damaged first one, whose size is then unknown.
#[test]
fn seek_past_damaged_first_frame() {
    let mut frames = [(0, 16), (16, 16), (32, 16), (48, 48)].map(|(number, block_size)| {
        let fields = FrameFields {
            is_variable: true,
            number,
            block_size,
            ..MONO_BLOCK
        };
        let samples = vec![number.into(); block_size.into()];
        frame(fields, |bits| write_verbatim(bits, &samples, 8))
    });
    frames[0][0] = 0;
    let file = file([16, 48], 1, 8, 96, &frames);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    for (position, expected) in [(16, 16), (31, 16), (32, 32), (47, 32), (48, 48), (95, 48)] {
        let mut samples = [0i8; 1];
        decoder.seek(Frame::new(position)).unwrap();
        decoder.decode(InterleavedMut::mono(&mut samples)).unwrap();
        assert_eq!(samples, [expected], "frame {position}");
    }
}

/// Seeking finds the frames after a damaged one, also in a file too small for a binary search.
#[test]
fn seek_past_damaged_frame() {
    let mut frames: Vec<Vec<u8>> = (0..4)
        .map(|number| {
            let fields = FrameFields {
                number,
                ..MONO_BLOCK
            };
            frame(fields, |bits| write_verbatim(bits, &[number.into(); 16], 8))
        })
        .collect();
    frames[1][12] ^= 1;
    let file = file([16; 2], 1, 8, 64, &frames);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let mut decode_at = |position| {
        let mut samples = [0i8; 1];
        decoder.seek(Frame::new(position)).unwrap();
        let result = decoder.decode(InterleavedMut::mono(&mut samples));
        result.ok().map(|_| samples[0])
    };
    let decoded = [0, 15, 16, 31, 32, 47, 48, 63].map(&mut decode_at);
    let expected = [
        Some(0),
        Some(0),
        None,
        None,
        Some(2),
        Some(2),
        Some(3),
        Some(3),
    ];
    assert_eq!(decoded, expected);
}

/// The samples of a frame contain another valid frame.
#[test]
fn seek_to_frame_with_embedded_frame() {
    const BLOCK_SIZE: u16 = 20_000;
    let fields = |number| FrameFields {
        number,
        block_size: BLOCK_SIZE,
        ..MONO_BLOCK
    };
    let embedded = frame(fields(1), |bits| {
        bits.write(0, 8).write(99, 8);
    });
    let frames: Vec<Vec<u8>> = (0..5)
        .map(|number| {
            let mut samples = vec![i64::from(number) + 1; BLOCK_SIZE.into()];
            if number == 2 {
                for (sample, byte) in samples[15_000..].iter_mut().zip(&embedded) {
                    *sample = i64::from(byte.cast_signed());
                }
            }
            frame(fields(number), |bits| write_verbatim(bits, &samples, 8))
        })
        .collect();
    let file = file([BLOCK_SIZE; 2], 1, 8, 100_000, &frames);
    let samples = decode_as::<i8>(&file);
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    for position in (0..100_000).step_by(997) {
        let mut block = [0i8; 4];
        decoder.seek(Frame::new(position)).unwrap();
        decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
        assert_eq!(block, samples[position as usize..][..4], "{position}");
    }
}

/// The metadata is incomplete, or has a block that is not allowed.
#[test]
fn invalid_metadata() {
    let with_block = |block_type: u8, len: u8| {
        let mut file = file([16; 2], 1, 8, 0, &[]);
        file[4] = 0;
        file.extend([0x80 | block_type, 0, 0, len]);
        file.extend([0; 34]);
        Decoder::new(SliceReader::new(&file))
            .map(|_| ())
            .map_err(|error| error.to_string())
    };
    assert_eq!(with_block(1, 34), Ok(()));
    let incomplete = "the file is invalid: the metadata is incomplete";
    assert_eq!(with_block(1, 35), Err(incomplete.into()));
    let forbidden = "the file is invalid: a metadata block is not allowed";
    assert_eq!(with_block(0, 34), Err(forbidden.into()));
    assert_eq!(with_block(127, 34), Err(forbidden.into()));
}

/// The largest residual that is allowed, and the one after it.
#[test]
fn residual_out_of_range() {
    let decode_residual = |folded: i64| {
        decode_subframe(|bits| {
            // Rice parameters of 5 bits, with a parameter of 30.
            bits.write(0b0001_0000, 8).write(1, 2).write(0, 4);
            bits.write(30, 5);
            bits.write_unary((folded >> 30) as u32).write(folded, 30);
            for _ in 1..16 {
                bits.write_rice(0, 30);
            }
        })
        .unwrap_err()
    };
    assert_eq!(
        decode_residual((1 << 32) - 2),
        "the file is invalid: a sample has too many bits"
    );
    assert_eq!(
        decode_residual((1 << 32) - 1),
        "the file is invalid: a residual has too many bits"
    );
}
