//! Tests for the instrument in the `smpl` chunk.

use std::num::NonZeroU32;

use tutti_units::{Cents, Frame};
use tutti_wav::{Header, Instrument, InstrumentError, InstrumentFault, LoopKind, decode};

use crate::parse_header::{format_chunk, wav_file};

/// Creates the contents of a `smpl` chunk with loops of the given type, start, last frame,
/// fraction and play count.
fn sampler_chunk(base_note: u32, pitch_fraction: u32, loops: &[[u32; 5]]) -> Vec<u8> {
    // The manufacturer, product, sample period and SMPTE fields are not zero, so that a field that
    // is read from the wrong position has a wrong value.
    let mut fields = vec![11, 12, 20_833, base_note, pitch_fraction, 30, 13];
    fields.extend([loops.len() as u32, 0]);
    for (index, fields_of_loop) in loops.iter().enumerate() {
        fields.push(1000 + index as u32);
        fields.extend(fields_of_loop);
    }
    fields.into_iter().flat_map(u32::to_le_bytes).collect()
}

/// Creates a file with the samples 1 and 2, followed by a `smpl` chunk.
fn file_with(sampler_chunk: &[u8]) -> Vec<u8> {
    wav_file(&[
        (b"fmt ", &format_chunk(1, 1, 2, 16)),
        (b"data", &[1, 0, 2, 0]),
        (b"smpl", sampler_chunk),
    ])
}

fn parse(sampler_chunk: &[u8]) -> Result<Instrument, InstrumentError> {
    Instrument::parse(&file_with(sampler_chunk)).map(|instrument| instrument.unwrap())
}

#[test]
fn base_note_and_loops() {
    let instrument = parse(&sampler_chunk(
        61,
        0x8000_0000,
        &[
            [0, 10, 19, 0x4000_0000, 3],
            [1, 20, 20, 0, 0],
            [2, 0, u32::MAX, 0, 1],
            [32, 5, 9, 0, 0],
        ],
    ))
    .unwrap();
    assert_eq!(instrument.base_note, Some(61));
    // The specification: 0x80000000 is half a semitone, or 50 cents.
    assert_eq!(instrument.base_note_offset, Cents::new(50.0));

    let kinds: Vec<_> = instrument.loops.iter().map(|each| each.kind).collect();
    assert_eq!(
        kinds,
        [
            LoopKind::Forward,
            LoopKind::Alternating,
            LoopKind::Backward,
            LoopKind::Other(32)
        ]
    );
    // The last frame is part of the loop.
    let frames: Vec<_> = instrument
        .loops
        .iter()
        .map(|each| each.frames.start.get()..each.frames.end.get())
        .collect();
    assert_eq!(frames, [10..20, 20..21, 0..1 << 32, 5..10]);
    assert_eq!(instrument.faults, []);
    assert_eq!(instrument.loops[0].fraction, 0.25);
    assert_eq!(instrument.loops[1].fraction, 0.0);
    let play_counts: Vec<_> = instrument
        .loops
        .iter()
        .map(|each| each.play_count)
        .collect();
    assert_eq!(
        play_counts,
        [NonZeroU32::new(3), None, NonZeroU32::new(1), None]
    );
}

/// `instrument.wav` was written by libsndfile 1.2.2, with loops that end before frames 9 and 5.
#[test]
fn file_of_another_program() {
    let file = include_bytes!("../data/instrument.wav");
    let instrument = Instrument::parse(file).unwrap().unwrap();
    assert_eq!(instrument.base_note, Some(61));
    assert_eq!(instrument.base_note_offset, Cents::new(25.0));
    let [first, second] = &instrument.loops[..] else {
        panic!("the file has two loops");
    };
    assert_eq!(first.kind, LoopKind::Forward);
    assert_eq!(first.frames, Frame::new(2)..Frame::new(9));
    assert_eq!(first.play_count, None);
    assert_eq!(second.kind, LoopKind::Alternating);
    assert_eq!(second.frames, Frame::new(3)..Frame::new(5));
    assert_eq!(second.play_count, NonZeroU32::new(3));
    assert_eq!(instrument.faults, []);
}

