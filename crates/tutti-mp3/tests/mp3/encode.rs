//! Tests of encoding.

use std::f32::consts::TAU;

use tutti_buffers::{
    AudioBuf, ChannelCount, ChannelMap, Interleaved, Origin, PlanesBuf, SignalSpec,
};
use tutti_mp3::{BitRate, EncodeError, Encoder, EncoderOptions, Quality, SpecError, encode};
use tutti_units::SampleRate;

use crate::{STEREO, decode};

const LOW_BIT_RATES: [u32; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
const HIGH_BIT_RATES: [u32; 14] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
/// The size of the tag in the first frame, which starts with `Info` or `Xing`.
const TAG_LEN: usize = 156;

fn spec(channels: ChannelMap, rate: f64) -> SignalSpec {
    SignalSpec::new(channels, SampleRate::new(rate).unwrap())
}

pub(crate) fn buffer(channels: ChannelMap, rate: f64, samples: &[f32]) -> AudioBuf<f32> {
    let samples = Interleaved::new(samples, channels.channels()).unwrap();
    let planes = PlanesBuf::from_interleaved(samples);
    AudioBuf::from_parts(planes, spec(channels, rate), Origin::Stated).unwrap()
}

/// Returns interleaved tones with quiet noise, which are different in each channel.
pub(crate) fn test_signal(channel_count: usize, frames: usize) -> Vec<f32> {
    let mut random = 1u32;
    (0..frames * channel_count)
        .map(|index| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (random >> 16) as f32 / 65536.0 - 0.5;
            let (frame, channel) = (index / channel_count, index % channel_count);
            let tone = (TAU * 0.01 * (channel + 1) as f32 * frame as f32).sin();
            0.4 * tone + 0.001 * noise
        })
        .collect()
}

/// Returns the ratio of the energy of the signal and of the errors in decibels.
fn accuracy(samples: &[f32], decoded: &[f32]) -> f64 {
    assert_eq!(samples.len(), decoded.len());
    let (mut signal, mut noise) = (0.0, 0.0);
    for (sample, decoded) in samples.iter().zip(decoded) {
        signal += f64::from(*sample).powi(2);
        noise += (f64::from(*sample) - f64::from(*decoded)).powi(2);
    }
    10.0 * (signal / noise).log10()
}

/// Encodes and decodes, and returns the file and its accuracy.
#[track_caller]
fn round_trip(
    channels: ChannelMap,
    rate: f64,
    samples: &[f32],
    bit_rate: BitRate,
) -> (Vec<u8>, f64) {
    let audio = buffer(channels, rate, samples);
    let file = EncoderOptions::new()
        .bit_rate(bit_rate)
        .encode(&audio)
        .unwrap();
    let decoded = tutti_mp3::decode(&file).unwrap();
    assert_eq!(decoded.spec(), audio.spec());
    let accuracy = accuracy(samples, &decode(&file));
    (file, accuracy)
}

/// A frame of a file without a tag.
struct FileFrame<'a> {
    bytes: &'a [u8],
    /// The bit rate in kilobits per second.
    bit_rate: u32,
    has_mid_side: bool,
    /// The configuration, after the header.
    configuration: &'a [u8],
    /// The number of bytes before the frame that its data starts at.
    reservoir_len: usize,
}

