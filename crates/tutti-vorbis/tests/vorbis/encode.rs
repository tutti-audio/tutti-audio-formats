//! Tests of encoding.

use std::f32::consts::TAU;

use tutti_buffers::{
    AudioBuf, ChannelCount, ChannelMap, Interleaved, Origin, PlanesBuf, SignalSpec,
};
use tutti_units::SampleRate;
use tutti_vorbis::{EncodeError, Quality, SpecError, encode};

use crate::ogg::page_ranges;
use crate::{SURROUND, assert_similar, decode_with_lewton};

fn buffer(channels: ChannelMap, rate: f64, samples: &[f32]) -> AudioBuf<f32> {
    let samples = Interleaved::new(samples, channels.channels()).unwrap();
    let spec = SignalSpec::new(channels, SampleRate::new(rate).unwrap());
    AudioBuf::from_parts(PlanesBuf::from_interleaved(samples), spec, Origin::Stated).unwrap()
}

/// Returns interleaved tones with noise, which are different in each channel.
fn test_signal(channel_count: usize, frames: usize) -> Vec<f32> {
    let mut random = 1u32;
    (0..frames * channel_count)
        .map(|index| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (random >> 16) as f32 / 65536.0 - 0.5;
            let (frame, channel) = (index / channel_count, index % channel_count);
            let tone = (TAU * 0.01 * (channel % 20 + 1) as f32 * frame as f32).sin();
            0.4 * tone + 0.02 * noise
        })
        .collect()
}

/// Encodes and decodes, and returns the file and the ratio of the energy of the signal and of the
/// errors in decibels.
fn round_trip(audio: &AudioBuf<f32>, quality: Quality) -> (Vec<u8>, f64) {
    let file = encode(audio, quality).unwrap();
    let decoded = tutti_vorbis::decode(&file).unwrap();
    assert_eq!(decoded.spec(), audio.spec());
    assert_eq!(decoded.frames(), audio.frames());
    let (mut signal, mut noise) = (0.0, 0.0);
    for channel in 0..audio.channels().count() {
        let samples = audio.as_planes();
        let decoded = decoded.as_planes();
        for (sample, decoded) in samples.plane(channel).iter().zip(decoded.plane(channel)) {
            signal += f64::from(*sample).powi(2);
            noise += f64::from(sample - decoded).powi(2);
        }
    }
    (file, 10.0 * (signal / noise).log10())
}

/// The first and the last sample are where they were, for lengths around those of the blocks.
#[test]
fn any_length() {
    for frames in [
        1, 2, 3, 63, 64, 100, 127, 128, 129, 511, 512, 513, 575, 576, 577, 1023, 1024, 1025, 1600,
        5000,
    ] {
        let audio = buffer(ChannelMap::MONO, 44_100.0, &test_signal(1, frames));
        let (file, accuracy) = round_trip(&audio, Quality::MAX);
        assert!(accuracy > 20.0, "{frames} frames: {accuracy} dB");
        assert_eq!(decode_with_lewton(&file).len(), frames, "{frames} frames");
    }
}

#[test]
fn no_frames() {
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &[]);
    let file = encode(&audio, Quality::default()).unwrap();
    let decoded = tutti_vorbis::decode(&file).unwrap();
    assert_eq!(decoded.spec(), audio.spec());
    assert_eq!(decoded.frames().get(), 0);
}

/// Another decoder returns the same samples.
#[test]
fn other_implementation() {
    let surround = tutti_vorbis::decode(SURROUND).unwrap().spec().channels;
    for channels in [ChannelMap::MONO, ChannelMap::STEREO, surround] {
        let samples = test_signal(channels.channels().count(), 30_000);
        let audio = buffer(channels, 48_000.0, &samples);
        for quality in [Quality::MIN, Quality::default(), Quality::MAX] {
            let file = encode(&audio, quality).unwrap();
            assert_similar(&crate::decode(&file), &decode_with_lewton(&file));
        }
    }
}

#[test]
fn specs() {
    let discrete = |count| ChannelMap::Discrete(ChannelCount::from(count));
    for (channels, rate) in [
        (ChannelMap::MONO, 1.0),
        (ChannelMap::MONO, 8000.0),
        (ChannelMap::STEREO, 11_025.0),
        (ChannelMap::STEREO, 22_050.0),
        (ChannelMap::MONO, 96_000.0),
        (ChannelMap::STEREO, 192_000.0),
        (ChannelMap::MONO, 4_294_967_295.0),
        (discrete(9), 48_000.0),
        (discrete(255), 48_000.0),
    ] {
        let samples = test_signal(channels.channels().count(), 9000);
        let audio = buffer(channels, rate, &samples);
        let (_, accuracy) = round_trip(&audio, Quality::MAX);
        // At the highest rate, nothing is audible.
        assert!(accuracy > 15.0, "{channels:?}, {rate} Hz: {accuracy} dB");
    }
}

