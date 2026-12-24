//! Tests of files with a wave list.

use tutti_buffers::InterleavedMut;
use tutti_units::{Frame, Samples};
use tutti_wav::{Header, HeaderError, MarkerFault, Markers, Segment, decode, encode, segments};

use crate::parse_header::{format_chunk, wav_file};
use crate::{spec, test_audio};

/// Returns the contents of a wave list.
fn wave_list(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    // The chunks after the header of a file.
    [b"wavl", &wav_file(chunks)[12..]].concat()
}

/// Returns a mono file with 16-bit samples.
fn file_with_list(list: &[u8]) -> Vec<u8> {
    let format = format_chunk(1, 1, 2, 16);
    wav_file(&[
        (b"fmt ", &format),
        (b"fact", &[9, 0, 0, 0]),
        (b"LIST", b"INFO"),
        (b"LIST", list),
    ])
}

/// Decodes all parts of a mono file, with the value that the format defines for silence.
fn decode_segments(file: &[u8]) -> Vec<i16> {
    let mut samples = Vec::new();
    for segment in segments(file).unwrap() {
        match segment.unwrap() {
            Segment::Samples(header) => {
                let decoder = header.decoder::<i16>().unwrap();
                let bytes = decoder.byte_range(Frame::ZERO..header.frames());
                let start = samples.len();
                samples.resize(start + header.frames().get() as usize, 0);
                let block = InterleavedMut::mono(&mut samples[start..]);
                let bytes = &file[bytes.start as usize..bytes.end as usize];
                decoder.decode(Frame::ZERO, bytes, block).unwrap();
            }
            Segment::Silence(frames) => {
                let last = samples.last().copied().unwrap_or(0);
                samples.resize(samples.len() + frames.get(), last);
            }
        }
    }
    samples
}

#[test]
fn samples_and_silence() {
    let file = file_with_list(&wave_list(&[
        (b"slnt", &[2, 0, 0, 0]),
        (b"data", &[1, 0, 2, 0, 3, 0]),
        (b"junk", b"odd"),
        (b"slnt", &[3, 0, 0, 0, 7]),
        (b"data", &[]),
        (b"data", &[4, 0]),
    ]));
    assert_eq!(decode_segments(&file), [0, 0, 1, 2, 3, 3, 3, 3, 4]);
    assert_eq!(Header::parse(&file), Err(HeaderError::WaveList));
    assert_eq!(decode(&file).unwrap_err(), HeaderError::WaveList.into());
    let empty = file_with_list(b"wavl");
    assert_eq!(segments(&empty).unwrap().count(), 0);
}

/// The number of frames in the `fact` chunk is that of the list, and does not limit one part.
#[test]
fn compressed_samples() {
    let mut format = format_chunk(0x11, 1, 8, 4);
    format.extend([2, 0, 9, 0]);
    let list = wave_list(&[(b"data", &[0; 16]), (b"data", &[0; 8])]);
    let file = wav_file(&[
        (b"fmt ", &format),
        (b"fact", &[5, 0, 0, 0]),
        (b"LIST", &list),
    ]);
    assert_eq!(decode_segments(&file), [0; 27]);
    let file = wav_file(&[
        (b"fmt ", &format),
        (b"fact", &[5, 0, 0, 0]),
        (b"data", &[0; 16]),
    ]);
    assert_eq!(decode_segments(&file), [0; 5]);
}

/// A file with one `data` chunk has one part, whose header is that of the file.
#[test]
fn file_without_a_list() {
    let mut file = encode(&test_audio::<i16>(spec(crate::discrete(1)), 7)).unwrap();
    file.extend(b"LIST\x04\0\0\0wavl");
    let header = Header::parse(&file).unwrap();
    let mut parts = segments(&file).unwrap();
    assert_eq!(parts.next(), Some(Ok(Segment::Samples(header))));
    assert_eq!(parts.next(), None);
}