/// Divides a file into frames as the standard specifies.
fn frames(file: &[u8]) -> Vec<FileFrame<'_>> {
    let mut frames = Vec::new();
    let mut rest = file;
    while !rest.is_empty() {
        let header = u32::from_be_bytes(*rest.first_chunk().unwrap());
        assert_eq!(header >> 21, 0x7FF, "frame {} has no header", frames.len());
        let is_first_version = header >> 19 & 3 == 3;
        let divisor = [4, 0, 2, 1][(header >> 19 & 3) as usize];
        assert_eq!(header >> 16 & 7, 0b011, "Layer III without a checksum");
        let index = (header >> 12 & 15) as usize - 1;
        let rate = [44_100, 48_000, 32_000][(header >> 10 & 3) as usize] / divisor;
        let (bit_rate, factor) = if is_first_version {
            (HIGH_BIT_RATES[index], 144_000)
        } else {
            (LOW_BIT_RATES[index], 72_000)
        };
        let len = factor * bit_rate / rate + (header >> 9 & 1);
        let is_mono = header >> 6 & 3 == 3;
        let (bytes, after) = rest.split_at(len as usize);
        rest = after;
        let configuration_len = match (is_first_version, is_mono) {
            (true, false) => 32,
            (true, true) | (false, false) => 17,
            (false, true) => 9,
        };
        let configuration = &bytes[4..4 + configuration_len];
        let reservoir_len = if is_first_version {
            usize::from(configuration[0]) << 1 | usize::from(configuration[1] >> 7)
        } else {
            configuration[0].into()
        };
        frames.push(FileFrame {
            bytes,
            bit_rate,
            has_mid_side: header >> 4 & 3 == 2,
            configuration,
            reservoir_len,
        });
    }
    frames
}

/// The configuration of a granule for one channel.
struct Granule {
    /// The size of its data in bits.
    len: usize,
    block_type: u8,
}

/// Returns the bits of a stereo frame with MPEG-1 that select the groups of scale factors that the
/// second granule reuses, for each channel, and the configurations of both granules.
fn granules(frame: &FileFrame<'_>) -> ([usize; 2], [[Granule; 2]; 2]) {
    let bits = |start: usize, len: usize| {
        (start..start + len).fold(0, |number, index| {
            number << 1 | usize::from(frame.configuration[index / 8] >> (7 - index % 8) & 1)
        })
    };
    // There are 59 bits for each granule and channel.
    let granule = |index: usize| {
        let start = 20 + 59 * index;
        let has_type = bits(start + 33, 1) == 1;
        Granule {
            len: bits(start, 12),
            block_type: if has_type {
                bits(start + 34, 2) as u8
            } else {
                0
            },
        }
    };
    let reused = [bits(12, 4), bits(16, 4)];
    (reused, [[granule(0), granule(1)], [granule(2), granule(3)]])
}

/// The block types of each channel of a stereo file with MPEG-1.
fn block_types(file: &[u8]) -> [Vec<u8>; 2] {
    let frames = frames(file);
    [0, 1].map(|channel| {
        let granules = frames[1..].iter().flat_map(|frame| granules(frame).1);
        granules
            .map(|granule| granule[channel].block_type)
            .collect()
    })
}

/// Returns the checksum of the encoder's tag, CRC-16 with the reversed polynomial 0xA001.
fn checksum(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |checksum, &byte| {
        (0..8).fold(checksum ^ u16::from(byte), |checksum, _| {
            (checksum >> 1) ^ ((checksum & 1) * 0xA001)
        })
    })
}

/// The first and the last sample are where they were, for lengths around those of the frames.
#[test]
fn any_length() {
    for frames in [
        1, 2, 46, 47, 48, 575, 576, 577, 622, 623, 624, 1151, 1152, 1153, 1199, 1200, 3000, 5000,
    ] {
        for (rate, bit_rate) in [(44_100.0, 320_000), (22_050.0, 160_000)] {
            let bit_rate = BitRate::Constant(bit_rate);
            // The signal starts at zero, so the first samples are left out.
            let samples = &test_signal(1, 25 + frames)[25..];
            let (_, accuracy) = round_trip(ChannelMap::MONO, rate, samples, bit_rate);
            assert!(accuracy > 15.0, "{frames} frames: {accuracy} dB");
        }
    }
}

#[test]
fn no_frames() {
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &[]);
    let decoded = tutti_mp3::decode(&encode(&audio).unwrap()).unwrap();
    assert_eq!(decoded.spec(), audio.spec());
    assert_eq!(decoded.frames().get(), 0);
}

