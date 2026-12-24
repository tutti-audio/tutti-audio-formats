//! Tests for the instrument in the `INST` and `MARK` chunks.

use tutti_aiff::{
    Header, Instrument, InstrumentError, InstrumentFault, LoopError, LoopKind, decode,
};
use tutti_units::{Cents, Db, Frame};

use crate::parse_header::{aiff_file, common_chunk};

/// The contents of an `SSND` chunk with the samples 1 and 2.
const SOUND_DATA: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2];

/// Creates the contents of a `MARK` chunk from identifiers, positions and names.
pub(crate) fn marker_chunk(markers: &[(u16, u32, &str)]) -> Vec<u8> {
    let mut contents = (markers.len() as u16).to_be_bytes().to_vec();
    for (id, position, name) in markers {
        contents.extend_from_slice(&id.to_be_bytes());
        contents.extend_from_slice(&position.to_be_bytes());
        contents.push(name.len() as u8);
        contents.extend_from_slice(name.as_bytes());
        contents.resize(contents.len().next_multiple_of(2), 0);
    }
    contents
}

/// Creates the contents of an `INST` chunk from the play modes and markers of its loops.
///
/// The other fields are those of the example in appendix A of the specification.
fn instrument_chunk(loops: [u16; 6]) -> Vec<u8> {
    let mut contents = vec![60, -3i8 as u8, 57, 63, 1, 127, 0, 6];
    contents.extend(loops.into_iter().flat_map(u16::to_be_bytes));
    contents
}

pub(crate) fn file_with(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let common = common_chunk(1, 2, 16);
    let mut all: Vec<(&[u8; 4], &[u8])> = vec![(b"COMM", &common), (b"SSND", &SOUND_DATA)];
    all.extend_from_slice(chunks);
    aiff_file(b"AIFF", &all)
}

/// The example in appendix A of the specification.
#[test]
fn example_of_the_specification() {
    let markers = marker_chunk(&[(1, 44_100, "beg loop"), (2, 88_200, "end loop")]);
    assert_eq!(markers.len(), 34);
    let file = file_with(&[
        (b"MARK", &markers),
        (b"INST", &instrument_chunk([1, 1, 2, 0, 0, 0])),
    ]);
    let instrument = Instrument::parse(&file).unwrap().unwrap();
    assert_eq!(instrument.base_note, Some(60));
    assert_eq!(instrument.detune, Cents::new(-3.0));
    assert_eq!(instrument.note_range, 57..=63);
    assert_eq!(instrument.velocity_range, 1..=127);
    assert_eq!(instrument.gain, Db::new(6.0));
    let sustain_loop = instrument.sustain_loop.unwrap();
    assert_eq!(sustain_loop.kind, LoopKind::Forward);
    assert_eq!(sustain_loop.frames, Frame::new(44_100)..Frame::new(88_200));
    assert_eq!(instrument.release_loop, None);
    assert_eq!(instrument.faults, []);
}

/// `instrument.aiff` was written by libaudiofile 0.3.6.
#[test]
fn file_of_another_program() {
    let file = include_bytes!("../data/instrument.aiff");
    let instrument = Instrument::parse(file).unwrap().unwrap();
    assert_eq!(instrument.base_note, Some(61));
    assert_eq!(instrument.detune, Cents::new(-7.0));
    assert_eq!(instrument.note_range, 40..=80);
    assert_eq!(instrument.velocity_range, 5..=120);
    assert_eq!(instrument.gain, Db::new(-6.0));
    let sustain_loop = instrument.sustain_loop.unwrap();
    assert_eq!(sustain_loop.kind, LoopKind::Forward);
    assert_eq!(sustain_loop.frames, Frame::new(2)..Frame::new(9));
    let release_loop = instrument.release_loop.unwrap();
    assert_eq!(release_loop.kind, LoopKind::Alternating);
    assert_eq!(release_loop.frames, Frame::new(3)..Frame::new(5));
    assert_eq!(instrument.faults, []);
}

