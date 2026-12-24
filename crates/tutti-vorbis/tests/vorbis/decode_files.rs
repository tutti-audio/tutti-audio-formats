//! Tests of blocks, positions and pages.

use tutti_buffers::Speaker::{
    BackLeft, BackRight, FrontCenter, FrontLeft, FrontRight, LowFrequency,
};
use tutti_buffers::{ChannelMap, InterleavedMut, SignalSpec, SpeakerArrangement};
use tutti_units::SampleRate;
use tutti_vorbis::{DecodeError, Decoder, SliceReader};

use crate::ogg::{Options, Stream};
use crate::{
    MONO, STEREO, SURROUND, assert_seeking_is_exact, assert_similar, decode, decode_with,
    decode_with_lewton,
};

/// The files were created with the reference encoder, and contain blocks of both sizes.
#[test]
fn samples_match_other_implementation() {
    for (file, frames) in [(MONO, 22_050), (STEREO, 44_100), (SURROUND, 22_050)] {
        let samples = decode(file);
        let audio = tutti_vorbis::decode(file).unwrap();
        assert_eq!(audio.frames().get(), frames);
        assert_eq!(samples.len() % frames, 0);
        assert_similar(&samples, &decode_with_lewton(file));
        let channel_count = samples.len() / frames;
        for (channel, plane) in audio.as_planes().iter().enumerate() {
            let expected = samples.iter().skip(channel).step_by(channel_count);
            assert!(plane.iter().eq(expected));
        }
    }
}

#[test]
fn specs() {
    let spec = |file| Decoder::new(SliceReader::new(file)).unwrap().spec();
    let rate = |hertz: u32| SampleRate::new(hertz.into()).unwrap();
    assert_eq!(spec(MONO), SignalSpec::new(ChannelMap::MONO, rate(22_050)));
    let stereo = SignalSpec::new(ChannelMap::STEREO, rate(44_100));
    assert_eq!(spec(STEREO), stereo);
    let speakers = [
        FrontLeft,
        FrontCenter,
        FrontRight,
        BackLeft,
        BackRight,
        LowFrequency,
    ];
    let speakers = SpeakerArrangement::new(speakers).unwrap();
    let surround = SignalSpec::new(ChannelMap::Speakers(speakers), rate(44_100));
    assert_eq!(spec(SURROUND), surround);
}

#[test]
fn blocks_of_any_size() {
    let expected = decode(STEREO);
    for frames_per_block in [1, 7, 128, 5000, 100_000] {
        let mut decoder = Decoder::new(SliceReader::new(STEREO)).unwrap();
        let (samples, error) = decode_with(&mut decoder, frames_per_block);
        assert!(error.is_none());
        assert!(samples == expected, "{frames_per_block}");
    }
}

#[test]
fn channel_count_mismatch() {
    let mut decoder = Decoder::new(SliceReader::new(STEREO)).unwrap();
    let mut block = [0.0; 4];
    assert!(matches!(
        decoder.decode(InterleavedMut::mono(&mut block)),
        Err(DecodeError::ChannelCountMismatch { .. })
    ));
}

/// The division into pages does not change the samples.
#[test]
fn pages_of_any_size() {
    for file in [MONO, STEREO, SURROUND] {
        let stream = Stream::from_file(file);
        let removed_at_end = stream.ends().last().unwrap()
            - Decoder::new(SliceReader::new(file))
                .unwrap()
                .frames()
                .unwrap()
                .get() as i64;
        let expected = decode(file);
        for (segments_per_page, packets_per_page) in
            [(1, 1), (1, 9), (2, 9), (3, 2), (255, 1), (255, 1000)]
        {
            let file = stream.to_file(Options {
                segments_per_page,
                packets_per_page,
                removed_at_end,
                ..Options::default()
            });
            assert!(decode(&file) == expected);
            let frames = Decoder::new(SliceReader::new(&file))
                .unwrap()
                .frames()
                .unwrap()
                .get();
            let near_end = frames - 1500..frames + 3;
            assert_seeking_is_exact(&file, (0..frames).step_by(499).chain(near_end.step_by(41)));
        }
    }
}