/// Every sample rate and bit rate that the standard and its extension have.
#[test]
fn all_rates() {
    for (rates, bit_rates) in [
        ([44_100.0, 48_000.0, 32_000.0], HIGH_BIT_RATES),
        ([22_050.0, 24_000.0, 16_000.0], LOW_BIT_RATES),
        ([11_025.0, 12_000.0, 8000.0], LOW_BIT_RATES),
    ] {
        for rate in rates {
            for (channels, count) in [(ChannelMap::MONO, 1), (ChannelMap::STEREO, 2)] {
                let samples = test_signal(count, 6000);
                for kilobits in bit_rates {
                    let bit_rate = BitRate::Constant(kilobits * 1000);
                    let (file, accuracy) = round_trip(channels, rate, &samples, bit_rate);
                    assert!(accuracy > 6.0, "{rate} Hz, {kilobits} kbps: {accuracy} dB");
                    let frames = frames(&file);
                    assert!(frames[1..].iter().all(|frame| frame.bit_rate == kilobits));
                    // The padding makes the size exact, to a byte.
                    let len: usize = frames[1..].iter().map(|frame| frame.bytes.len()).sum();
                    let frame_len = if rate < 32_000.0 { 576.0 } else { 1152.0 };
                    let seconds = (frames.len() - 1) as f64 * frame_len / rate;
                    let expected = seconds * f64::from(kilobits) * 125.0;
                    assert!((len as f64 - expected).abs() <= 1.0, "{len}, {expected}");
                }
            }
        }
    }
}

/// The default bit rate is the documented one.
#[test]
fn default_bit_rates() {
    for (rate, expected) in [(44_100.0, 256), (32_000.0, 256), (24_000.0, 160)] {
        let audio = buffer(ChannelMap::STEREO, rate, &test_signal(2, 5000));
        let file = encode(&audio).unwrap();
        assert!(frames(&file).iter().all(|frame| frame.bit_rate == expected));
        assert_eq!(EncoderOptions::new().encode(&audio).unwrap(), file);
    }
}

/// More bits make the file more similar.
#[test]
fn accuracy_increases_with_the_size() {
    let samples = test_signal(2, 44_100);
    let constant = [64_000, 128_000, 192_000, 320_000].map(BitRate::Constant);
    let variable =
        [0.0, 0.33, 0.66, 1.0].map(|quality| BitRate::Variable(Quality::new(quality).unwrap()));
    for bit_rates in [constant, variable] {
        let results =
            bit_rates.map(|bit_rate| round_trip(ChannelMap::STEREO, 44_100.0, &samples, bit_rate));
        for pair in results.windows(2) {
            assert!(pair[0].0.len() < pair[1].0.len());
            assert!(pair[0].1 + 1.0 < pair[1].1, "{} {}", pair[0].1, pair[1].1);
        }
    }
}

/// With a variable bit rate, silence and simple parts need fewer bits than others.
#[test]
fn variable_bit_rate() {
    let mut samples = vec![0.0; 2 * 44_100];
    samples.extend(test_signal(2, 44_100).iter().map(|sample| sample * 0.5));
    let mut random = 1u32;
    samples.extend((0..2 * 44_100).map(|_| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 16) as f32 / 65536.0 - 0.5
    }));
    let bit_rate = BitRate::Variable(Quality::default());
    let (file, _) = round_trip(ChannelMap::STEREO, 44_100.0, &samples, bit_rate);
    let frames = frames(&file);
    let average = |range: std::ops::Range<usize>| {
        let sum: u32 = frames[range.clone()]
            .iter()
            .map(|frame| frame.bit_rate)
            .sum();
        sum / range.len() as u32
    };
    assert_eq!(average(4..30), 32);
    assert!((64..200).contains(&average(45..70)), "{}", average(45..70));
    assert!(average(85..110) > 200, "{}", average(85..110));
}

/// The data of a frame starts where the standard and the buffer of a decoder allow it, and frames
/// use the bits that others left.
#[test]
fn reservoir() {
    for (rate, kilobits, max) in [
        (44_100.0, 128, 511),
        (48_000.0, 256, 960 - 768),
        (48_000.0, 320, 0),
        (22_050.0, 64, 255),
    ] {
        let mut samples = test_signal(2, 60_000);
        // The silence leaves bits for the loud part.
        for (index, sample) in samples.iter_mut().enumerate() {
            *sample = if index < 60_000 {
                0.0
            } else {
                (*sample * 1e4).sin()
            };
        }
        let bit_rate = BitRate::Constant(kilobits * 1000);
        let (file, _) = round_trip(ChannelMap::STEREO, rate, &samples, bit_rate);
        let frames = frames(&file);
        let lens = frames[1..].iter().map(|frame| frame.reservoir_len);
        let largest = lens.max().unwrap();
        assert!(largest <= max, "{largest} bytes with {kilobits} kbps");
        assert!(largest > max / 2 || max == 0, "{largest}, {kilobits} kbps");
    }
}

