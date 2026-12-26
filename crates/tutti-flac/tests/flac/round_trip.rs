//! Tests that decoding returns the encoded samples.

use tutti_buffers::{ChannelCount, ChannelMap, I24, Interleaved, Sample, SignalSpec};
use tutti_flac::{CompressionLevel, Encoder, FlacSample, encode};
use tutti_units::{Frame, SampleRate};

use crate::{decode, discrete, interleave, spec, test_audio, test_samples};

fn encode_blocks<S: FlacSample>(
    spec: SignalSpec,
    level: CompressionLevel,
    samples: &[S],
    frames_per_block: usize,
) -> Vec<u8> {
    let channel_count = spec.channels.channels();
    let mut encoder = Encoder::with_compression_level(spec, level).unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    let mut position = 0;
    for block in samples.chunks(frames_per_block * channel_count.count()) {
        assert_eq!(encoder.position(), Frame::new(position));
        let block = Interleaved::new(block, channel_count).unwrap();
        encoder.encode(block, &mut file).unwrap();
        position += block.frames().get() as u64;
    }
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    file
}

/// Checks lengths around the block size of 4096 frames, and lengths too short for prediction.
fn check_round_trip<S: FlacSample>(to_integer: fn(S) -> i32) {
    for channel_map in [ChannelMap::MONO, ChannelMap::STEREO, discrete(3)] {
        for frames in [
            0, 1, 2, 15, 16, 31, 33, 63, 64, 65, 256, 257, 4095, 4096, 4097, 9000,
        ] {
            let audio = test_audio::<S>(spec(channel_map), frames);
            let samples = test_samples::<S>(channel_map.channels(), frames);
            let decoded = decode(&encode(&audio).unwrap());
            assert_eq!(decoded.info.samples.unwrap_or(0), frames as u64);
            assert_eq!(decoded.info.channels as usize, audio.channels().count());
            assert_eq!(decoded.info.bits_per_sample, S::BITS);
            let expected: Vec<i32> = samples.into_iter().map(to_integer).collect();
            assert!(decoded.samples == expected, "{frames} frames");
        }
    }
}

#[test]
fn round_trip() {
    check_round_trip::<i8>(i32::from);
    check_round_trip::<i16>(i32::from);
    check_round_trip::<I24>(I24::get);
}

/// Returns signals that are difficult to predict or use the whole range of a sample.
fn extreme_signals() -> Vec<Vec<i32>> {
    let (min, max) = (I24::MIN.get(), I24::MAX.get());
    let mut state = 1u64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as i32 >> 8
    };
    vec![
        vec![min; 10_000],
        vec![max; 10_000],
        [min, max].repeat(5_000),
        [max, max, min, min].repeat(2_500),
        [min, min, 0, max, 0, 0, max].repeat(2_000),
        (0..10_000).map(|_| random()).collect(),
        (0..10_000)
            .map(|i| if i % 1000 == 999 { max } else { i % 3 })
            .collect(),
        (0..10_000)
            .map(|i| ((f64::from(i) * 0.05).sin() * f64::from(max)) as i32)
            .collect(),
    ]
}

/// Signals with large differences between all samples. An encoder whose estimates overflow can
/// store them with a prediction that is much larger.
#[test]
fn file_is_not_larger_than_uncompressed_samples() {
    for step in 1..=128 {
        let samples: Vec<I24> = (0..4096)
            .map(|i| I24::new((i * step % 256 - 128) << 16).unwrap())
            .collect();
        for level in [CompressionLevel::Fast, CompressionLevel::Best] {
            let file = encode_blocks(spec(ChannelMap::MONO), level, &samples, 4096);
            assert!(file.len() < 4096 * 3 + 100, "step {step}: {}", file.len());
            let expected = samples.iter().map(|sample| sample.get());
            assert!(decode(&file).samples.into_iter().eq(expected));
        }
    }
}

#[test]
fn extreme_signals_at_every_level() {
    let levels = [
        CompressionLevel::Fast,
        CompressionLevel::Standard,
        CompressionLevel::Best,
    ];
    for signal in extreme_signals() {
        for channel_map in [ChannelMap::MONO, ChannelMap::STEREO] {
            for level in levels {
                let samples: Vec<I24> = signal.iter().map(|&s| I24::new(s).unwrap()).collect();
                let file = encode_blocks(spec(channel_map), level, &samples, 5000);
                assert!(decode(&file).samples == signal, "{level:?}");

                let samples: Vec<i16> = signal.iter().map(|&s| (s >> 8) as i16).collect();
                let file = encode_blocks(spec(channel_map), level, &samples, 5000);
                let expected: Vec<i32> = signal.iter().map(|&s| s >> 8).collect();
                assert!(decode(&file).samples == expected, "{level:?}");

                // `claxon` does not support 32 bits. Not all differences of these samples fit in
                // 32 bits.
                let samples: Vec<i32> = signal
                    .iter()
                    .map(|&sample| sample << 8 | sample & 0xFF)
                    .collect();
                let file = encode_blocks(spec(channel_map), level, &samples, 5000);
                assert!(file.len() < samples.len() * 4 + 200);
                let audio = tutti_flac::decode(&file).unwrap().into_audio_buf::<i32>();
                assert!(interleave(&audio) == samples, "{level:?}");
            }
        }
    }
}

