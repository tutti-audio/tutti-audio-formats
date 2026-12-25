//! Tests of encoding in blocks.

use tutti_buffers::{
    AudioBuf, ChannelCount, ChannelMap, Interleaved, Origin, PlanesBuf, SignalSpec, SoundSystem,
};
use tutti_units::SampleRate;
use tutti_vorbis::{
    CommentField, EncodeError, Encoder, EncoderOptions, Quality, SpecError, encode,
};

use crate::{assert_similar, decode_with_lewton};

/// The number of frames of stereo audio that is always enough for the codebooks.
const ENOUGH_FRAMES: usize = 3 << 19;

fn stereo() -> SignalSpec {
    SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_44100)
}

fn buffer(samples: &[f32]) -> AudioBuf<f32> {
    let samples = Interleaved::new(samples, ChannelCount::STEREO).unwrap();
    let planes = PlanesBuf::from_interleaved(samples);
    AudioBuf::from_parts(planes, stereo(), Origin::Stated).unwrap()
}

/// Returns interleaved stereo noise, which is louder every 10000 frames.
fn noise(frames: usize, amplitude: f32) -> Vec<f32> {
    let mut random = 1u32;
    (0..2 * frames)
        .map(|index| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (random >> 16) as f32 / 32768.0 - 1.0;
            let time = (index / 2 % 10_000) as f32 / 10_000.0;
            noise * amplitude * (1.0 - time).powi(4)
        })
        .collect()
}

fn encode_in_blocks(samples: &[f32], frames_per_block: usize) -> Vec<u8> {
    let mut encoder = Encoder::new(stereo(), Quality::default()).unwrap();
    let mut file = Vec::new();
    for block in samples.chunks(2 * frames_per_block) {
        let block = Interleaved::new(block, ChannelCount::STEREO).unwrap();
        encoder.encode(block, &mut file).unwrap();
    }
    assert_eq!(encoder.position().get(), samples.len() as u64 / 2);
    encoder.finish(&mut file);
    file
}

/// The ratio of the energy of the samples and of the errors in decibels.
fn accuracy(samples: &[f32], decoded: &[f32]) -> f64 {
    let energy = |samples: &mut dyn Iterator<Item = f32>| {
        samples.map(|sample| f64::from(sample).powi(2)).sum::<f64>()
    };
    let errors = samples.iter().zip(decoded).map(|(a, b)| a - b);
    10.0 * (energy(&mut samples.iter().copied()) / energy(&mut { errors })).log10()
}

#[test]
fn block_size_does_not_change_the_file() {
    for frames in [0, 1, 2, 63, 64, 500, 1023, 1025, 5000, 30_000] {
        let samples = noise(frames, 0.5);
        let expected = encode(&buffer(&samples), Quality::default()).unwrap();
        for frames_per_block in [1, 7, 512, 1000, 30_000] {
            let file = encode_in_blocks(&samples, frames_per_block);
            assert!(file == expected, "{frames} frames by {frames_per_block}");
        }
    }
}

/// The codebooks are made for the start of a long file, and can store any other audio.
#[test]
fn long_files() {
    let start = noise(ENOUGH_FRAMES, 0.01);
    let mut samples = start.clone();
    // Louder than the start, up to the loudest valid sample, and silent.
    for amplitude in [1.0, 1024.0, 0.0, 1e-3] {
        samples.extend(noise(20_000, amplitude));
    }
    samples.extend((0..20_000).map(|index| if index / 80 % 2 == 0 { 1.0 } else { -1.0 }));
    samples.extend((0..20_000).map(|index| if index == 9000 { 1024.0 } else { 0.0 }));

    let file = encode_in_blocks(&samples, 4096);
    assert!(encode_in_blocks(&samples, 100_003) == file);
    assert!(encode(&buffer(&samples), Quality::default()).unwrap() == file);
    let decoded = crate::decode(&file);
    assert_eq!(decoded.len(), samples.len());
    assert_similar(&decoded, &decode_with_lewton(&file));
    // Each part is as accurate as in a file of its own.
    for first in (start.len()..samples.len()).step_by(20_000) {
        let part = first + 4000..first + 16_000;
        let alone = encode_in_blocks(&samples[first..first + 20_000], 4096);
        let alone = accuracy(&samples[part.clone()], &crate::decode(&alone)[4000..16_000]);
        let found = accuracy(&samples[part.clone()], &decoded[part]);
        assert!(
            found > alone - 1.0 || found.is_nan(),
            "{first}: {found} dB, {alone} dB"
        );
    }
}

