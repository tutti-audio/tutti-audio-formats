//! The four laws of a format crate, as its repository's README states them.

use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelMap, I24, Interleaved, InterleavedMut};
use tutti_units::Frame;
use tutti_wav::{Encoder, Header, WavSample, decode, encode};

use crate::{audio, discrete, ramp, spec};

/// Law 1, over lengths around the chunk the whole-file functions convert at a time.
fn round_trips<S: WavSample>()
where
    AnyAudioBuf: From<AudioBuf<S>>,
{
    for map in [ChannelMap::MONO, ChannelMap::STEREO, discrete(3)] {
        for frames in [0, 1, 1023, 1024, 1025, 3000] {
            let audio = audio::<S>(spec(map), frames);
            let file = encode(&audio).unwrap();
            assert_eq!(file.len() % 2, 0, "a chunk is padded to an even length");
            assert_eq!(decode(&file).unwrap(), AnyAudioBuf::from(audio));
        }
    }
}

#[test]
fn a_file_decodes_to_the_audio_it_was_encoded_from() {
    round_trips::<u8>();
    round_trips::<i16>();
    round_trips::<I24>();
    round_trips::<i32>();
    round_trips::<f32>();
    round_trips::<f64>();
}

/// Values a conversion would change: full scale, a subnormal, a value past full scale and an
/// infinity.
#[test]
fn no_value_is_converted_on_the_way() {
    let samples = [f32::MIN_POSITIVE / 2.0, -7.5, f32::INFINITY, -0.0, f32::MAX];
    let mut out = Vec::new();
    let mut encoder = Encoder::new(spec(ChannelMap::MONO)).unwrap();
    encoder
        .encode(Interleaved::mono(&samples), &mut out)
        .unwrap();
    let bits: Vec<u8> = samples
        .iter()
        .flat_map(|s| s.to_bits().to_le_bytes())
        .collect();
    assert_eq!(out, bits);
}

/// Law 2.
#[test]
fn the_bytes_do_not_depend_on_the_blocks() {
    let channels = discrete(3);
    let samples = ramp::<I24>(channels.channels(), 50);
    let block = Interleaved::new(&samples, channels.channels()).unwrap();
    let mut files = [1, 7, 50].map(|size| {
        let mut encoder = Encoder::<I24>::new(spec(channels)).unwrap();
        let mut out = Vec::new();
        for start in (0..50).step_by(size) {
            assert_eq!(encoder.position(), Frame::new(start as u64));
            let part = block.slice(start..(start + size).min(50));
            encoder.encode(part, &mut out).unwrap();
        }
        let header = encoder.finish(&mut out);
        (header, out)
    });
    let whole = files.last_mut().unwrap().clone();
    assert_eq!(whole.1.len(), 50 * 9);
    assert!(files.iter().all(|file| *file == whole));
}

/// Law 3.
#[test]
fn a_run_of_frames_is_a_slice_of_the_whole() {
    let channels = ChannelMap::STEREO.channels();
    let samples = ramp::<i16>(channels, 20);
    let file = encode(&audio::<i16>(spec(ChannelMap::STEREO), 20)).unwrap();
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    for (start, end) in [(0, 20), (0, 1), (7, 13), (19, 20), (5, 5)] {
        let bytes = decoder.byte_range(Frame::new(start as u64)..Frame::new(end as u64));
        let mut block = vec![0i16; (end - start) * 2];
        decoder
            .decode(
                &file[bytes.start as usize..bytes.end as usize],
                InterleavedMut::new(&mut block, channels).unwrap(),
            )
            .unwrap();
        assert_eq!(block, samples[start * 2..end * 2]);
    }
}

#[test]
fn a_range_past_the_end_is_cut_to_it() {
    let file = encode(&audio::<i16>(spec(ChannelMap::MONO), 4)).unwrap();
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    let range = |a, b| decoder.byte_range(Frame::new(a)..Frame::new(b));
    assert_eq!(range(2, 100), 48..52);
    assert_eq!(range(9, 100), 52..52);
    let reversed = decoder.byte_range(Frame::new(3)..Frame::new(1));
    assert!(reversed.is_empty());
}