/// A decoder must be able to keep a frame and the bytes before it that it uses, 7680 bits together.
#[test]
fn decoder_buffer() {
    for rate in [44_100.0, 48_000.0, 32_000.0, 22_050.0, 11_025.0, 8000.0] {
        // The silence leaves the largest reserve for the noise.
        let samples = attack_signal(20_000, 0.0);
        let mut bit_rates = vec![BitRate::Variable(Quality::MAX)];
        let constant = if rate < 32_000.0 {
            [112, 128, 144]
        } else {
            [128, 224, 256]
        };
        bit_rates.extend(constant.map(|kilobits| BitRate::Constant(kilobits * 1000)));
        for bit_rate in bit_rates {
            let (file, _) = round_trip(ChannelMap::STEREO, rate, &samples, bit_rate);
            for frame in &frames(&file)[1..] {
                let len = frame.bytes.len() + frame.reservoir_len;
                let is_valid = len <= 960 || frame.reservoir_len == 0;
                assert!(is_valid, "{len} bytes with {bit_rate:?} at {rate} Hz");
            }
        }
    }
}

/// FFmpeg cannot open a file with less than two frames of audio.
#[test]
fn shortest_files() {
    for rate in [8000.0, 22_050.0, 48_000.0] {
        let audio = buffer(ChannelMap::MONO, rate, &[0.5]);
        assert!(frames(&encode(&audio).unwrap()).len() >= 3);
    }
}

/// The first frame states the length, the size and the checksums like the encoder LAME.
#[test]
fn encoder_tag() {
    let checksums_are_valid = |file: &[u8], frame_len: usize, start: usize| {
        let (first, music) = file.split_at(frame_len);
        let tag = &first[start..start + TAG_LEN];
        let stated = |position: usize| u16::from_be_bytes([tag[position], tag[position + 1]]);
        stated(152) == checksum(music) && stated(154) == checksum(&first[..start + 154])
    };
    // LAME calculates the checksums in the same way. Its first frame has 417 bytes.
    assert_eq!(&STEREO[36..40], b"Info");
    assert!(checksums_are_valid(STEREO, 417, 36));

    for (bit_rate, name) in [
        (BitRate::Constant(192_000), b"Info"),
        (BitRate::Variable(Quality::default()), b"Xing"),
    ] {
        for (channels, count) in [(ChannelMap::MONO, 1), (ChannelMap::STEREO, 2)] {
            let samples = test_signal(count, 100_000);
            let (file, _) = round_trip(channels, 44_100.0, &samples, bit_rate);
            let frames = frames(&file);
            let start = 4 + frames[0].configuration.len();
            let tag = &frames[0].bytes[start..];
            let number =
                |position: usize| u32::from_be_bytes(*tag[position..].first_chunk().unwrap());
            assert_eq!(&tag[..4], name);
            assert_eq!(number(4), 15);
            // The length with the 1105 samples at the start, in frames of 1152.
            assert_eq!(number(8), 101_105_u32.div_ceil(1152));
            assert_eq!(number(8) as usize, frames.len() - 1);
            assert_eq!(number(12) as usize, file.len());
            assert_eq!(&tag[120..129], b"tutti-mp3");
            let paddings = number(140) & 0xFF_FFFF;
            let end_padding = number(8) * 1152 - 576 - 100_000;
            assert_eq!(paddings, 576 << 12 | end_padding);
            assert_eq!(number(148) as usize, file.len());
            assert!(checksums_are_valid(&file, frames[0].bytes.len(), start));

            // The table has the position of each percent.
            let table = &tag[16..116];
            for (percent, &position) in table.iter().enumerate() {
                let index = 1 + (frames.len() - 1) * percent / 100;
                let offset: usize = frames[..index].iter().map(|frame| frame.bytes.len()).sum();
                assert!(
                    offset * 256 / file.len() == usize::from(position),
                    "{percent} %"
                );
            }
        }
    }
}

