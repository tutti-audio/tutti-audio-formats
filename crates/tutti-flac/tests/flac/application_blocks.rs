//! Tests of the application metadata blocks.
//!
//! The files were created with `flac --keep-foreign-metadata` 1.5.0 from a WAV and an AIFF file with
//! 100 samples and a loop from frame 20 to 80.

use tutti_flac::{ApplicationBlock, DecodeError, Decoder, SliceReader};
use tutti_units::Frame;

use crate::decode_blocks::decode_block;

const WAV_CHUNKS_FLAC: &[u8] = include_bytes!("../data/wav_chunks.flac");
const AIFF_CHUNKS_FLAC: &[u8] = include_bytes!("../data/aiff_chunks.flac");

/// Returns the first 42 bytes of a file, which have its stream information as the only block.
fn stream_info() -> Vec<u8> {
    WAV_CHUNKS_FLAC[..42].to_vec()
}

fn push_block(file: &mut Vec<u8>, block_type: u8, contents: &[u8]) {
    file.push(block_type);
    file.extend_from_slice(&(contents.len() as u32).to_be_bytes()[1..]);
    file.extend_from_slice(contents);
}

fn blocks(file: &[u8]) -> Result<Vec<ApplicationBlock>, DecodeError> {
    Decoder::new(SliceReader::new(file))
        .unwrap()
        .application_blocks()
}

#[test]
fn chunks_of_a_wav_file() {
    let blocks = blocks(WAV_CHUNKS_FLAC).unwrap();
    assert!(blocks.iter().all(|block| &block.id == b"riff"));
    let starts: Vec<_> = blocks.iter().map(|block| &block.data[..4]).collect();
    assert_eq!(
        starts,
        [b"RIFF", b"fmt ", b"data", b"cue ", b"LIST", b"smpl"]
    );
    // The chunk of the samples only has its header.
    assert_eq!(blocks[2].data, b"data\xC8\0\0\0");
    let sampler = &blocks[5].data;
    assert_eq!(sampler.len(), 8 + 36 + 24);
    assert_eq!(sampler[20], 61, "the base note");
    assert_eq!((sampler[52], sampler[56]), (20, 79), "the loop");
}

#[test]
fn chunks_of_an_aiff_file() {
    let blocks = blocks(AIFF_CHUNKS_FLAC).unwrap();
    assert!(blocks.iter().all(|block| &block.id == b"aiff"));
    let starts: Vec<_> = blocks.iter().map(|block| &block.data[..4]).collect();
    assert_eq!(starts, [b"FORM", b"COMM", b"SSND", b"MARK", b"INST"]);
    let instrument = b"INST\0\0\0\x14\x3D\0\0\x7F\x01\x7F\0\0\0\x01\0\x01\0\x02\0\0\0\0\0\0";
    assert_eq!(blocks[4].data, instrument);
}

#[test]
fn blocks_between_others() {
    let mut file = stream_info();
    push_block(&mut file, 1, &[0; 100]);
    push_block(&mut file, 2, b"abcd");
    push_block(&mut file, 6, b"xxxx a picture");
    let data = vec![7; 100_000];
    push_block(&mut file, 2, &[b"efgh", &data[..]].concat());
    push_block(&mut file, 0x80 | 1, &[]);
    let expected = [
        ApplicationBlock {
            id: *b"abcd",
            data: Vec::new(),
        },
        ApplicationBlock { id: *b"efgh", data },
    ];
    assert!(blocks(&file).unwrap() == expected);

    // An ID3 tag can precede the file.
    let tag = [b"ID3\x04\0\0\0\0\0\x05", &[9; 5][..]].concat();
    assert!(blocks(&[&tag, &file[..]].concat()).unwrap() == expected);
}

#[test]
fn file_without_blocks() {
    let mut file = stream_info();
    push_block(&mut file, 0x80 | 1, &[]);
    assert_eq!(blocks(&file).unwrap(), []);
}

/// The last block can be an application block. Without space for an identifier it is invalid.
#[test]
fn block_without_an_identifier() {
    let mut file = stream_info();
    push_block(&mut file, 0x80 | 2, b"abcd");
    assert_eq!(blocks(&file).unwrap().len(), 1);
    let mut file = stream_info();
    push_block(&mut file, 0x80 | 2, b"abc");
    assert!(matches!(blocks(&file), Err(DecodeError::InvalidData(_))));
}

#[test]
fn decode_after_an_error() {
    // The position of the first frame, after the last metadata block.
    let mut data_start = 4;
    loop {
        let header = &WAV_CHUNKS_FLAC[data_start..data_start + 4];
        data_start += 4 + u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
        if header[0] & 0x80 != 0 {
            break;
        }
    }
    let mut file = stream_info();
    push_block(&mut file, 0x80 | 2, b"abc");
    file.extend_from_slice(&WAV_CHUNKS_FLAC[data_start..]);

    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert!(decoder.application_blocks().is_err());
    let expected: Vec<i16> = (0..100).collect();
    assert_eq!(decode_block::<i16>(&mut decoder, 100).unwrap(), expected);
}

/// Another file after the end is not allowed, but does not matter without seeking.
#[cfg(feature = "std")]
#[test]
fn file_with_another_one_after_it() {
    use tutti_buffers::AudioBuf;
    use tutti_units::SampleRate;

    let samples = |offset| {
        (0..200_000)
            .map(|index| (index % 1000) as i16 + offset)
            .collect::<Vec<_>>()
    };
    let encode = |samples: &[i16]| {
        tutti_flac::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, samples)).unwrap()
    };
    let file = [encode(&samples(0)), encode(&samples(1))].concat();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let mut decoded = decode_block::<i16>(&mut decoder, 100_000).unwrap();
    assert_eq!(decoder.application_blocks().unwrap(), []);
    decoded.extend(decode_block::<i16>(&mut decoder, 100_000).unwrap());
    assert!(decoded == samples(0));
}

/// Reading the blocks does not change which samples are decoded next.
#[test]
fn position_is_unchanged() {
    let expected: Vec<i16> = (0..100).collect();
    let mut decoder = Decoder::new(SliceReader::new(WAV_CHUNKS_FLAC)).unwrap();
    for (start, end) in [(0, 30), (30, 31), (31, 100)] {
        assert_eq!(decoder.application_blocks().unwrap().len(), 6);
        assert_eq!(decoder.position(), Frame::new(start as u64));
        let samples = decode_block::<i16>(&mut decoder, end - start).unwrap();
        assert_eq!(samples, expected[start..end]);
    }
    decoder.application_blocks().unwrap();
    assert_eq!(decode_block::<i16>(&mut decoder, 1).unwrap(), []);
}
