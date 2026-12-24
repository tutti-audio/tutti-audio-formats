//! Tests for the markers in the `cue `, `LIST` and `r64m` chunks.

use tutti_units::{Frame, Samples};
use tutti_wav::{Marker, MarkerError, MarkerFault, Markers};

use crate::parse_header::{format_chunk, wav_file};

/// Creates the contents of a `cue ` chunk from identifiers and positions.
fn cue_chunk(points: &[(u32, u32)]) -> Vec<u8> {
    let mut contents = (points.len() as u32).to_le_bytes().to_vec();
    for (id, position) in points {
        contents.extend_from_slice(&id.to_le_bytes());
        // The position in the play order, which a playlist can make different.
        contents.extend_from_slice(&7777u32.to_le_bytes());
        contents.extend_from_slice(b"data\0\0\0\0\0\0\0\0");
        contents.extend_from_slice(&position.to_le_bytes());
    }
    contents
}

/// Creates the contents of a chunk from numbers, followed by text.
fn chunk_with(numbers: &[u32], text: &[u8]) -> Vec<u8> {
    let mut contents: Vec<u8> = numbers
        .iter()
        .flat_map(|number| number.to_le_bytes())
        .collect();
    contents.extend_from_slice(text);
    contents
}

/// Creates the contents of a `LIST` chunk of the type `adtl`.
fn text_list(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut contents = b"adtl".to_vec();
    contents.extend_from_slice(&wav_file(chunks)[12..]);
    contents
}

/// Creates an entry of an `r64m` chunk.
fn rf64_marker(flags: u32, position: u64, name: &[u8], id: u32) -> Vec<u8> {
    let mut entry = flags.to_le_bytes().to_vec();
    entry.extend_from_slice(&position.to_le_bytes());
    entry.resize(28, 0xEE);
    entry.extend_from_slice(name);
    entry.resize(284, 0);
    entry.extend_from_slice(&id.to_le_bytes());
    entry.resize(320, 0xEE);
    entry
}

fn file_with(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let format = format_chunk(1, 1, 2, 16);
    let mut all: Vec<(&[u8; 4], &[u8])> = vec![(b"fmt ", &format), (b"data", &[0; 8])];
    all.extend_from_slice(chunks);
    wav_file(&all)
}

fn parse(chunks: &[(&[u8; 4], &[u8])]) -> Markers {
    Markers::parse(&file_with(chunks)).unwrap().unwrap()
}

/// Returns the position, length, name and comment of each marker.
fn contents(markers: &[Marker]) -> Vec<(u64, usize, &str, &str)> {
    let text = |bytes| str::from_utf8(bytes).unwrap();
    let markers = markers.iter();
    markers
        .map(|marker| {
            let name = text(&marker.name);
            let comment = text(&marker.comment);
            (marker.position.get(), marker.len.get(), name, comment)
        })
        .collect()
}

#[test]
fn names_comments_and_lengths() {
    let region = chunk_with(&[2, 500, u32::from_le_bytes(*b"rgn "), 0, 0], b"text");
    let first = text_list(&[
        // A name of an odd length, which is padded.
        (b"labl", &chunk_with(&[2], b"Chorus\0")),
        (b"file", &[0; 5]),
        (b"ltxt", &region),
    ]);
    let second = text_list(&[
        (b"note", &chunk_with(&[1], b"Too loud\0")),
        (b"labl", &chunk_with(&[1], b"Verse")),
    ]);
    let markers = parse(&[
        (b"LIST", &first),
        (b"cue ", &cue_chunk(&[(2, 900), (1, 100), (3, u32::MAX)])),
        (b"LIST", b"INFOIART\x02\0\0\0me"),
        (b"LIST", &second),
    ]);
    assert_eq!(
        contents(&markers.markers),
        [
            (900, 500, "Chorus", ""),
            (100, 0, "Verse", "Too loud"),
            (u64::from(u32::MAX), 0, "", "")
        ]
    );
    assert_eq!(markers.faults, []);
}

/// The markers that a drum recording of the Groove MIDI Dataset contains.
#[test]
fn chunks_of_another_program() {
    let cue_points = b"\x02\0\0\0\
        \x01\0\0\0\0\0\0\0data\0\0\0\0\0\0\0\0\0\0\0\0\
        \x02\0\0\0\x7F\x28\x8A\0data\0\0\0\0\0\0\0\0\x7F\x28\x8A\0";
    let texts = b"adtl\
        labl\x12\0\0\0\x01\0\0\0Tempo: 100.0\0\0\
        labl\x12\0\0\0\x02\0\0\0Tempo: 100.0\0\0";
    let markers = parse(&[(b"cue ", cue_points), (b"LIST", texts)]);
    assert_eq!(
        contents(&markers.markers),
        [
            (0, 0, "Tempo: 100.0", ""),
            (9_054_335, 0, "Tempo: 100.0", "")
        ]
    );
    assert_eq!(markers.faults, []);
}