/// The accuracy does not depend on the level, up to the loudest valid samples.
#[test]
fn loud_samples() {
    let samples = test_signal(1, 20_000);
    let accuracy_at = |factor: f32| {
        let samples: Vec<_> = samples.iter().map(|sample| sample * factor).collect();
        let bit_rate = BitRate::Constant(128_000);
        round_trip(ChannelMap::MONO, 44_100.0, &samples, bit_rate).1
    };
    let expected = accuracy_at(1.0);
    assert!((accuracy_at(0.1) - expected).abs() < 4.0);
    let loud = accuracy_at(2000.0);
    assert!(loud > expected - 10.0, "{loud}, {expected}");
}

/// Square waves, single samples and pure tones at the largest level, with the fewest and the most bits.
#[test]
fn extreme_samples() {
    let square = |index: usize| {
        if (index / 50).is_multiple_of(2) {
            1024.0
        } else {
            -1024.0
        }
    };
    let impulse = |index: usize| if index == 4000 { -1024.0 } else { 0.0 };
    let tone = |index: usize| 1024.0 * (TAU * 0.0703 * index as f32).sin();
    let signals: [&dyn Fn(usize) -> f32; 3] = [&square, &impulse, &tone];
    for (index, signal) in signals.iter().enumerate() {
        for (rate, bit_rates) in [
            (44_100.0, [32_000, 320_000]),
            (48_000.0, [32_000, 320_000]),
            (8000.0, [8000, 160_000]),
        ] {
            for (channels, sign) in [(1, 0.0), (2, 1.0), (2, -1.0)] {
                let samples: Vec<_> = (0..10_000)
                    .flat_map(|index| {
                        [signal(index), sign * signal(index)]
                            .into_iter()
                            .take(channels)
                    })
                    .collect();
                let map = if channels == 1 {
                    ChannelMap::MONO
                } else {
                    ChannelMap::STEREO
                };
                let results = bit_rates
                    .map(|rate_| round_trip(map, rate, &samples, BitRate::Constant(rate_)).1);
                assert!(results[0] > -1.0, "signal {index}, {rate} Hz: {results:?}");
                assert!(results[1] > 9.0, "signal {index}, {rate} Hz: {results:?}");
            }
        }
    }
}

/// Silence remains exactly silent.
#[test]
fn silence() {
    let samples = [0.0; 88_200];
    for bit_rate in [BitRate::Constant(320_000), BitRate::Variable(Quality::MAX)] {
        let audio = buffer(ChannelMap::STEREO, 44_100.0, &samples);
        let file = EncoderOptions::new()
            .bit_rate(bit_rate)
            .encode(&audio)
            .unwrap();
        assert!(decode(&file).iter().all(|&sample| sample == 0.0));
    }
}

/// Similar channels are stored as their sum and difference, and different ones are not.
#[test]
fn joint_stereo() {
    let bit_rate = BitRate::Constant(128_000);
    let mono = test_signal(1, 44_100);
    let equal: Vec<_> = mono.iter().flat_map(|&sample| [sample; 2]).collect();
    let (file, equal_accuracy) = round_trip(ChannelMap::STEREO, 44_100.0, &equal, bit_rate);
    assert!(frames(&file)[2..38].iter().all(|frame| frame.has_mid_side));
    let decoded = decode(&file);
    let (channels, _) = decoded.as_chunks::<2>();
    assert!(
        channels
            .iter()
            .all(|[left, right]| (left - right).abs() < 1e-6)
    );
    // The second channel needs almost no bits.
    let (_, mono_accuracy) = round_trip(ChannelMap::MONO, 44_100.0, &mono, bit_rate);
    assert!(
        equal_accuracy > mono_accuracy - 3.0,
        "{equal_accuracy}, {mono_accuracy}"
    );

    let single: Vec<_> = mono.iter().flat_map(|&sample| [sample, 0.0]).collect();
    let (file, _) = round_trip(ChannelMap::STEREO, 44_100.0, &single, bit_rate);
    assert!(!frames(&file)[2..38].iter().any(|frame| frame.has_mid_side));
}