/// Seeking in a file that is large enough for a binary search.
#[test]
fn seek_in_large_file() {
    let mut stream = Stream::from_file(STEREO);
    stream.repeat(30);
    for segments_per_page in [2, 17, 255] {
        let file = stream.to_file(Options {
            segments_per_page,
            removed_at_end: 100,
            ..Options::default()
        });
        assert!(file.len() > 300_000);
        let frames = *stream.ends().last().unwrap() as u64 - 100;
        let positions = (0..frames / 31_013).rev().map(|index| index * 31_013);
        assert_seeking_is_exact(&file, positions.chain((frames - 9000..frames).step_by(997)));
    }
}

/// The position at the end of the first page states how many samples to remove at the start, or
/// where a recording of a longer stream begins.
#[test]
fn stream_start() {
    let stream = Stream::from_file(STEREO);
    let expected = stream.to_file(Options::default());
    let expected = decode(&expected);
    for (start, removed) in [(-100, 100), (-1, 1), (1_000_000, 0), (i64::MAX / 2, 0)] {
        let file = stream.to_file(Options {
            start,
            packets_per_page: 3,
            ..Options::default()
        });
        assert!(decode(&file) == expected[removed * 2..], "{start}");
        assert_seeking_is_exact(&file, (0..44_100).step_by(4001));
    }
}

/// In a stream of one page, its position states the samples to remove at the end.
#[test]
fn single_page() {
    let mut stream = Stream::from_file(STEREO);
    stream.packets.truncate(5);
    let file = |removed_at_end| {
        stream.to_file(Options {
            segments_per_page: 255,
            removed_at_end,
            ..Options::default()
        })
    };
    let expected = decode(&file(0));
    assert!(decode(&file(300)) == expected[..expected.len() - 600]);
    // More than one packet can be removed.
    let len = *stream.ends().last().unwrap();
    assert!(decode(&file(len - 10)) == expected[..20]);
    assert_seeking_is_exact(&file(300), 0..200);
}

#[test]
fn no_audio() {
    let mut stream = Stream::from_file(STEREO);
    for packet_count in [0, 1] {
        stream.packets.truncate(packet_count);
        let file = stream.to_file(Options::default());
        assert_eq!(decode(&file), []);
        assert_seeking_is_exact(&file, [0, 5]);
    }
}

/// Packets that are not audio are ignored.
#[test]
fn other_packets() {
    let stream = Stream::from_file(MONO);
    let expected = decode(&stream.to_file(Options::default()));
    // A page with a comment packet and an empty packet, between two other pages.
    let ends = stream.ends();
    let mut first = stream.clone();
    first.packets.truncate(10);
    let first = first.to_file(Options::default());
    let last_page = crate::ogg::page_ranges(&first).pop().unwrap();
    let mut file = first[..last_page.start].to_vec();
    let mut sequence = 0;
    let mut page = |flags, end, packets: &[&[u8]]| {
        let lens = packets.iter().flat_map(|packet| {
            let full = std::iter::repeat_n(255, packet.len() / 255);
            full.chain([(packet.len() % 255) as u8])
        });
        sequence += 1;
        let first_sequence = crate::ogg::page_ranges(&first).len() as u32 - 1;
        let lens: Vec<u8> = lens.collect();
        let sequence = first_sequence + sequence - 1;
        crate::ogg::page(flags, end, 7, sequence, &lens, &packets.concat())
    };
    let packets: Vec<&[u8]> = stream.packets.iter().map(|packet| &packet[..]).collect();
    file.extend(page(0, ends[9], &packets[..10]));
    file.extend(page(0, ends[9], &[&stream.headers[1], &[]]));
    file.extend(page(4, *ends.last().unwrap(), &packets[10..]));
    assert!(decode(&file) == expected);
    assert_seeking_is_exact(&file, (0..20_000).step_by(333));
}
