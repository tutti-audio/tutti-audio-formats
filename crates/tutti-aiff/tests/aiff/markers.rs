//! Tests for the markers in the `MARK` and `COMT` chunks.

use tutti_aiff::{Marker, MarkerError, MarkerFault, Markers, encode};
use tutti_buffers::ChannelMap;

use crate::instrument::{file_with, marker_chunk};
use crate::{spec, test_audio};

/// Creates the contents of a `COMT` chunk from the identifiers of markers and texts.
fn comment_chunk(comments: &[(u16, &str)]) -> Vec<u8> {
    let mut contents = (comments.len() as u16).to_be_bytes().to_vec();
    for (id, text) in comments {
        contents.extend_from_slice(&0xD000_0001u32.to_be_bytes());
        contents.extend_from_slice(&id.to_be_bytes());
        contents.extend_from_slice(&(text.len() as u16).to_be_bytes());
        contents.extend_from_slice(text.as_bytes());
        contents.resize(contents.len().next_multiple_of(2), 0);
    }
    contents
}

fn parse(chunks: &[(&[u8; 4], &[u8])]) -> Markers {
    Markers::parse(&file_with(chunks)).unwrap().unwrap()
}

/// Returns the position, name and comment of each marker.
fn contents(markers: &[Marker]) -> Vec<(u64, &str, &str)> {
    let text = |bytes| str::from_utf8(bytes).unwrap();
    let markers = markers.iter();
    markers
        .map(|marker| {
            let name = text(&marker.name);
            (marker.position.get(), name, text(&marker.comment))
        })
        .collect()
}

#[test]
fn names_and_comments() {
    let long = "x".repeat(255);
    let markers = marker_chunk(&[(7, 900, "Chorus"), (1, 0, "Verse"), (2, u32::MAX, &long)]);
    let comments = comment_chunk(&[(0, "the file"), (1, "odd"), (7, "even")]);
    for chunks in [
        [(b"MARK", &markers[..]), (b"COMT", &comments[..])],
        [(b"COMT", &comments), (b"MARK", &markers)],
    ] {
        let markers = parse(&chunks);
        assert_eq!(
            contents(&markers.markers),
            [
                (900, "Chorus", "even"),
                (0, "Verse", "odd"),
                (u64::from(u32::MAX), &long, "")
            ]
        );
        assert_eq!(markers.faults, []);
    }
}

/// A file that libsndfile 1.2 wrote. It counts the padding of the second name as a part of it.
#[test]
fn file_of_another_program() {
    let file = b"FORM\0\0\0\x5AAIFF\
        COMM\0\0\0\x12\0\x01\0\0\0\x04\0\x10\x40\x0E\xBB\x80\0\0\0\0\0\0\
        MARK\0\0\0\x1C\0\x02\0\x01\0\0\0\x01\x05Verse\0\x02\0\0\0\x03\x07Chorus\0\
        SSND\0\0\0\x10\0\0\0\0\0\0\0\0\0\x01\0\x02\0\x03\0\x04";
    let markers = Markers::parse(file).unwrap().unwrap();
    assert_eq!(
        contents(&markers.markers),
        [(1, "Verse", ""), (3, "Chorus\0", "")]
    );
    assert_eq!(markers.faults, []);
}

#[test]
fn file_without_markers() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 4)).unwrap();
    assert_eq!(Markers::parse(&file), Ok(None));
    let file = file_with(&[(b"COMT", &comment_chunk(&[(0, "the file")]))]);
    assert_eq!(Markers::parse(&file), Ok(None));
    let empty = parse(&[(b"MARK", &[0; 2])]);
    assert_eq!((empty.markers.len(), empty.faults.len()), (0, 0));
}