/// The encoder returns bytes long before the end, and keeps few samples.
#[test]
fn bytes_are_returned_early() {
    let mut encoder = Encoder::new(stereo(), Quality::default()).unwrap();
    let mut file = Vec::new();
    let block = noise(10_000, 0.5);
    let block = Interleaved::new(&block, ChannelCount::STEREO).unwrap();
    encoder.encode(block, &mut file).unwrap();
    assert!(file.is_empty());
    while encoder.position().get() < ENOUGH_FRAMES as u64 / 2 {
        encoder.encode(block, &mut file).unwrap();
    }
    for _ in 0..10 {
        let len = file.len();
        assert!(len > 0);
        encoder.encode(block, &mut file).unwrap();
        assert!(file.len() > len);
    }
    // What is missing is less than a second.
    let len = file.len();
    let bytes_per_second = len as u64 * 44_100 / encoder.position().get();
    encoder.finish(&mut file);
    assert!(((file.len() - len) as u64) < bytes_per_second);
}

/// Codebooks for silence would make the audio after it much larger.
#[test]
fn silence_at_the_start() {
    let samples = noise(ENOUGH_FRAMES, 0.3);
    let expected = encode_in_blocks(&samples, 4096).len();
    let mut silence = vec![0.0; 2 * ENOUGH_FRAMES];
    silence.extend(samples);
    let len = encode_in_blocks(&silence, 4096).len();
    assert!(len < expected + expected / 50, "{len}, {expected}");
}

/// Codebooks for a hum would also make the audio after it larger.
#[test]
fn hum_at_the_start() {
    let samples = noise(ENOUGH_FRAMES, 0.3);
    let expected = encode_in_blocks(&samples, 4096).len();
    let hum = (0..4 * ENOUGH_FRAMES).map(|index| (index as f32 / 2.0 * 0.0142).sin() * 3e-4);
    let mut hum: Vec<_> = hum.collect();
    let hum_len = encode_in_blocks(&hum, 4096).len();
    hum.extend(samples);
    let len = encode_in_blocks(&hum, 4096).len() - hum_len;
    assert!(len < expected + expected / 15, "{len}, {expected}");
}

/// The channels can have different frequencies.
#[test]
fn channels_with_different_bandwidths() {
    let mut samples = noise(20_000, 0.3);
    for (index, frame) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        frame[0] = (index as f32 * 0.01).sin() * 0.3;
    }
    for is_swapped in [false, true] {
        if is_swapped {
            for frame in samples.as_chunks_mut::<2>().0 {
                frame.swap(0, 1);
            }
        }
        let decoded = crate::decode(&encode_in_blocks(&samples, 4096));
        for channel in 0..2 {
            let plane = |samples: &[f32]| -> Vec<f32> {
                samples.iter().skip(channel).step_by(2).copied().collect()
            };
            let found = accuracy(&plane(&samples), &plane(&decoded));
            assert!(found > 6.0, "channel {channel}: {found} dB");
        }
    }
}

/// Long files with other channel counts and sample rates.
#[test]
fn other_long_files() {
    for (map, rate) in [
        (ChannelMap::MONO, SampleRate::HZ_48000),
        (ChannelMap::MONO, SampleRate::new(8000.0).unwrap()),
        (ChannelMap::from(SoundSystem::Quad), SampleRate::HZ_96000),
    ] {
        let spec = SignalSpec::new(map, rate);
        let samples = noise(ENOUGH_FRAMES, 0.3);
        let samples = Interleaved::new(&samples, map.channels()).unwrap();
        let mut encoder = Encoder::new(spec, Quality::default()).unwrap();
        let mut file = Vec::new();
        let frames = samples.frames().get();
        for start in (0..frames).step_by(5000) {
            let block = samples.slice(start..frames.min(start + 5000));
            encoder.encode(block, &mut file).unwrap();
        }
        assert!(!file.is_empty());
        encoder.finish(&mut file);
        let planes = PlanesBuf::from_interleaved(samples);
        let audio = AudioBuf::from_parts(planes, spec, Origin::Stated).unwrap();
        assert!(encode(&audio, Quality::default()).unwrap() == file);
        let decoded = crate::decode(&file);
        let found = accuracy(samples.samples(), &decoded);
        assert!(found > 6.0, "{map:?}: {found} dB");
    }
}

