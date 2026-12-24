//! Tests for the instrument in the `smpl` chunk.

use std::num::NonZeroU32;

use tutti_units::{Cents, Frame};
use tutti_wav::{Instrument, InstrumentError, InstrumentFault, LoopKind, decode};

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

/// Some programs store the size of the whole file, instead of the size after this field.
#[test]
fn size_of_the_whole_file() {
    let mut file = file_with(&sampler_chunk(60, 0, &[]));
    let file_len = file.len() as u32;
    file[4..8].copy_from_slice(&file_len.to_le_bytes());
    assert!(Instrument::parse(&file).unwrap().is_some());

    let end = file.len() - 44;
    file.truncate(end);
    file[4..8].copy_from_slice(&(end as u32).to_le_bytes());
    assert_eq!(Instrument::parse(&file), Ok(None));
    file[4..8].copy_from_slice(&(end as u32 + 1).to_le_bytes());
    assert_eq!(
        Instrument::parse(&file),
        Err(InstrumentError::Truncated {
            needed: end as u64 + 8
        })
    );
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
    for len in 12..file.len() {
        let Err(InstrumentError::Truncated { needed }) = Instrument::parse(&file[..len]) else {
            panic!("{len} bytes are not enough");
        };
        assert!(needed > len as u64 && needed <= file.len() as u64);
    }
    assert!(Instrument::parse(&file).unwrap().is_some());
}