/// Markers can have any order and names of any length, and can follow the instrument.
#[test]
fn markers_after_the_instrument() {
    let long_name = "x".repeat(255);
    let file = file_with(&[
        (b"INST", &instrument_chunk([2, 7, 300, 1, 5, 7])),
        (
            b"MARK",
            &marker_chunk(&[
                (300, 90, ""),
                (5, 1, "odd"),
                (9, 0, &long_name),
                (7, 30, "even"),
            ]),
        ),
    ]);
    let instrument = Instrument::parse(&file).unwrap().unwrap();
    let sustain_loop = instrument.sustain_loop.unwrap();
    assert_eq!(sustain_loop.kind, LoopKind::Alternating);
    assert_eq!(sustain_loop.frames, Frame::new(30)..Frame::new(90));
    let release_loop = instrument.release_loop.unwrap();
    assert_eq!(release_loop.kind, LoopKind::Forward);
    assert_eq!(release_loop.frames, Frame::new(1)..Frame::new(30));
}

/// The specification: no looping takes place if a loop has zero or negative length.
#[test]
fn loops_without_frames() {
    let file = file_with(&[
        (b"MARK", &marker_chunk(&[(1, 50, ""), (2, 40, "")])),
        (b"INST", &instrument_chunk([1, 1, 2, 1, 1, 1])),
    ]);
    let instrument = Instrument::parse(&file).unwrap().unwrap();
    assert_eq!(instrument.sustain_loop, None);
    assert_eq!(instrument.release_loop, None);
    assert_eq!(instrument.faults, []);
}

#[test]
fn file_without_an_instrument() {
    let mut file = file_with(&[(b"MARK", &marker_chunk(&[(1, 50, "")]))]);
    assert_eq!(Instrument::parse(&file), Ok(None));
    // Bytes after the `FORM` chunk are not chunks of the file.
    file.extend_from_slice(b"TAG");
    assert_eq!(Instrument::parse(&file), Ok(None));
}

/// An invalid field does not affect the others.
#[test]
fn invalid_fields() {
    let markers = marker_chunk(&[(1, 0, "a"), (2, 1, "b")]);
    let parse = |base_note, loops, markers: Option<&[u8]>| {
        let mut instrument = instrument_chunk(loops);
        instrument[0] = base_note;
        let mut chunks: Vec<(&[u8; 4], &[u8])> = vec![(b"INST", &instrument)];
        chunks.extend(markers.map(|markers| (b"MARK", markers)));
        Instrument::parse(&file_with(&chunks)).unwrap().unwrap()
    };

    let instrument = parse(128, [1, 1, 2, 3, 1, 2], Some(&markers));
    assert_eq!(instrument.base_note, None);
    assert_eq!(instrument.gain, Db::new(6.0));
    let sustain_loop = instrument.sustain_loop.unwrap();
    assert_eq!(sustain_loop.frames, Frame::new(0)..Frame::new(1));
    assert_eq!(instrument.release_loop, None);
    assert_eq!(
        instrument.faults,
        [
            InstrumentFault::InvalidBaseNote(128),
            InstrumentFault::InvalidReleaseLoop(LoopError::InvalidPlayMode(3)),
        ]
    );

    let cases = [
        (Some(&markers[..]), LoopError::MissingMarker(3)),
        (None, LoopError::MissingMarker(3)),
        (Some(&markers[..12]), LoopError::MarkerChunkTooShort(3)),
        (Some(&[]), LoopError::MarkerChunkTooShort(3)),
    ];
    for (markers, error) in cases {
        let instrument = parse(127, [1, 3, 1, 0, 0, 0], markers);
        assert_eq!(instrument.base_note, Some(127));
        assert_eq!(instrument.sustain_loop, None);
        let fault = InstrumentFault::InvalidSustainLoop(error);
        assert_eq!(instrument.faults, [fault]);
    }
}

