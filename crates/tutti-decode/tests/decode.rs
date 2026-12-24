//! Integration tests for `tutti-decode`.
//!
//! The files in `tests/data` were created with `flac` 1.5.0, `lame` and `libvorbis` from the signals
//! that [`integer_signal`] and [`tone_signal`] return.

use std::io::Cursor;

use tutti_buffers::{
    AudioBuf, ChannelCount, ChannelMap, I24, InterleavedMut, Sample, SampleFormat, SoundSystem,
    Speaker, SpeakerArrangement,
};
use tutti_decode::{DecodeError, Decoder, decode};
use tutti_units::{Frame, Samples};

const I8_FLAC: &[u8] = include_bytes!("data/i8.flac");
const I12_FLAC: &[u8] = include_bytes!("data/i12.flac");
/// Six channels with a speaker mask of `0x60F`.
const I16_FLAC: &[u8] = include_bytes!("data/i16.flac");
const I24_FLAC: &[u8] = include_bytes!("data/i24.flac");
const I32_FLAC: &[u8] = include_bytes!("data/i32.flac");
const STEREO_MP3: &[u8] = include_bytes!("data/stereo.mp3");
/// A mono file without a LAME tag.
const UNTAGGED_MP3: &[u8] = include_bytes!("data/untagged.mp3");
const STEREO_OGG: &[u8] = include_bytes!("data/stereo.ogg");
/// Six channels.
const SURROUND_OGG: &[u8] = include_bytes!("data/surround.ogg");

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

/// Returns the sample of a sine wave whose frequency depends on the channel.
fn tone_signal(frame: usize, channel: usize, rate: f64) -> f64 {
    let frequency = (200 + 100 * channel) as f64;
    16000.0 / 32768.0 * (std::f64::consts::TAU * frequency * frame as f64 / rate).sin()
}