#[test]
fn file_without_markers() {
    // Another type of list can have chunks with the same identifiers.
    let info: (&[u8; 4], &[u8]) = (b"LIST", b"INFOlabl\x06\0\0\0\x01\0\0\0me");
    assert_eq!(Markers::parse(&file_with(&[info])), Ok(None));
    let empty = parse(&[(b"cue ", &[0; 4])]);
    assert_eq!((empty.markers.len(), empty.faults.len()), (0, 0));
}

#[test]
fn only_the_first_cue_chunk() {
    let first = cue_chunk(&[(1, 10)]);
    let second = cue_chunk(&[(1, 20), (2, 30)]);
    let markers = parse(&[(b"cue ", &first), (b"cue ", &second)]);
    assert_eq!(contents(&markers.markers), [(10, 0, "", "")]);
}

#[test]
fn invalid_markers() {
    let mut points = cue_chunk(&[(1, 10), (2, 20), (1, 30)]);
    points[4 + 24 + 8..][..4].copy_from_slice(b"slnt");
    let texts = text_list(&[
        (b"labl", &chunk_with(&[1], b"first\0")),
        (b"labl", &chunk_with(&[1], b"second\0")),
        (b"note", &chunk_with(&[1], b"first note\0")),
        (b"note", &chunk_with(&[1], b"second note\0")),
        (b"ltxt", &chunk_with(&[1, 5], b"")),
        (b"ltxt", &chunk_with(&[1, 6], b"")),
        (b"labl", &chunk_with(&[9], b"nothing\0")),
    ]);
    let markers = parse(&[(b"cue ", &points), (b"LIST", &texts)]);
    assert_eq!(
        contents(&markers.markers),
        [(10, 5, "first", "first note"), (30, 0, "", "")]
    );
    assert_eq!(
        markers.faults,
        [
            MarkerFault::RepeatedText(1),
            MarkerFault::RepeatedText(1),
            MarkerFault::RepeatedText(1),
            MarkerFault::NotInSamples {
                id: 2,
                chunk: *b"slnt"
            },
            MarkerFault::RepeatedMarker(1),
            MarkerFault::MissingMarker(9),
        ]
    );
}

/// The chunk can have space for more markers than there are.
#[test]
fn unused_cue_points() {
    let mut points = cue_chunk(&[(1, 10), (2, 20)]);
    points[0] = 1;
    let markers = parse(&[(b"cue ", &points)]);
    assert_eq!(contents(&markers.markers), [(10, 0, "", "")]);
    assert_eq!(markers.faults, []);
}

#[test]
fn texts_without_markers() {
    let texts = text_list(&[(b"labl", &chunk_with(&[4], b"name\0"))]);
    let markers = parse(&[(b"LIST", &texts)]);
    assert_eq!(markers.markers, []);
    assert_eq!(markers.faults, [MarkerFault::MissingMarker(4)]);
}

#[test]
fn short_chunks() {
    let points = cue_chunk(&[(1, 10), (2, 20)]);
    let too_short = |id: &[u8; 4]| [MarkerFault::ChunkTooShort(*id)];

    let markers = parse(&[(b"cue ", &points[..4 + 24 + 23])]);
    assert_eq!(contents(&markers.markers), [(10, 0, "", "")]);
    assert_eq!(markers.faults, too_short(b"cue "));
    let markers = parse(&[(b"cue ", &points[..3])]);
    assert_eq!(markers.markers, []);
    assert_eq!(markers.faults, too_short(b"cue "));

    let name: (&[u8; 4], &[u8]) = (b"labl", &[2, 0, 0, 0, b'N', 0]);
    for (id, contents_len) in [(b"labl", 3), (b"note", 3), (b"ltxt", 7)] {
        let texts = text_list(&[(id, &[1, 0, 0, 0, 0, 0, 0][..contents_len]), name]);
        let markers = parse(&[(b"cue ", &points), (b"LIST", &texts)]);
        assert_eq!(
            contents(&markers.markers),
            [(10, 0, "", ""), (20, 0, "N", "")]
        );
        assert_eq!(markers.faults, too_short(id));
    }

    // The list ends in the contents of a name, or in the size of the chunk.
    let texts = text_list(&[name, (b"labl", &[1, 0, 0, 0, b'N', 0])]);
    for len in [texts.len() - 1, texts.len() - 8] {
        let markers = parse(&[(b"cue ", &points), (b"LIST", &texts[..len])]);
        assert_eq!(
            contents(&markers.markers),
            [(10, 0, "", ""), (20, 0, "N", "")]
        );
        assert_eq!(markers.faults, too_short(b"LIST"));
    }
}