/// Returns noise in the range of `bits` bits.
fn noise(bits: u32, len: usize) -> Vec<i32> {
    let mut state = 1u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state.cast_signed() >> (32 - bits)
        })
        .collect()
}

/// A short loud section does not make the quiet ones larger, because each has its own parameter.
#[test]
fn quiet_and_loud_sections() {
    let loud = noise(20, 4096);
    let samples: Vec<i32> = loud
        .iter()
        .enumerate()
        .map(|(index, sample)| if index < 512 { *sample } else { sample >> 16 })
        .collect();
    for level in [CompressionLevel::Fast, CompressionLevel::Best] {
        let file = encode_blocks(spec(ChannelMap::MONO), level, &samples, 4096);
        // Noise of 20 and 4 bits, with some more bits for the Rice codes.
        let max_len = (512 * 22 + 3584 * 6) / 8 + 200;
        assert!(file.len() < max_len, "{level:?}: {} bytes", file.len());
        let audio = tutti_flac::decode(&file).unwrap().into_audio_buf::<i32>();
        assert!(interleave(&audio) == samples);
    }
}

/// The format forbids a residual of -2^31, so a sample with this value must be predicted or stored
/// without compression.
#[test]
fn smallest_sample_between_quiet_ones() {
    let mut samples = noise(4, 4096);
    samples[2000] = i32::MIN;
    for level in [CompressionLevel::Fast, CompressionLevel::Best] {
        let file = encode_blocks(spec(ChannelMap::MONO), level, &samples, 4096);
        let audio = tutti_flac::decode(&file).unwrap().into_audio_buf::<i32>();
        assert!(interleave(&audio) == samples);
    }
}

/// The encoder uses 32-bit arithmetic if the values are small enough. An overflow is a panic here.
///
/// The predictor is made for the tones, because the ends of a block hardly count. So the noise
/// after them has the signs that cause the largest sums.
#[test]
fn tones_and_noise_of_all_amplitudes() {
    let signs = noise(32, 4096);
    for step in 4..124 {
        let amplitude = 2f64.powf(f64::from(step) / 4.0) - 1.0;
        let samples: Vec<i32> = signs
            .iter()
            .enumerate()
            .map(|(index, &sign)| {
                let time = index as f64;
                let tones = (time * 0.1).sin() + (time * 0.23).sin() + (time * 0.4).sin();
                let value = if index < 3840 {
                    tones / 3.0
                } else {
                    f64::from(sign.signum())
                };
                (value * amplitude) as i32
            })
            .collect();
        let level = CompressionLevel::Standard;
        let file = encode_blocks(spec(ChannelMap::MONO), level, &samples, 4096);
        let audio = tutti_flac::decode(&file).unwrap().into_audio_buf::<i32>();
        assert!(interleave(&audio) == samples, "amplitude {amplitude}");
    }
}

/// The largest Rice parameter is 30, because 31 means that the residual is not compressed.
#[test]
fn quiet_and_very_loud_sections() {
    let mut samples = noise(32, 4096);
    for sample in &mut samples[512..] {
        *sample >>= 28;
    }
    let file = encode_blocks(
        spec(ChannelMap::MONO),
        CompressionLevel::Fast,
        &samples,
        4096,
    );
    let audio = tutti_flac::decode(&file).unwrap().into_audio_buf::<i32>();
    assert!(interleave(&audio) == samples);
}

/// The bits that are zero in all samples of a channel are not stored.
#[test]
fn unused_bits() {
    let noise = noise(16, 4096);
    let len = |samples: &[i32]| {
        let file = encode_blocks(
            spec(ChannelMap::MONO),
            CompressionLevel::Best,
            samples,
            4096,
        );
        let audio = tutti_flac::decode(&file).unwrap().into_audio_buf::<i32>();
        assert!(interleave(&audio) == samples);
        file.len()
    };
    let expected = len(&noise);
    for shift in [1, 8, 16] {
        let samples: Vec<i32> = noise.iter().map(|sample| sample << shift).collect();
        // Their number is stored with one bit for each.
        assert!(len(&samples) <= expected + 3, "{shift} bits");
    }
}