#[test]
fn chunk_before_the_samples() {
    let file = wav_file(&[
        (b"LIST", &[7; 5]),
        (b"smpl", &sampler_chunk(40, 0, &[])),
        (b"fmt ", &format_chunk(1, 1, 2, 16)),
        (b"data", &[1, 0]),
    ]);
    let instrument = Instrument::parse(&file).unwrap().unwrap();
    assert_eq!(instrument.base_note, Some(40));
    assert!(instrument.loops.is_empty());
}

#[test]
fn file_without_an_instrument() {
    let mut file = wav_file(&[
        (b"fmt ", &format_chunk(1, 1, 2, 16)),
        (b"data", &[1, 0, 2, 0]),
    ]);
    assert_eq!(Instrument::parse(&file), Ok(None));
    // Bytes after the `RIFF` chunk are not chunks of the file.
    file.extend_from_slice(b"TAG");
    assert_eq!(Instrument::parse(&file), Ok(None));
}

/// Sampler-specific data follows the loops, and some programs write unused space there.
#[test]
fn data_after_the_loops() {
    let mut chunk = sampler_chunk(60, 0, &[[0, 1, 1, 0, 0]]);
    chunk.extend_from_slice(&[9; 24]);
    let instrument = parse(&chunk).unwrap();
    assert_eq!(instrument.loops.len(), 1);
    assert_eq!(instrument.loops[0].frames, Frame::new(1)..Frame::new(2));
}

/// An invalid field does not affect the others.
#[test]
fn invalid_fields() {
    let instrument = parse(&sampler_chunk(
        256 + 60,
        0x4000_0000,
        &[[0, 0, 1, 0, 0], [0, 9, 8, 0, 0], [1, 4, 5, 0, 0]],
    ))
    .unwrap();
    assert_eq!(instrument.base_note, None);
    assert_eq!(instrument.base_note_offset, Cents::new(25.0));
    assert_eq!(
        instrument.faults,
        [
            InstrumentFault::InvalidBaseNote(316),
            InstrumentFault::InvalidLoop {
                index: 1,
                start: 9,
                last: 8
            },
        ]
    );
    assert_eq!(instrument.loops.len(), 2);
    assert_eq!(instrument.loops[1].kind, LoopKind::Alternating);
    assert_eq!(
        parse(&sampler_chunk(127, 0, &[])).unwrap().base_note,
        Some(127)
    );
    assert_eq!(parse(&sampler_chunk(128, 0, &[])).unwrap().base_note, None);
}

/// A chunk that is too short is an error, but the samples can still be decoded.
#[test]
fn short_chunks() {
    let mut too_many_loops = sampler_chunk(60, 0, &[[0, 0, 1, 0, 0]]);
    too_many_loops[28] = 2;
    let mut most_loops = sampler_chunk(60, 0, &[]);
    most_loops[28..32].copy_from_slice(&[0xFF; 4]);
    let too_short = |expected, found| InstrumentError::ChunkTooShort { expected, found };
    let cases = [
        (sampler_chunk(60, 0, &[])[..35].to_vec(), too_short(36, 35)),
        (too_many_loops, too_short(84, 60)),
        (most_loops, too_short(36 + 24 * 0xFFFF_FFFF, 36)),
    ];
    for (chunk, error) in cases {
        let file = file_with(&chunk);
        assert_eq!(Instrument::parse(&file), Err(error));
        let audio = decode(&file).unwrap().into_audio_buf::<i16>();
        assert_eq!(audio.as_planes().plane(0), [1, 2]);
    }
}