#[test]
fn only_the_first_chunks() {
    let markers = parse(&[
        (b"MARK", &marker_chunk(&[(1, 10, "a")])),
        (b"MARK", &marker_chunk(&[(1, 20, "b"), (2, 30, "c")])),
        (b"COMT", &comment_chunk(&[(1, "first")])),
        (b"COMT", &comment_chunk(&[(1, "second")])),
    ]);
    assert_eq!(contents(&markers.markers), [(10, "a", "first")]);
}

#[test]
fn invalid_markers() {
    let markers = parse(&[
        (
            b"MARK",
            &marker_chunk(&[(1, 10, "a"), (0, 20, "b"), (0x8000, 30, "c"), (1, 40, "d")]),
        ),
        (
            b"COMT",
            &comment_chunk(&[(1, "first"), (1, "second"), (9, "nothing")]),
        ),
    ]);
    assert_eq!(
        contents(&markers.markers),
        [
            (10, "a", "first"),
            (20, "b", ""),
            (30, "c", ""),
            (40, "d", "")
        ]
    );
    assert_eq!(
        markers.faults,
        [
            MarkerFault::RepeatedComment(1),
            MarkerFault::InvalidMarkerId(0),
            MarkerFault::InvalidMarkerId(0x8000),
            MarkerFault::RepeatedMarker(1),
            MarkerFault::MissingMarker(9),
        ]
    );
    let markers = parse(&[(b"COMT", &comment_chunk(&[(4, "nothing")]))]);
    assert_eq!(markers.markers, []);
    assert_eq!(markers.faults, [MarkerFault::MissingMarker(4)]);
}

#[test]
fn short_chunks() {
    let points = marker_chunk(&[(1, 10, "abc"), (2, 20, "def")]);
    // In the count, the fields of the second marker, and its name.
    for (len, complete) in [(1, 0), (12 + 6, 1), (12 + 9, 1)] {
        let markers = parse(&[(b"MARK", &points[..len])]);
        assert_eq!(
            contents(&markers.markers),
            [(10, "abc", "")][..complete],
            "{len} bytes"
        );
        assert_eq!(markers.faults, [MarkerFault::ChunkTooShort(*b"MARK")]);
    }
    // The padding after the last name is not needed.
    let points = marker_chunk(&[(1, 10, "ab")]);
    let markers = parse(&[(b"MARK", &points[..points.len() - 1])]);
    assert_eq!(contents(&markers.markers), [(10, "ab", "")]);
    assert_eq!(markers.faults, []);

    let comments = comment_chunk(&[(1, "one"), (1, "two")]);
    for (len, comment) in [(1, ""), (2 + 12 + 7, "one"), (2 + 12 + 10, "one")] {
        let markers = parse(&[(b"MARK", &points), (b"COMT", &comments[..len])]);
        assert_eq!(contents(&markers.markers), [(10, "ab", comment)]);
        assert_eq!(markers.faults, [MarkerFault::ChunkTooShort(*b"COMT")]);
    }
}

#[test]
fn size_of_the_file() {
    let mut file = file_with(&[(b"MARK", &marker_chunk(&[(1, 10, "a")]))]);
    let found = file.len() as u64;
    file[4..8].copy_from_slice(&50u32.to_be_bytes());
    let markers = Markers::parse(&file).unwrap().unwrap();
    assert_eq!(markers.markers.len(), 1);
    let fault = MarkerFault::FileLenMismatch { stated: 58, found };
    assert_eq!(markers.faults, [fault]);
}

#[test]
fn incomplete_files() {
    assert_eq!(
        Markers::parse(b"RIFF\0\0\0\0WAVE"),
        Err(MarkerError::NotAiff)
    );
    let file = file_with(&[(b"MARK", &marker_chunk(&[(1, 10, "a")]))]);
    let samples_end = file.len() - 8 - 10;
    for len in samples_end + 1..file.len() {
        let result = Markers::parse(&file[..len]);
        let Err(MarkerError::Truncated { needed }) = result else {
            panic!("{len} bytes: {result:?}");
        };
        assert!(needed > len as u64 && needed <= file.len() as u64);
    }
}