#[test]
fn rf64_markers() {
    const NAME_IN_LABEL_CHUNK: u32 = 1 << 3;
    let large = 0x1_2345_6789;
    let entries = [
        rf64_marker(1, large, b"After 4 GiB\0rest", 1),
        rf64_marker(0, 5, b"deleted", 2),
        rf64_marker(1 | NAME_IN_LABEL_CHUNK, 6, b"other", 3),
        rf64_marker(1 | NAME_IN_LABEL_CHUNK, 7, b"other", 4),
        rf64_marker(1, 8, &[b'x'; 256], 0),
        rf64_marker(1 | NAME_IN_LABEL_CHUNK, 9, b"other", 3),
    ]
    .concat();
    let texts = text_list(&[
        (b"labl", &chunk_with(&[1], b"not used\0")),
        (b"labl", &chunk_with(&[3], b"linked\0")),
    ]);
    // The `cue ` chunk is only for programs that do not support `r64m`.
    let markers = parse(&[
        (b"cue ", &cue_chunk(&[(1, 10)])),
        (b"r64m", &entries),
        (b"LIST", &texts),
    ]);
    let longest = "x".repeat(256);
    assert_eq!(
        contents(&markers.markers),
        [
            (large, 0, "After 4 GiB", ""),
            (6, 0, "linked", ""),
            (7, 0, "", ""),
            (8, 0, &longest, ""),
            (9, 0, "", "")
        ]
    );
    assert_eq!(
        markers.faults,
        [MarkerFault::MissingName(4), MarkerFault::RepeatedMarker(3)]
    );

    let markers = parse(&[(b"r64m", &entries[..639])]);
    assert_eq!(contents(&markers.markers), [(large, 0, "After 4 GiB", "")]);
    assert_eq!(markers.faults, [MarkerFault::ChunkTooShort(*b"r64m")]);
}

#[test]
fn size_of_the_file() {
    let mut file = file_with(&[(b"cue ", &cue_chunk(&[(1, 10), (1, 20)]))]);
    let found = file.len() as u64;
    file[4..8].copy_from_slice(&36u32.to_le_bytes());
    let markers = Markers::parse(&file).unwrap().unwrap();
    assert_eq!(markers.markers.len(), 2);
    let fault = MarkerFault::FileLenMismatch { stated: 44, found };
    assert_eq!(markers.faults, [fault, MarkerFault::RepeatedMarker(1)]);

    // Bytes after the stated end that are not a complete chunk.
    let mut file = file_with(&[]);
    file.extend_from_slice(b"TAG and other bytes");
    assert_eq!(Markers::parse(&file), Ok(None));
}

#[test]
fn incomplete_files() {
    assert_eq!(
        Markers::parse(b"FORM\0\0\0\0AIFF"),
        Err(MarkerError::NotWav)
    );
    assert_eq!(
        Markers::parse(b"RF64\xFF\xFF\xFF\xFFWAVEfmt \0\0\0\0"),
        Err(MarkerError::MissingSizeChunk)
    );
    let texts = text_list(&[(b"labl", &chunk_with(&[1], b"name\0"))]);
    let file = file_with(&[(b"cue ", &cue_chunk(&[(1, 10)])), (b"LIST", &texts)]);
    let samples_end = 44 + 8;
    // Nothing in the chunks shows that more follow, but the header states another size.
    assert_eq!(Markers::parse(&file[..samples_end]), Ok(None));
    for len in samples_end + 1..file.len() {
        let result = Markers::parse(&file[..len]);
        if len == samples_end + 8 + 28 {
            let markers = result.unwrap().unwrap();
            assert!(matches!(
                markers.faults[..],
                [MarkerFault::FileLenMismatch { .. }]
            ));
        } else {
            let Err(MarkerError::Truncated { needed }) = result else {
                panic!("{len} bytes: {result:?}");
            };
            assert!(needed > len as u64 && needed <= file.len() as u64);
        }
    }
}

/// A file can have as many identifiers as fit, and a long text for each repeated one.
#[test]
fn repeated_markers_do_not_copy_the_text() {
    let points = cue_chunk(&vec![(1, 0); 1000]);
    let texts = text_list(&[(b"labl", &chunk_with(&[1], &[b'x'; 100_000]))]);
    let markers = parse(&[(b"cue ", &points), (b"LIST", &texts)]);
    let len: usize = markers.markers.iter().map(|marker| marker.name.len()).sum();
    assert_eq!(len, 100_000);
    assert_eq!(markers.markers[999].len, Samples::ZERO);
    assert_eq!(markers.markers[999].position, Frame::ZERO);
}
