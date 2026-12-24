//! Tests of listing the chunks.

use tutti_aiff::{Chunk, ChunkError, chunks};

/// Returns a file of `chunks`, whose header states its size.
pub(crate) fn file(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut file = b"FORM\0\0\0\0AIFF".to_vec();
    for (id, contents) in chunks {
        push_chunk(&mut file, id, contents.len() as u32, contents);
    }
    state_len(&mut file);
    file
}

fn push_chunk(file: &mut Vec<u8>, id: &[u8; 4], len: u32, contents: &[u8]) {
    file.extend_from_slice(id);
    file.extend_from_slice(&len.to_be_bytes());
    file.extend_from_slice(contents);
    if !contents.len().is_multiple_of(2) {
        file.push(0);
    }
}

fn state_len(file: &mut [u8]) {
    let len = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&len.to_be_bytes());
}

fn list(file: &[u8]) -> Result<Vec<Chunk<'_>>, ChunkError> {
    chunks(file)?.collect()
}

/// Checks the first chunks, the error after them, and that nothing follows it.
fn check_error(file: &[u8], expected: &[Chunk<'_>], error: ChunkError) {
    let mut chunks = chunks(file).unwrap();
    for chunk in expected {
        assert_eq!(chunks.next(), Some(Ok(*chunk)));
    }
    assert_eq!(chunks.next(), Some(Err(error)));
    assert_eq!(chunks.next(), None);
}

/// Chunks of any kind, also unknown, repeated and empty ones, and with an odd length.
#[test]
fn all_chunks() {
    let expected: [(&[u8; 4], &[u8]); 6] = [
        (b"COMM", &[1; 16]),
        (b"clm ", b"<!>2048 "),
        (b"odd ", b"abc"),
        (b"none", b""),
        (b"SSND", &[7; 11]),
        (b"clm ", b"again"),
    ];
    let file = file(&expected);
    let expected = expected.map(|(id, contents)| Chunk { id: *id, contents });
    assert_eq!(list(&file).unwrap(), expected);
}

#[test]
fn no_chunks() {
    assert_eq!(list(&file(&[])).unwrap(), []);
}

#[test]
fn compressed_format() {
    let mut file = file(&[(b"FVER", &[1; 4])]);
    file[8..12].copy_from_slice(b"AIFC");
    assert_eq!(list(&file).unwrap()[0].id, *b"FVER");
}

/// The complete chunks are returned before the error.
#[test]
fn incomplete_file() {
    let file = file(&[(b"COMM", &[1; 16]), (b"SSND", &[2; 10])]);
    let first = Chunk {
        id: *b"COMM",
        contents: &[1; 16],
    };
    // The file ends in the samples, in the header of their chunk, and after the first chunk.
    for (len, needed) in [(53, 54), (44, 54), (40, 44), (37, 44)] {
        check_error(&file[..len], &[first], ChunkError::Truncated { needed });
    }
    check_error(&file[..30], &[], ChunkError::Truncated { needed: 36 });
}

/// Other data can follow the end that the header states.
#[test]
fn data_after_the_stated_end() {
    let complete = file(&[(b"COMM", &[1; 16]), (b"SSND", &[2; 10])]);
    let expected = list(&complete).unwrap();

    let tag = [&complete[..], b"TAG a title that is not a chunk"].concat();
    assert_eq!(list(&tag).unwrap(), expected);
    let short = [&complete[..], b"abc"].concat();
    assert_eq!(list(&short).unwrap(), expected);

    let mut appended = complete.clone();
    push_chunk(&mut appended, b"INST", 4, b"last");
    let found = list(&appended).unwrap();
    assert_eq!(found[..2], expected);
    assert_eq!((found[2].id, found[2].contents), (*b"INST", &b"last"[..]));
}

/// Padding and tags are not chunks, even if their bytes state a size that fits.
#[test]
fn padding_after_the_stated_end() {
    let complete = file(&[(b"COMM", &[1; 16]), (b"SSND", &[2; 10])]);
    let expected = list(&complete).unwrap();
    let tag = b"ID3\x03\0\0\0\0\0\0";
    for data in [&[0; 64][..], tag, b"\x7Fabc\0\0\0\0", b"ab\xE9d\0\0\0\0"] {
        assert_eq!(list(&[&complete, data].concat()).unwrap(), expected);
    }
}

/// Identifiers before the stated end are returned as they are.
#[test]
fn unprintable_identifier() {
    let file = file(&[(b"\0\x01\x02\xFF", b"ab"), (b"SSND", b"cd")]);
    let ids: Vec<_> = list(&file).unwrap().iter().map(|chunk| chunk.id).collect();
    assert_eq!(ids, [*b"\0\x01\x02\xFF", *b"SSND"]);
}

/// The last chunk before the stated end can be empty.
#[test]
fn empty_chunk_at_the_stated_end() {
    let file = file(&[(b"abcd", b"xy"), (b"\0\0\0\0", b"")]);
    assert_eq!(list(&file).unwrap().len(), 2);
    let first = Chunk {
        id: *b"abcd",
        contents: b"xy",
    };
    let error = ChunkError::Truncated { needed: 30 };
    check_error(&file[..27], &[first], error);
}

/// Without a stated size, nothing is after the end, so an incomplete chunk is an error.
#[test]
fn no_stated_size() {
    let mut file = file(&[(b"COMM", &[1; 16]), (b"SSND", &[2; 10])]);
    file[4..8].fill(0);
    let expected = list(&file).unwrap();
    assert_eq!(expected.len(), 2);
    let error = ChunkError::Truncated { needed: 54 };
    check_error(&file[..46], &expected[..1], error);
}

/// Some programs leave out the last padding byte.
#[test]
fn missing_padding() {
    let mut file = file(&[(b"SSND", &[2; 5])]);
    file.pop();
    assert_eq!(list(&file).unwrap()[0].contents, [2; 5]);
}

#[test]
fn errors() {
    for file in [&b""[..], b"FORM", b"FORM\0\0\0\0AIFX", b"RIFF\0\0\0\0AIFF"] {
        assert_eq!(chunks(file).unwrap_err(), ChunkError::NotAiff);
    }
}