/// A chunk that is too short is an error, but the samples can still be decoded.
#[test]
fn short_chunk() {
    let file = file_with(&[(b"INST", &instrument_chunk([0; 6])[..18])]);
    assert_eq!(
        Instrument::parse(&file),
        Err(InstrumentError::InstrumentChunkTooShort(18))
    );
    let audio = decode(&file).unwrap().into_audio_buf::<i16>();
    assert_eq!(audio.as_planes().plane(0), [1, 2]);
}

/// The stored size does not change which chunks are read, but a wrong one is a fault.
#[test]
fn size_of_the_file() {
    let markers = marker_chunk(&[(1, 0, ""), (2, 2, "")]);
    let mut instrument = instrument_chunk([1, 1, 2, 0, 0, 0]);
    instrument[0] = 128;
    let mut file = file_with(&[(b"INST", &instrument), (b"MARK", &markers)]);
    let found = file.len() as u64;
    let exact = found as u32 - 8;
    let without_markers = exact - 8 - markers.len() as u32;
    let without_instrument = without_markers - 8 - instrument.len() as u32;
    for stored in [
        exact,
        0,
        4,
        without_instrument,
        without_markers,
        exact + 8,
        u32::MAX,
    ] {
        file[4..8].copy_from_slice(&stored.to_be_bytes());
        let stated = u64::from(stored) + 8;
        let header = Header::parse(&file).unwrap();
        assert_eq!(header.stated_file_len(), stated);
        assert_eq!(header.frames(), Frame::new(2));

        let mut faults = vec![InstrumentFault::InvalidBaseNote(128)];
        if stored != exact {
            faults.insert(0, InstrumentFault::FileLenMismatch { stated, found });
        }
        let instrument = Instrument::parse(&file).unwrap().unwrap();
        assert!(instrument.sustain_loop.is_some());
        assert_eq!(instrument.faults, faults, "stored size {stored}");
    }
}

/// Bytes after the stated end are not an error, even if they look like an incomplete chunk.
#[test]
fn bytes_after_the_stated_end() {
    let file = file_with(&[]);
    for bytes in [&b"TAG"[..], b"TAG with a title"] {
        let file = [&file, bytes].concat();
        assert_eq!(Instrument::parse(&file), Ok(None));
    }
    // Before the stated end, it is an incomplete chunk.
    let mut file = [&file, &b"TAG with a title"[..]].concat();
    let stored = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&stored.to_be_bytes());
    assert!(matches!(
        Instrument::parse(&file),
        Err(InstrumentError::Truncated { .. })
    ));
}

/// The stated size can include a few bytes that are too few for a chunk, or a missing padding byte.
#[test]
fn end_of_the_file() {
    let instrument = instrument_chunk([1, 1, 2, 0, 0, 0]);
    let file = file_with(&[(b"INST", &instrument)]);
    for extra in 1..8 {
        let mut file = file.clone();
        file.resize(file.len() + extra, 0);
        let stored = file.len() as u32 - 8;
        file[4..8].copy_from_slice(&stored.to_be_bytes());
        let instrument = Instrument::parse(&file).unwrap().unwrap();
        let fault = InstrumentFault::InvalidSustainLoop(LoopError::MissingMarker(1));
        assert_eq!(instrument.faults, [fault], "{extra} bytes");
    }
    let mut file = file_with(&[(b"INST", &instrument), (b"NAME", b"odd")]);
    assert_eq!(file.pop(), Some(0));
    assert!(Instrument::parse(&file).unwrap().is_some());
}

/// A file without frames needs no `SSND` chunk, and what follows it does not matter.
#[test]
fn bytes_after_an_empty_file() {
    let mut file = aiff_file(b"AIFF", &[(b"COMM", &common_chunk(1, 0, 16))]);
    file.extend_from_slice(b"CHAN\0\0\0\x20\0");
    assert_eq!(decode(&file).unwrap().frames().get(), 0);
}

