//! Tests that decoding returns the encoded samples.

use tutti_buffers::{ChannelCount, ChannelMap, I24, Interleaved, Sample, SignalSpec};
use tutti_flac::{CompressionLevel, Encoder, FlacSample, encode};
use tutti_units::{Frame, SampleRate};

use crate::{decode, discrete, spec, test_audio, test_samples};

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
        for frames in [0, 1, 2, 15, 16, 31, 33, 63, 64, 65, 4095, 4096, 4097, 9000] {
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

/// A signal with large differences between all samples, which `flacenc` 0.5.1 encodes with
/// gigabytes of zeros if its overflowing size estimate is not corrected.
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
    for signal in extreme_signals() {
        for channel_map in [ChannelMap::MONO, ChannelMap::STEREO] {
            for level in [
                CompressionLevel::Fast,
                CompressionLevel::Standard,
                CompressionLevel::Best,
            ] {
                let samples: Vec<I24> = signal.iter().map(|&s| I24::new(s).unwrap()).collect();
                let file = encode_blocks(spec(channel_map), level, &samples, 5000);
                assert!(decode(&file).samples == signal, "{level:?}");

                let samples: Vec<i16> = signal.iter().map(|&s| (s >> 8) as i16).collect();
                let file = encode_blocks(spec(channel_map), level, &samples, 5000);
                let expected: Vec<i32> = signal.iter().map(|&s| s >> 8).collect();
                assert!(decode(&file).samples == expected, "{level:?}");
            }
        }
    }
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

/// The maximum sample rate, which `claxon` does not support.
#[test]
fn max_sample_rate() {
    let mut spec = spec(ChannelMap::MONO);
    spec.rate = SampleRate::new(1_048_575.0).unwrap();
    let file = encode(&test_audio::<i16>(spec, 1)).unwrap();
    assert_eq!(file[18..21], [0xFF, 0xFF, 0xF0]);
}