/// Each block of a long file has the smaller one of two ways to store both channels.
#[test]
fn similar_and_different_channels() {
    let different = noise(ENOUGH_FRAMES, 0.3);
    let mut equal = different.clone();
    for frame in equal.as_chunks_mut::<2>().0 {
        frame[1] = frame[0];
    }
    // A short file has the better way for all of its blocks.
    let short_len = 500_000 * 2;
    let expected = |samples: &[f32]| {
        let len = encode_in_blocks(&samples[..short_len], 4096).len();
        len as f64 * samples.len() as f64 / short_len as f64
    };
    let expected = expected(&equal) + expected(&different);
    for parts in [[&equal[..], &different], [&different, &equal]] {
        let ratio = encode_in_blocks(&parts.concat(), 4096).len() as f64 / expected;
        assert!(ratio < 1.08, "{ratio}");
    }
}

/// A block with an error is not part of the file.
#[test]
fn invalid_blocks() {
    let samples = noise(5000, 0.5);
    let mut encoder = Encoder::new(stereo(), Quality::default()).unwrap();
    let mut file = Vec::new();
    fn stereo_block(samples: &[f32]) -> Interleaved<'_, f32> {
        Interleaved::new(samples, ChannelCount::STEREO).unwrap()
    }
    encoder.encode(stereo_block(&samples), &mut file).unwrap();
    let mono = Interleaved::new(&[0.0], ChannelCount::MONO).unwrap();
    assert_eq!(
        encoder.encode(mono, &mut file).unwrap_err(),
        EncodeError::ChannelCountMismatch {
            expected: ChannelCount::STEREO,
            found: ChannelCount::MONO,
        }
    );
    for sample in [f32::NAN, 1024.1] {
        let samples = [0.0, 0.0, 0.0, sample];
        let error = encoder.encode(stereo_block(&samples), &mut file);
        assert_eq!(error.unwrap_err(), EncodeError::InvalidSample);
    }
    encoder.finish(&mut file);
    assert!(file == encode_in_blocks(&samples, 5000));
}

#[test]
fn options() {
    let samples = noise(5000, 0.5);
    let mut options = EncoderOptions::new();
    let fields = [CommentField::new("TITLE", "Morning")];
    options
        .quality(Quality::MIN)
        .comment_fields(&fields)
        .unwrap();
    let mut encoder = options.encoder(stereo()).unwrap();
    let mut file = Vec::new();
    let block = Interleaved::new(&samples, ChannelCount::STEREO).unwrap();
    encoder.encode(block, &mut file).unwrap();
    encoder.finish(&mut file);
    assert!(file == options.encode(&buffer(&samples)).unwrap());

    let spec = SignalSpec::new(ChannelMap::EMPTY, SampleRate::HZ_44100);
    assert_eq!(
        options.encoder(spec).unwrap_err(),
        SpecError::UnsupportedChannelMap
    );
}

#[cfg(feature = "std")]
mod writer {
    use std::cell::Cell;
    use std::io::{self, Write};

    use tutti_vorbis::{WriteError, Writer};

    use super::*;

    /// A disk that accepts a few bytes at a time while it is not full.
    struct Disk<'a> {
        free: &'a Cell<usize>,
        bytes: Vec<u8>,
    }

    impl Write for Disk<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let len = bytes.len().min(1000).min(self.free.get());
            if len == 0 {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.free.set(self.free.get() - len);
            self.bytes.extend_from_slice(&bytes[..len]);
            Ok(len)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The bytes that could not be written are written later.
    #[test]
    fn full_disk() {
        let samples = noise(ENOUGH_FRAMES / 2 + 200_000, 0.5);
        let free = Cell::new(5555);
        let disk = Disk {
            free: &free,
            bytes: Vec::new(),
        };
        let mut writer = Writer::new(disk, stereo(), Quality::default()).unwrap();
        let mut error_count = 0;
        for block in samples.chunks(2 * 50_000) {
            let block = Interleaved::new(block, ChannelCount::STEREO).unwrap();
            if let Err(error) = writer.encode(block) {
                assert!(matches!(error, WriteError::Io(_)));
                error_count += 1;
            }
            free.set(if error_count < 3 { 5555 } else { usize::MAX });
        }
        assert_eq!(writer.position().get(), samples.len() as u64 / 2);
        assert_eq!(error_count, 3);
        assert!(writer.finish().unwrap().bytes == encode_in_blocks(&samples, 4096));

        let writer = Writer::new(Vec::new(), stereo(), Quality::default()).unwrap();
        assert!(writer.finish().unwrap() == encode_in_blocks(&[], 1));
        let free = Cell::new(100);
        let disk = Disk {
            free: &free,
            bytes: Vec::new(),
        };
        let writer = EncoderOptions::new().writer(disk, stereo()).unwrap();
        assert!(matches!(writer.finish().map(drop), Err(WriteError::Io(_))));
    }
}