#[test]
fn invalid_lists() {
    assert_eq!(segments(b"RIFX").unwrap_err(), HeaderError::NotWav);
    let no_format = wav_file(&[(b"LIST", b"wavl")]);
    let error = segments(&no_format).unwrap_err();
    assert_eq!(error, HeaderError::MissingFormatChunk);

    let file = file_with_list(&wave_list(&[(b"slnt", &[1, 0, 0]), (b"data", &[1, 0])]));
    let mut parts = segments(&file).unwrap();
    let error = HeaderError::SilenceChunkTooShort(3);
    assert_eq!(parts.next(), Some(Err(error)));
    assert_eq!(parts.next(), None);

    let list = wave_list(&[(b"slnt", &[1, 0, 0, 0]), (b"data", &[1, 0])]);
    let position = file_with_list(&list).len() as u64 - 10;
    // The list ends within the samples or the start of a chunk, which another one follows.
    for len in [list.len() - 1, list.len() - 3, list.len() - 9] {
        let mut file = file_with_list(&list);
        let size = file.len() - list.len() - 4;
        file[size..size + 4].copy_from_slice(&(len as u32).to_le_bytes());
        file.extend(b"junk\0\0\0\0");
        let mut parts = segments(&file).unwrap();
        assert!(matches!(parts.next(), Some(Ok(Segment::Silence(_)))));
        let error = HeaderError::ChunkExceedsWaveList { position };
        assert_eq!(parts.next(), Some(Err(error)));
        assert_eq!(parts.next(), None);
    }

    let file = file_with_list(&wave_list(&[
        (b"slnt", &[1, 0, 0, 0]),
        (b"slnt", &[2, 0, 0, 0]),
    ]));
    for missing in 1..=12 {
        let mut parts = segments(&file[..file.len() - missing]).unwrap();
        let silence = Segment::Silence(Samples::new(1));
        assert_eq!(parts.next(), Some(Ok(silence)));
        // The size is only known from the identifier and size of the chunk.
        let needed = if missing <= 4 {
            file.len()
        } else {
            file.len() - 4
        } as u64;
        assert_eq!(parts.next(), Some(Err(HeaderError::Truncated { needed })));
        assert_eq!(parts.next(), None);
    }
}

/// Samples and other chunks can also be incomplete.
#[test]
fn incomplete_parts() {
    for id in [b"data", b"junk"] {
        let file = file_with_list(&wave_list(&[(id, &[1; 6])]));
        let error = HeaderError::Truncated {
            needed: file.len() as u64,
        };
        let mut parts = segments(&file[..file.len() - 1]).unwrap();
        assert_eq!(parts.next(), Some(Err(error)));
        assert_eq!(parts.next(), None);
    }
    let file = encode(&test_audio::<i16>(spec(crate::discrete(1)), 7)).unwrap();
    let error = HeaderError::Truncated {
        needed: file.len() as u64,
    };
    let mut parts = segments(&file[..file.len() - 1]).unwrap();
    assert_eq!(parts.next(), Some(Err(error)));
}

/// The 64-bit size of the samples is only that of a file without a wave list.
#[test]
fn large_sizes() {
    let sizes = [[0xFF; 24].as_slice(), &[0; 4]].concat();
    let format = format_chunk(1, 1, 2, 16);
    let mut list = wave_list(&[(b"data", &[1, 0])]);
    list[8..12].fill(0xFF);
    let mut file = wav_file(&[(b"ds64", &sizes), (b"fmt ", &format), (b"LIST", &list)]);
    file[..4].copy_from_slice(b"RF64");
    let position = file.len() as u64 - 10;
    let error = HeaderError::ChunkExceedsWaveList { position };
    assert_eq!(segments(&file).unwrap().next(), Some(Err(error)));
}

/// Another list that is too short for its type, before a chunk with the same bytes.
#[test]
fn list_without_a_type() {
    let format = format_chunk(1, 1, 2, 16);
    let file = wav_file(&[
        (b"fmt ", &format),
        (b"LIST", b""),
        (b"wavl", b""),
        (b"data", &[1, 0]),
    ]);
    assert_eq!(Header::parse(&file).unwrap().frames(), Frame::new(1));
}

#[test]
fn markers() {
    let mut file = file_with_list(&wave_list(&[(b"slnt", &[9, 0, 0, 0])]));
    file.extend(b"cue \x34\0\0\0\x02\0\0\0");
    for (id, chunk) in [(1, b"slnt"), (2, b"data")] {
        file.extend([id, 0, 0, 0, 0, 0, 0, 0]);
        file.extend(chunk);
        file.extend([0; 12]);
    }
    let file_len = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&file_len.to_le_bytes());
    let markers = Markers::parse(&file).unwrap().unwrap();
    assert_eq!(markers.markers, []);
    let faults = [MarkerFault::InWaveList(1), MarkerFault::InWaveList(2)];
    assert_eq!(markers.faults, faults);
}