/// The stored size does not change which chunks are read, but a wrong one is a fault.
#[test]
fn size_of_the_file() {
    let sampler_chunk = sampler_chunk(128, 0, &[[0, 0, 1, 0, 0]]);
    let mut file = file_with(&sampler_chunk);
    let found = file.len() as u64;
    let exact = found as u32 - 8;
    // The size before the `smpl` chunk was appended.
    let old = exact - 8 - sampler_chunk.len() as u32;
    for stored in [exact, 0, 4, old, exact - 1, exact + 8, u32::MAX] {
        file[4..8].copy_from_slice(&stored.to_le_bytes());
        let stated = u64::from(stored) + 8;
        let header = Header::parse(&file).unwrap();
        assert_eq!(header.stated_file_len(), stated);
        assert_eq!(header.frames(), Frame::new(2));

        let mut faults = vec![InstrumentFault::InvalidBaseNote(128)];
        if stored != exact {
            faults.insert(0, InstrumentFault::FileLenMismatch { stated, found });
        }
        let instrument = Instrument::parse(&file).unwrap().unwrap();
        assert_eq!(instrument.loops.len(), 1);
        assert_eq!(instrument.faults, faults, "stored size {stored}");
    }
}

/// Bytes after the stated end are not an error, even if they look like an incomplete chunk.
#[test]
fn bytes_after_the_stated_end() {
    let file = wav_file(&[(b"fmt ", &format_chunk(1, 1, 2, 16)), (b"data", &[1, 0])]);
    for bytes in [&b"TAG"[..], b"TAG with a title"] {
        let file = [&file, bytes].concat();
        assert_eq!(Instrument::parse(&file), Ok(None));
    }
    // Before the stated end, it is an incomplete chunk.
    let mut file = [&file, &b"TAG with a title"[..]].concat();
    let stored = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&stored.to_le_bytes());
    assert!(matches!(
        Instrument::parse(&file),
        Err(InstrumentError::Truncated { .. })
    ));
}

/// The stated size can include a few bytes that are too few for a chunk, or a missing padding byte.
#[test]
fn end_of_the_file() {
    let format = format_chunk(1, 1, 1, 8);
    let file = wav_file(&[(b"fmt ", &format), (b"data", &[1, 2])]);
    for extra in 1..8 {
        let mut file = file.clone();
        file.resize(file.len() + extra, 0);
        let stored = file.len() as u32 - 8;
        file[4..8].copy_from_slice(&stored.to_le_bytes());
        assert_eq!(Instrument::parse(&file), Ok(None), "{extra} bytes");
    }
    let mut file = wav_file(&[(b"fmt ", &format), (b"data", &[1, 2, 3])]);
    assert_eq!(file.pop(), Some(0));
    assert_eq!(Instrument::parse(&file), Ok(None));
}

#[test]
fn repeated_chunk() {
    let file = wav_file(&[
        (b"smpl", &sampler_chunk(1, 0, &[])),
        (b"smpl", &sampler_chunk(2, 0, &[])),
    ]);
    let instrument = Instrument::parse(&file).unwrap().unwrap();
    assert_eq!(instrument.base_note, Some(1));
}

#[test]
fn empty_chunk() {
    let error = InstrumentError::ChunkTooShort {
        expected: 36,
        found: 0,
    };
    assert_eq!(Instrument::parse(&file_with(&[])), Err(error));
}

#[test]
fn other_riff_file() {
    let mut file = file_with(&sampler_chunk(60, 0, &[]));
    file[8..12].copy_from_slice(b"AVI ");
    assert_eq!(Instrument::parse(&file), Err(InstrumentError::NotWav));
}

#[test]
fn incomplete_files() {
    let file = file_with(&sampler_chunk(60, 0, &[[0, 0, 1, 0, 0]]));
    for len in 0..12 {
        assert_eq!(
            Instrument::parse(&file[..len]),
            Err(InstrumentError::NotWav)
        );
    }
    // Between chunks, only the stated size shows that the file is incomplete.
    let chunk_starts = [12, 36, 48];
    for len in chunk_starts {
        assert_eq!(Instrument::parse(&file[..len]), Ok(None));
    }
    let header = Header::parse(&file[..48]).unwrap();
    assert_eq!(header.stated_file_len(), file.len() as u64);
    for len in (12..file.len()).filter(|len| !chunk_starts.contains(len)) {
        let Err(InstrumentError::Truncated { needed }) = Instrument::parse(&file[..len]) else {
            panic!("{len} bytes are not enough");
        };
        assert!(needed > len as u64 && needed <= file.len() as u64);
    }
    assert!(Instrument::parse(&file).unwrap().is_some());
}