/// A higher quality makes the file larger and more similar.
#[test]
fn qualities() {
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &test_signal(2, 44_100));
    let results = [0.0, 0.25, 0.5, 0.75, 1.0]
        .map(|quality| round_trip(&audio, Quality::new(quality).unwrap()));
    for pair in results.windows(2) {
        assert!(pair[0].0.len() < pair[1].0.len());
        assert!(pair[0].1 < pair[1].1);
    }
}

#[test]
fn invalid_qualities() {
    for value in [-0.001, 1.001, f32::NAN, f32::INFINITY] {
        assert_eq!(Quality::new(value), None);
    }
    assert_eq!(Quality::new(0.0), Some(Quality::MIN));
    assert_eq!(Quality::new(1.0), Some(Quality::MAX));
}

/// The accuracy does not depend on the level, up to the loudest valid samples.
#[test]
fn loud_samples() {
    let samples = test_signal(1, 20_000);
    let accuracy_at = |factor: f32| {
        let samples: Vec<_> = samples.iter().map(|sample| sample * factor).collect();
        let audio = buffer(ChannelMap::MONO, 44_100.0, &samples);
        round_trip(&audio, Quality::default()).1
    };
    let expected = accuracy_at(1.0);
    assert!((accuracy_at(0.1) - expected).abs() < 3.0);
    assert!(accuracy_at(2000.0) > expected - 1.0);
}

/// A full-scale square wave and single samples have a spectrum with large differences.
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
    let tone = |index: usize| 1000.0 * (TAU * 0.1003 * index as f32).sin();
    let signals: [&dyn Fn(usize) -> f32; 3] = [&square, &impulse, &tone];
    for (index, signal) in signals.iter().enumerate() {
        let samples: Vec<_> = (0..10_000).map(signal).collect();
        for quality in [Quality::MIN, Quality::MAX] {
            let audio = buffer(ChannelMap::MONO, 44_100.0, &samples);
            let (_, accuracy) = round_trip(&audio, quality);
            assert!(accuracy > 3.0, "signal {index}: {accuracy} dB");
        }
    }
}

/// The difference of two opposite channels is twice as large as their samples.
#[test]
fn opposite_channels() {
    for (rate, frequency, frames) in [
        (96_000.0, 0.138_281_26, 9334),
        (176_400.0, 0.111_396_94, 20_000),
        (192_000.0, 0.068_883_896, 20_000),
    ] {
        for level in [0.5, 1000.0] {
            let samples: Vec<_> = (0..frames)
                .map(|index| level * (TAU * frequency * index as f32).sin())
                .flat_map(|sample| [sample, -sample])
                .collect();
            let audio = buffer(ChannelMap::STEREO, rate, &samples);
            let (_, accuracy) = round_trip(&audio, Quality::MAX);
            assert!(accuracy > 40.0, "{rate} Hz: {accuracy} dB");
        }
    }
    // 64 frames of a square wave.
    let samples: Vec<_> = (0..64)
        .map(|index| {
            if (index / 16) % 2 < 1 {
                1024.0
            } else {
                -1024.0
            }
        })
        .flat_map(|sample| [sample, -sample])
        .collect();
    let audio = buffer(ChannelMap::STEREO, 768_000.0, &samples);
    let (_, accuracy) = round_trip(&audio, Quality::MAX);
    assert!(accuracy > 20.0, "{accuracy} dB");
}

/// Silence remains exactly silent, also next to a channel that is not.
#[test]
fn silence() {
    let silent = buffer(ChannelMap::STEREO, 44_100.0, &[0.0; 88_200]);
    let file = encode(&silent, Quality::MAX).unwrap();
    assert!(crate::decode(&file).iter().all(|&sample| sample == 0.0));
    assert!(file.len() < 500, "{} bytes", file.len());

    let mut samples = test_signal(2, 20_000);
    for frame in samples.as_chunks_mut::<2>().0 {
        frame[1] = 0.0;
    }
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &samples);
    let file = encode(&audio, Quality::default()).unwrap();
    let decoded = crate::decode(&file);
    assert!(
        decoded
            .iter()
            .skip(1)
            .step_by(2)
            .all(|&sample| sample == 0.0)
    );
}

/// Two channels with the same samples need little more than one.
#[test]
fn equal_channels() {
    let mono = test_signal(1, 44_100);
    let stereo: Vec<_> = mono.iter().flat_map(|&sample| [sample; 2]).collect();
    let mono = encode(
        &buffer(ChannelMap::MONO, 44_100.0, &mono),
        Quality::default(),
    );
    let stereo = encode(
        &buffer(ChannelMap::STEREO, 44_100.0, &stereo),
        Quality::default(),
    );
    let (mono, stereo) = (mono.unwrap().len(), stereo.unwrap().len());
    assert!(stereo < mono * 5 / 4, "{stereo} and {mono} bytes");
}