/// Returns noise that becomes louder at the frame `attack`.
fn attack_signal(attack: usize, quiet: f32) -> Vec<f32> {
    let mut random = 1u32;
    (0..2 * (attack + 6000))
        .map(|index| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (random >> 16) as f32 / 65536.0 - 0.5;
            noise * if index < 2 * attack { quiet } else { 1.0 }
        })
        .collect()
}

/// The errors of a loud attack are not spread over the silence before it, and the block types are in
/// an order that the format allows.
#[test]
fn attacks() {
    // The positions are in all parts of a granule.
    for attack in (5000..5576).step_by(48) {
        for quiet in [0.0, 0.1] {
            let samples = attack_signal(attack, quiet);
            let bit_rate = BitRate::Constant(192_000);
            let (file, _) = round_trip(ChannelMap::STEREO, 44_100.0, &samples, bit_rate);
            if quiet == 0.0 {
                // A long block would have errors in the 1152 samples before the attack.
                let before = &decode(&file)[..2 * (attack - 400)];
                let peak = before
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
                assert!(peak < 1e-3, "{peak} before {attack}");
            }
            for types in block_types(&file) {
                assert!(types.contains(&2), "{types:?}");
                for pair in types.windows(2) {
                    let is_allowed = matches!(pair, [0 | 3, 0 | 1] | [1 | 2, 2 | 3]);
                    assert!(is_allowed, "{types:?}");
                }
            }
        }
    }
}

/// The noise in the short window before an attack depends on the window before it, not only on the
/// loud samples at its end.
#[test]
fn noise_before_attacks() {
    let mut energies = Vec::new();
    for attack in (5000..5576).step_by(48) {
        let samples = attack_signal(attack, 0.0);
        let bit_rate = BitRate::Constant(192_000);
        let (file, _) = round_trip(ChannelMap::STEREO, 44_100.0, &samples, bit_rate);
        let before = &decode(&file)[2 * (attack - 200)..2 * (attack - 100)];
        energies.extend(before.iter().map(|sample| f64::from(*sample).powi(2)));
    }
    let level = 10.0 * (energies.iter().sum::<f64>() / energies.len() as f64).log10();
    assert!(level < -37.0, "{level} dB");
}

/// The table for seeking of a long file has the positions of its whole duration.
#[test]
fn long_file() {
    // This has more than 1024 frames of 576 samples.
    let audio = buffer(ChannelMap::MONO, 8000.0, &[0.0; 800_000]);
    let file = encode(&audio).unwrap();
    let start = file.windows(4).position(|bytes| bytes == b"Info").unwrap();
    for (percent, &position) in file[start + 16..][..100].iter().enumerate() {
        let expected = percent as f64 * 2.56;
        let difference = f64::from(position) - expected;
        assert!(difference.abs() < 1.5, "{percent} %: {position}");
    }
}

/// The second granule of a frame reuses equal scale factors, which short blocks cannot.
#[test]
fn reused_scale_factors() {
    let (mut reused_count, mut short_count) = (0, 0);
    for attack in (5000..6152).step_by(96) {
        // Without low frequencies, a short burst has scale factors of zero in all blocks.
        let mut burst = vec![0.0; 2 * 12_000];
        for index in 0..200 {
            let level = 0.3 * (TAU / 400.0 * index as f32).sin();
            let sample = level * (TAU * 0.3 * index as f32).sin();
            burst[2 * (attack + index)..][..2].copy_from_slice(&[sample, sample / 2.0]);
        }
        let samples = if attack % 192 < 96 {
            attack_signal(attack, 0.0)
        } else {
            burst
        };
        let bit_rate = BitRate::Constant(320_000);
        let (file, accuracy) = round_trip(ChannelMap::STEREO, 44_100.0, &samples, bit_rate);
        // Wrong scale factors would make some bands much louder or quieter.
        assert!(accuracy > 6.0, "{accuracy} dB");
        for frame in &frames(&file)[1..] {
            let (reused, [first, second]) = granules(frame);
            for channel in 0..2 {
                let is_short = first[channel].block_type == 2 || second[channel].block_type == 2;
                assert!(reused[channel] == 0 || !is_short);
                reused_count += usize::from(reused[channel] != 0);
                short_count += usize::from(is_short);
            }
        }
    }
    assert!(reused_count > 10 && short_count > 10);
}

