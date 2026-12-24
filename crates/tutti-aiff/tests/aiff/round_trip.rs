//! Tests that encoding and decoding are exact inverses.

use tutti_aiff::{AiffSample, Encoder, Header, decode, encode};
use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap, I24, Interleaved, InterleavedMut};
use tutti_units::Frame;

use crate::{discrete, spec, test_audio, test_samples};

/// Checks lengths around the internal block size of 1024 frames.
fn check_round_trip<S: AiffSample>()
where
    AnyAudioBuf: From<AudioBuf<S>>,
{
    for map in [ChannelMap::MONO, ChannelMap::STEREO, discrete(3)] {
        for frames in [0, 1, 1023, 1024, 1025, 3000] {
            let audio = test_audio::<S>(spec(map), frames);
            let file = encode(&audio).unwrap();
            assert_eq!(file.len() % 2, 0, "file length is even");
            assert_eq!(decode(&file).unwrap(), AnyAudioBuf::from(audio));
        }
    }
}

#[test]
fn round_trip() {
    check_round_trip::<i8>();
    check_round_trip::<i16>();
    check_round_trip::<I24>();
    check_round_trip::<i32>();
    check_round_trip::<f32>();
    check_round_trip::<f64>();
}

/// Uses values that a conversion would clamp or round.
#[test]
fn encode_does_not_convert_samples() {
    let samples = [f32::MIN_POSITIVE / 2.0, -7.5, f32::INFINITY, -0.0, f32::MAX];
    let mut buf = Vec::new();
    let mut encoder = Encoder::new(spec(ChannelMap::MONO)).unwrap();
    encoder
        .encode(Interleaved::mono(&samples), &mut buf)
        .unwrap();
    let bits: Vec<u8> = samples
        .iter()
        .flat_map(|s| s.to_bits().to_be_bytes())
        .collect();
    assert_eq!(buf, bits);
}

#[test]
fn block_size_does_not_change_bytes() {
    let channels = discrete(3);
    let samples = test_samples::<I24>(channels.channels(), 50);
    let block = Interleaved::new(&samples, channels.channels()).unwrap();
    let mut files = [1, 7, 50].map(|size| {
        let mut encoder = Encoder::<I24>::new(spec(channels)).unwrap();
        let mut buf = Vec::new();
        for start in (0..50).step_by(size) {
            assert_eq!(encoder.position(), Frame::new(start as u64));
            let part = block.slice(start..(start + size).min(50));
            encoder.encode(part, &mut buf).unwrap();
        }
        let header = encoder.finish(&mut buf);
        (header, buf)
    });
    let whole = files.last_mut().unwrap().clone();
    assert_eq!(whole.1.len(), 50 * 9);
    assert!(files.iter().all(|file| *file == whole));
}

#[test]
fn decode_frame_range() {
    let channels = ChannelMap::STEREO.channels();
    let samples = test_samples::<i16>(channels, 20);
    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 20)).unwrap();
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    for (start, end) in [(0, 20), (0, 1), (7, 13), (19, 20), (5, 5)] {
        let bytes = decoder.byte_range(Frame::new(start as u64)..Frame::new(end as u64));
        let mut block = vec![0i16; (end - start) * 2];
        decoder
            .decode(
                Frame::new(start as u64),
                &file[bytes.start as usize..bytes.end as usize],
                InterleavedMut::new(&mut block, channels).unwrap(),
            )
            .unwrap();
        assert_eq!(block, samples[start * 2..end * 2]);
    }
}

#[test]
fn byte_range_past_end() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 4)).unwrap();
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    let range = |a, b| decoder.byte_range(Frame::new(a)..Frame::new(b));
    assert_eq!(range(2, 100), 58..62);
    assert_eq!(range(9, 100), 62..62);
    let reversed = decoder.byte_range(Frame::new(3)..Frame::new(1));
    assert!(reversed.is_empty());
}