fn interleave<S: Sample>(audio: &AudioBuf<S>) -> Vec<S> {
    let mut samples = vec![S::SILENCE; audio.frames().get() * audio.channels().count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    samples
}

fn decode_block<S: Sample>(
    decoder: &mut Decoder<'_>,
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
fn flac_samples_are_exact() {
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
fn twelve_bit_flac() {
    let audio = decode(I12_FLAC).unwrap();
    assert_eq!(audio.format(), SampleFormat::I16);
    let samples = interleave(&audio.into_audio_buf::<i16>());
    let expected = integer_signal(12, 2, 5000).into_iter().map(|s| s << 4);
    assert!(samples.into_iter().map(i64::from).eq(expected));
}

/// Checks that the frames that the encoder added are removed, and that the channels are in the
/// order of the channel map.
#[test]
fn lossy_files_match_the_signal() {
    for (file, rate, channel_order) in [
        (STEREO_MP3, 44_100.0, &[0, 1][..]),
        (STEREO_OGG, 44_100.0, &[0, 1]),
    ] {
        let audio = decode(file).unwrap();
        assert_eq!(audio.format(), SampleFormat::F32);
        assert_eq!(audio.frames(), Samples::new(30_000));
        assert_eq!(audio.spec().rate.get(), rate);
        let samples = interleave(&audio.into_audio_buf::<f32>());
        for (frame, samples) in samples.chunks(channel_order.len()).enumerate() {
            // The signal starts and ends abruptly, which is less accurate.
            if !(2000..28_000).contains(&frame) {
                continue;
            }
            for (sample, &channel) in samples.iter().zip(channel_order) {
                let difference = f64::from(*sample) - tone_signal(frame, channel, rate);
                assert!(
                    difference.abs() < 0.03,
                    "frame {frame}, channel {channel}: {difference}"
                );
            }
        }
    }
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
    assert_eq!(channel_map(UNTAGGED_MP3), ChannelMap::MONO);
    assert_eq!(channel_map(STEREO_MP3), ChannelMap::STEREO);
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

#[test]
fn length() {
    let frames = |file| Decoder::new(Cursor::new(file)).unwrap().frames();
    assert_eq!(frames(I24_FLAC), Some(Frame::new(10_000)));
    assert_eq!(frames(STEREO_MP3), Some(Frame::new(30_000)));
    assert_eq!(frames(STEREO_OGG), Some(Frame::new(30_000)));
    assert_eq!(frames(UNTAGGED_MP3), None);
    // Without a tag, the added frames are part of the signal.
    assert!(decode(UNTAGGED_MP3).unwrap().frames().get() > 30_000);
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
    check_blocks_and_seeking::<f32>(STEREO_MP3);
    check_blocks_and_seeking::<f32>(UNTAGGED_MP3);
    check_blocks_and_seeking::<f32>(STEREO_OGG);
}

/// Adds `offset` to the granule position of every Ogg page with audio.
fn shift_ogg(file: &[u8], offset: u64) -> Vec<u8> {
    let mut file = file.to_vec();
    let mut start = 0;
    while start < file.len() {
        let segment_count = usize::from(file[start + 26]);
        let segments = &file[start + 27..start + 27 + segment_count];
        let len = segments.iter().map(|&len| usize::from(len)).sum::<usize>();
        let page = &mut file[start..][..27 + segment_count + len];
        start += page.len();
        let position = u64::from_le_bytes(page[6..14].try_into().unwrap());
        if position != 0 && position != u64::MAX {
            page[6..14].copy_from_slice(&(position + offset).to_le_bytes());
        }
        page[22..26].fill(0);
        let checksum = page.iter().fold(0u32, |checksum, &byte| {
            (0..8).fold(checksum ^ u32::from(byte) << 24, |checksum, _| {
                checksum << 1 ^ if checksum >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
            })
        });
        page[22..26].copy_from_slice(&checksum.to_le_bytes());
    }
    file
}

/// The first frame of a recording of a stream has a position after zero.
#[test]
fn ogg_file_with_later_start() {
    let expected = decode(STEREO_OGG).unwrap();
    let file = shift_ogg(STEREO_OGG, 1_000_000);
    assert_eq!(
        Decoder::new(Cursor::new(&file)).unwrap().frames(),
        Some(Frame::new(30_000))
    );
    assert!(decode(&file).unwrap() == expected);
    check_blocks_and_seeking::<f32>(&file);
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
            decoder.seek(Frame::new(9000)).ok();
            let result = decode_block::<I24>(&mut decoder, 100);
            assert_eq!(result.is_ok(), len == I24_FLAC.len());
        }
    }
}

#[test]
fn damaged_file() {
    let mut file = I24_FLAC.to_vec();
    let middle = file.len() / 2;
    file[middle..middle + 100].fill(0);
    assert!(decode(&file).is_err());
}

/// The packet before the position is decoded, but an error in it is not relevant.
#[test]
fn seek_past_damaged_packet() {
    let mut file = STEREO_MP3.to_vec();
    let middle = file.len() / 2;
    let header = file[middle..]
        .windows(2)
        .position(|bytes| bytes == [0xFF, 0xFB])
        .unwrap();
    file[middle + header + 4..][..32].fill(0xFF);

    let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
    decode_block::<f32>(&mut decoder, 30_000).unwrap_err();
    let next = decoder.position().get() + 1152;
    decoder.seek(Frame::new(next)).unwrap();
    assert_eq!(decode_block::<f32>(&mut decoder, 500).unwrap().len(), 1000);
}

#[test]
fn unsupported_files() {
    let wav = [b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0".as_slice(), &[0; 5000]].concat();
    for file in [&b""[..], b"fLaC", b"text", &[0; 100_000], &wav] {
        assert!(decode(file).is_err());
    }
    // More than two channels, which `symphonia` decodes incorrectly.
    assert!(matches!(
        decode(SURROUND_OGG),
        Err(DecodeError::UnsupportedFormat)
    ));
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