/// The errors of a loud attack are not spread over the quiet samples before it, and the blocks around
/// it are joined correctly.
#[test]
fn attacks() {
    for attack in [700, 1500, 10_000, 20_480] {
        let mut samples = test_signal(1, attack + 6000);
        for sample in &mut samples[..attack] {
            *sample *= 0.001;
        }
        let audio = buffer(ChannelMap::MONO, 44_100.0, &samples);
        let (file, _) = round_trip(&audio, Quality::default());
        let decoded = crate::decode(&file);
        // The short blocks have 256 samples.
        for (sample, decoded) in samples.iter().zip(&decoded).take(attack - 256) {
            assert!((sample - decoded).abs() < 1e-3, "before {attack}");
        }
        let (_, accuracy) = round_trip(&audio, Quality::MAX);
        assert!(accuracy > 35.0, "{accuracy} dB with an attack at {attack}");
        let expected = decode_with_lewton(&file);
        assert_eq!(expected.len(), samples.len());
        assert_similar(&decoded, &expected);
    }
}

/// A constant signal has no step at the start and at the end, which would need many frequencies.
#[test]
fn edges() {
    let audio = buffer(ChannelMap::MONO, 44_100.0, &[0.5; 5000]);
    let (file, accuracy) = round_trip(&audio, Quality::default());
    assert!(accuracy > 30.0, "{accuracy} dB");
    assert!(file.len() < 600, "{} bytes", file.len());
}

/// The channels are similar at first, so they are stored as magnitudes and angles. Then one of them
/// is silent.
#[test]
fn silence_after_similar_channels() {
    let mono = test_signal(1, 60_000);
    let samples: Vec<_> = mono
        .iter()
        .enumerate()
        .flat_map(|(index, &sample)| [sample, if index < 50_000 { sample } else { 0.0 }])
        .collect();
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &samples);
    let (file, accuracy) = round_trip(&audio, Quality::MAX);
    assert!(accuracy > 35.0, "{accuracy} dB");
    assert_similar(&crate::decode(&file), &decode_with_lewton(&file));
}

/// The first page with audio is not the last, because the position of such a page is ambiguous.
#[test]
fn page_layout() {
    for frames in [1, 500, 5000, 200_000] {
        let audio = buffer(ChannelMap::MONO, 44_100.0, &test_signal(1, frames));
        let file = encode(&audio, Quality::default()).unwrap();
        let pages: Vec<_> = page_ranges(&file)
            .into_iter()
            .map(|page| &file[page])
            .collect();
        let position = |page: &[u8]| i64::from_le_bytes(*page[6..].first_chunk().unwrap());
        assert_eq!(
            pages[0].len(),
            28 + 30,
            "the first page only has the first packet"
        );
        assert_eq!(position(pages[pages.len() - 1]), frames as i64);
        // The first two pages have the headers, and the one before the last has audio.
        assert!((0..frames as i64).contains(&position(pages[pages.len() - 2])));
        assert!(pages.len() >= 4, "{frames} frames");
    }
}

#[test]
fn errors() {
    let error = |channels, rate, samples: &[f32]| {
        encode(&buffer(channels, rate, samples), Quality::default()).unwrap_err()
    };
    for rate in [44_100.5, 0.25, 4_294_967_296.0] {
        assert_eq!(
            error(ChannelMap::MONO, rate, &[0.0]),
            SpecError::InvalidSampleRate(SampleRate::new(rate).unwrap()).into()
        );
    }
    let two = ChannelMap::Discrete(ChannelCount::STEREO);
    assert_eq!(
        error(two, 44_100.0, &[0.0; 2]),
        SpecError::UnsupportedChannelMap.into()
    );
    let many = ChannelMap::Discrete(ChannelCount::from(256));
    assert_eq!(
        error(many, 44_100.0, &[0.0; 256]),
        SpecError::UnsupportedChannelMap.into()
    );
    for sample in [f32::NAN, f32::INFINITY, 1024.1, -1024.1] {
        let samples = [0.0, sample, 0.0];
        assert_eq!(
            error(ChannelMap::MONO, 44_100.0, &samples),
            EncodeError::InvalidSample
        );
    }
}

/// The same samples always give the same file.
#[test]
fn deterministic() {
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &test_signal(2, 5000));
    let file = encode(&audio, Quality::default()).unwrap();
    assert!(encode(&audio, Quality::default()).unwrap() == file);
}