/// Channels that are similar are stored as one of them, or their average, and the difference.
#[test]
fn similar_channels() {
    // The lowest bits are zero only in the channel itself, so that this is the smallest one.
    let loud: Vec<i32> = noise(12, 4096).iter().map(|value| value << 4).collect();
    let quiet: Vec<i32> = noise(20, 8192)[4096..]
        .iter()
        .map(|value| value >> 12)
        .collect();
    let encode = |pair: fn(i32, i32) -> [i32; 2]| {
        let samples: Vec<I24> = loud
            .iter()
            .zip(&quiet)
            .flat_map(|(&loud, &quiet)| pair(loud, quiet))
            .map(|sample| I24::new(sample).unwrap())
            .collect();
        let file = encode_blocks(
            spec(ChannelMap::STEREO),
            CompressionLevel::Fast,
            &samples,
            4096,
        );
        let expected = samples.iter().map(|sample| sample.get());
        assert!(decode(&file).samples.into_iter().eq(expected));
        // The code of the channels in the header of the first frame, and the size.
        (file[45] >> 4, file.len())
    };
    // Noise of 12 and 8 bits, and a bit for the sign of a difference.
    let max_len = 4096 * (12 + 9) / 8 + 200;
    for (code, pair) in [
        (1, (|loud, quiet| [loud, quiet]) as fn(i32, i32) -> [i32; 2]),
        (8, |loud, quiet| [loud, loud - quiet]),
        (9, |loud, quiet| [loud + quiet, loud]),
        (10, |loud, quiet| {
            [loud + ((quiet + 1) >> 1), loud - (quiet >> 1)]
        }),
    ] {
        let (found, len) = encode(pair);
        assert_eq!(found, code);
        assert!(len < max_len, "{len} bytes with code {code}");
    }
}

/// The number of a frame needs more bytes from 128 on.
#[test]
fn many_frames() {
    let samples: Vec<i8> = (0..4096 * 130).map(|index| (index / 4096) as i8).collect();
    let file = encode_blocks(
        spec(ChannelMap::MONO),
        CompressionLevel::Fast,
        &samples,
        4096,
    );
    assert!(
        decode(&file)
            .samples
            .into_iter()
            .eq(samples.iter().map(|&s| s.into()))
    );
    let audio = tutti_flac::decode(&file).unwrap().into_audio_buf::<i8>();
    assert!(interleave(&audio) == samples);
}

#[test]
fn block_size_does_not_change_bytes() {
    let channel_map = discrete(3);
    let samples = test_samples::<I24>(channel_map.channels(), 10_000);
    let file = |size| {
        encode_blocks(
            spec(channel_map),
            CompressionLevel::default(),
            &samples,
            size,
        )
    };
    let whole = file(10_000);
    for size in [7, 4095, 4096, 4097] {
        assert!(file(size) == whole, "blocks of {size} frames");
    }
    assert!(encode(&test_audio::<I24>(spec(channel_map), 10_000)).unwrap() == whole);
}

/// Only the last block can be shorter than the others.
#[test]
fn block_sizes() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 8193)).unwrap();
    let decoded = decode(&file);
    assert_eq!(decoded.block_sizes, [4096, 4096, 1]);
    assert_eq!(decoded.info.min_block_size, 4096);
    assert_eq!(decoded.info.max_block_size, 4096);
}

#[test]
fn higher_levels_are_smaller() {
    // Each tone needs two more coefficients to predict, and the fixed predictors have up to four.
    let samples: Vec<I24> = (0..10_000)
        .map(|i| {
            (1..=5)
                .map(|tone| (f64::from(i * tone) * 0.1).sin() * 0.18)
                .sum()
        })
        .map(I24::from_f64)
        .collect();
    let len = |level| encode_blocks(spec(ChannelMap::MONO), level, &samples, 4096).len();
    assert!(len(CompressionLevel::Standard) < len(CompressionLevel::Fast));
    assert!(len(CompressionLevel::Best) < len(CompressionLevel::Standard));
}

#[test]
fn sample_rates() {
    for (rate, frame_header_bits) in [
        (1, 0b1101),
        (44_100, 0b1001),
        (96_000, 0b1011),
        (176_400, 0b0010),
        (192_000, 0b0011),
        (255_000, 0b1100),
        (256_000, 0b1110),
        (655_350, 0b1110),
        (384_000, 0b1110),
        // These can only be stored in the header of the file.
        (65_537, 0b0000),
    ] {
        let spec = SignalSpec::new(
            ChannelMap::STEREO,
            SampleRate::new(f64::from(rate)).unwrap(),
        );
        let file = encode(&test_audio::<i16>(spec, 5000)).unwrap();
        let decoded = decode(&file);
        assert_eq!(decoded.info.sample_rate, rate);
        assert_eq!(decoded.block_sizes, [4096, 904]);
        let samples = test_samples::<i16>(ChannelCount::STEREO, 5000);
        assert!(
            decoded
                .samples
                .into_iter()
                .eq(samples.into_iter().map(i32::from))
        );
        assert_eq!(file[44] & 0xF, frame_header_bits, "{rate} Hz");
    }
}

/// The highest sample rates are only in the header of the file. `claxon` does not support them.
#[test]
fn highest_sample_rates() {
    for rate in [655_360u32, 1_048_575] {
        let mut spec = spec(ChannelMap::MONO);
        spec.sample_rate = SampleRate::new(f64::from(rate)).unwrap();
        let audio = test_audio::<i16>(spec, 5000);
        let file = encode(&audio).unwrap();
        assert_eq!(file[18..21], (rate << 4).to_be_bytes()[1..]);
        assert_eq!(file[44] & 0xF, 0, "{rate} Hz");
        assert!(tutti_flac::decode(&file).unwrap() == audio.into());
    }
}