/// A frame with a variable bit rate has the smallest one that its data needs.
#[test]
fn smallest_bit_rate() {
    let bit_rate = BitRate::Variable(Quality::default());
    let samples = attack_signal(20_000, 0.01);
    let (file, _) = round_trip(ChannelMap::STEREO, 48_000.0, &samples, bit_rate);
    let mut bit_rates = Vec::new();
    for frame in &frames(&file)[1..] {
        let granules = granules(frame).1;
        let bits: usize = granules.iter().flatten().map(|granule| granule.len).sum();
        let data_len = bits.div_ceil(8);
        // At 48 kHz, a frame has 3 bytes for each kilobit per second.
        let capacity = |kilobits: u32| 3 * kilobits as usize - 36 + frame.reservoir_len;
        assert!(data_len <= capacity(frame.bit_rate));
        let index = HIGH_BIT_RATES
            .iter()
            .position(|&bit_rate| bit_rate == frame.bit_rate);
        if let Some(index) = index.unwrap().checked_sub(1) {
            assert!(data_len > capacity(HIGH_BIT_RATES[index]));
        }
        bit_rates.push(frame.bit_rate);
    }
    bit_rates.sort_unstable();
    bit_rates.dedup();
    assert!(bit_rates.len() > 3, "{bit_rates:?}");
}

/// A steady signal only has long blocks.
#[test]
fn no_attacks() {
    let bit_rate = BitRate::Constant(192_000);
    let samples = test_signal(2, 44_100);
    let (file, _) = round_trip(ChannelMap::STEREO, 44_100.0, &samples, bit_rate);
    let [types, _] = block_types(&file);
    assert!(
        types[8..types.len() - 8]
            .iter()
            .all(|&block_type| block_type == 0)
    );
}

#[test]
fn invalid_qualities() {
    for value in [-0.001, 1.001, f32::NAN, f32::INFINITY] {
        assert_eq!(Quality::new(value), None);
    }
    assert_eq!(Quality::new(0.0), Some(Quality::MIN));
    assert_eq!(Quality::new(1.0), Some(Quality::MAX));
    assert_eq!(Quality::default().get(), 0.5);
}

#[test]
fn errors() {
    for rate in [44_100.5, 96_000.0, 7999.0, 22_000.0] {
        let error = Encoder::new(spec(ChannelMap::MONO, rate)).unwrap_err();
        let rate = SampleRate::new(rate).unwrap();
        assert_eq!(error, SpecError::UnsupportedSampleRate(rate));
    }
    for channels in [
        ChannelMap::Discrete(ChannelCount::STEREO),
        ChannelMap::default_for(ChannelCount::from(6)),
        ChannelMap::Discrete(ChannelCount::from(0)),
    ] {
        let error = Encoder::new(spec(channels, 44_100.0)).unwrap_err();
        assert_eq!(error, SpecError::UnsupportedChannelMap);
    }
    // Each bit rate is only part of the other version.
    for (rate, bit_rate) in [(44_100.0, 144_000), (22_050.0, 256_000), (48_000.0, 128)] {
        let error = EncoderOptions::new()
            .bit_rate(BitRate::Constant(bit_rate))
            .encoder(spec(ChannelMap::MONO, rate))
            .unwrap_err();
        let sample_rate = SampleRate::new(rate).unwrap();
        let expected = SpecError::UnsupportedBitRate {
            bit_rate,
            sample_rate,
        };
        assert_eq!(error, expected);
    }
    for sample in [f32::NAN, f32::INFINITY, 1024.001, -1024.001] {
        let audio = buffer(ChannelMap::MONO, 44_100.0, &[0.0, sample]);
        assert_eq!(encode(&audio), Err(EncodeError::InvalidSample));
    }
}
