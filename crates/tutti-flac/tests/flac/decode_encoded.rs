//! Tests of decoding files that this crate encoded.

use tutti_buffers::{
    AnyAudioBuf, AudioBuf, ChannelMap, I24, Interleaved, Origin, PlanesBuf, SoundSystem, Speaker,
    SpeakerArrangement,
};
use tutti_flac::{DecodeError, Decoder, Encoder, FlacSample, SliceReader, decode, encode};
use tutti_units::Frame;

use crate::decode_blocks::{check_blocks_and_seeking, decode_block};
use crate::{discrete, spec, test_audio};

#[test]
fn blocks_and_seeking_with_binary_search() {
    // This file is large enough for a binary search.
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 300_000);
    let file = encode(&audio).unwrap();
    assert!(file.len() > 200_000);
    check_blocks_and_seeking::<i16>(&file);
}

#[test]
fn decode_encoded_files() {
    fn check<S: FlacSample>()
    where
        AnyAudioBuf: From<AudioBuf<S>>,
    {
        let speakers = SpeakerArrangement::new([Speaker::LowFrequency, Speaker::Unassigned]);
        let mut channel_maps: Vec<ChannelMap> = (1..=8).map(discrete).collect();
        channel_maps.extend([
            ChannelMap::MONO,
            ChannelMap::STEREO,
            SoundSystem::Surround51.into(),
            speakers.unwrap().into(),
        ]);
        for channel_map in channel_maps {
            for frames in [0, 1, 5, 4096, 9000] {
                let audio = test_audio::<S>(spec(channel_map), frames);
                assert!(decode(&encode(&audio).unwrap()).unwrap() == audio.into());
            }
        }
    }
    check::<i8>();
    check::<i16>();
    check::<I24>();
    check::<i32>();
}

/// The length is unknown if the header is not updated at the end.
#[test]
fn unknown_length() {
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 10_000);
    let mut file = encode(&audio).unwrap();
    let header = Encoder::<i16>::new(audio.spec()).unwrap().header();
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    assert_eq!(
        Decoder::new(SliceReader::new(&file)).unwrap().frames(),
        None
    );
    assert!(decode(&file).unwrap() == audio.into());
    check_blocks_and_seeking::<i16>(&file);
    file.pop();
    assert!(matches!(
        decode(&file),
        Err(DecodeError::InvalidData("the last frame is incomplete"))
    ));
}

#[test]
fn seek_to_start_with_file_after_end() {
    // One frame each that is too large to be found without the binary search.
    let spec = spec(discrete(8));
    let file = |seed: u32| {
        let mut value = seed;
        let samples: Vec<i16> = (0..4096 * 8)
            .map(|_| {
                value = value.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (value >> 16) as i16
            })
            .collect();
        let block = Interleaved::new(&samples, spec.channels.channels()).unwrap();
        let planes = PlanesBuf::from_interleaved(block);
        let audio = AudioBuf::from_parts(planes, spec, Origin::Stated).unwrap();
        (samples, encode(&audio).unwrap())
    };
    let (samples, mut bytes) = file(1);
    bytes.extend(file(2).1);

    let mut decoder = Decoder::new(SliceReader::new(&bytes)).unwrap();
    for position in [0, 1, 4095] {
        decoder.seek(Frame::new(position as u64)).unwrap();
        let block = decode_block::<i16>(&mut decoder, 1).unwrap();
        assert_eq!(block, samples[position * 8..][..8]);
    }
}