#[test]
fn negative_gain() {
    let mut chunk = instrument_chunk([0; 6]);
    chunk[6..8].copy_from_slice(&(-6i16).to_be_bytes());
    let instrument = Instrument::parse(&file_with(&[(b"INST", &chunk)]));
    assert_eq!(instrument.unwrap().unwrap().gain, Db::new(-6.0));
}

/// Chunks are padded to an even length, and only the first one of each kind is used.
#[test]
fn odd_and_repeated_chunks() {
    let first = instrument_chunk([1, 1, 2, 0, 0, 0]);
    let mut second = first.clone();
    second[0] = 1;
    let first_markers = marker_chunk(&[(1, 0, ""), (2, 2, "")]);
    let second_markers = marker_chunk(&[(1, 0, ""), (2, 1, "")]);
    let instruments: [(&[u8; 4], &[u8]); 2] = [(b"INST", &first), (b"INST", &second)];
    let markers: [(&[u8; 4], &[u8]); 2] = [(b"MARK", &first_markers), (b"MARK", &second_markers)];
    for chunks in [[instruments, markers], [markers, instruments]] {
        let mut chunks = chunks.concat();
        chunks.insert(0, (b"NAME", b"odd"));
        let instrument = Instrument::parse(&file_with(&chunks)).unwrap().unwrap();
        assert_eq!(instrument.base_note, Some(60));
        let sustain_loop = instrument.sustain_loop.unwrap();
        assert_eq!(sustain_loop.frames, Frame::new(0)..Frame::new(2));
    }
}

#[test]
fn form_types() {
    let mut file = file_with(&[(b"INST", &instrument_chunk([0; 6]))]);
    file[8..12].copy_from_slice(b"AIFC");
    assert!(Instrument::parse(&file).unwrap().is_some());
    file[8..12].copy_from_slice(b"8SVX");
    assert_eq!(Instrument::parse(&file), Err(InstrumentError::NotAiff));
}

/// The markers are only needed if the instrument has a loop.
#[test]
fn incomplete_file_without_loops() {
    let parse = |loops| {
        let mut file = file_with(&[(b"INST", &instrument_chunk(loops)), (b"ANNO", &[0; 40])]);
        file.truncate(file.len() - 44);
        Instrument::parse(&file).map(|instrument| instrument.is_some())
    };
    assert_eq!(parse([0; 6]), Ok(true));
    for loops in [[1, 1, 2, 0, 0, 0], [0, 0, 0, 1, 1, 2]] {
        assert!(matches!(
            parse(loops),
            Err(InstrumentError::Truncated { .. })
        ));
    }
}

#[test]
fn incomplete_files() {
    let file = file_with(&[
        (b"INST", &instrument_chunk([1, 1, 2, 0, 0, 0])),
        (b"MARK", &marker_chunk(&[(1, 0, "a"), (2, 1, "b")])),
    ]);
    for len in 0..12 {
        assert_eq!(
            Instrument::parse(&file[..len]),
            Err(InstrumentError::NotAiff)
        );
    }
    // Between chunks, only the stated size shows that the file is incomplete.
    let chunk_starts = [12, 38, 58, 86];
    for len in &chunk_starts[..3] {
        assert_eq!(Instrument::parse(&file[..*len]), Ok(None));
    }
    let without_markers = Instrument::parse(&file[..86]).unwrap().unwrap();
    assert_eq!(
        without_markers.faults,
        [
            InstrumentFault::FileLenMismatch {
                stated: file.len() as u64,
                found: 86
            },
            InstrumentFault::InvalidSustainLoop(LoopError::MissingMarker(1)),
        ]
    );
    for len in (12..file.len()).filter(|len| !chunk_starts.contains(len)) {
        let Err(InstrumentError::Truncated { needed }) = Instrument::parse(&file[..len]) else {
            panic!("{len} bytes are not enough");
        };
        assert!(needed > len as u64 && needed <= file.len() as u64);
    }
    assert!(Instrument::parse(&file).unwrap().is_some());
}
