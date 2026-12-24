//! Tests of the `NAME`, `AUTH`, `(c) ` and `ANNO` chunks.

use tutti_aiff::{
    ChunkError, Encoder, Header, MetadataError, TextChunkFault, TextChunks, chunks, decode,
};
use tutti_buffers::{ChannelMap, Interleaved};
use tutti_units::Frame;

use crate::chunks::file;
use crate::spec;

/// Written by FFmpeg 8, which counts the padding of a text as a part of it.
const TEXTS_AIFF: &[u8] = include_bytes!("../data/texts.aiff");

fn text(text: &str) -> Option<Vec<u8>> {
    Some(text.into())
}

fn full_texts() -> TextChunks {
    let mut texts = TextChunks::new();
    texts.name = text("Morning");
    texts.author = text("");
    texts.copyright = text("1988 Ada");
    texts.annotations = vec![b"a\0b".to_vec(), vec![0xFF], Vec::new()];
    texts
}

/// Encodes a mono file with an odd number of bytes in its samples.
fn encode_with(set: impl FnOnce(&mut Encoder<i8>)) -> Vec<u8> {
    let mut encoder = Encoder::<i8>::new(spec(ChannelMap::MONO)).unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    encoder
        .encode(Interleaved::mono(&[1, 2, 3]), &mut file)
        .unwrap();
    set(&mut encoder);
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.stated_file_len(), file.len() as u64);
    let audio = decode(&file).unwrap().into_audio_buf::<i8>();
    assert_eq!(audio.as_planes().plane(0), [1, 2, 3]);
    file
}

#[test]
fn texts_of_ffmpeg() {
    let mut expected = TextChunks::new();
    expected.name = text("Morning");
    expected.author = text("Ada");
    expected.copyright = text("1988 Ada");
    expected.annotations = vec![b"x".to_vec()];
    assert_eq!(TextChunks::parse(TEXTS_AIFF), Ok(Some(expected)));
}

#[test]
fn round_trip() {
    let file = encode_with(|encoder| encoder.set_text_chunks(&full_texts()).unwrap());
    assert_eq!(TextChunks::parse(&file), Ok(Some(full_texts())));
}

/// The chunks are the ones in the specification, and the size of a text excludes the padding.
#[test]
fn encoded_chunks() {
    let file = encode_with(|encoder| encoder.set_text_chunks(&full_texts()).unwrap());
    let expected = b"NAME\0\0\0\x07Morning\0AUTH\0\0\0\0(c) \0\0\0\x081988 Ada\
        ANNO\0\0\0\x03a\0b\0ANNO\0\0\0\x01\xFF\0ANNO\0\0\0\0";
    assert!(file.ends_with(expected));
    let ids: Vec<_> = chunks(&file)
        .unwrap()
        .map(|chunk| chunk.unwrap().id)
        .collect();
    let expected = [
        b"COMM", b"SSND", b"NAME", b"AUTH", b"(c) ", b"ANNO", b"ANNO", b"ANNO",
    ];
    assert_eq!(ids, expected.map(|id| *id));
}

#[test]
fn repeated_chunks() {
    let file = file(&[
        (b"NAME", b"first"),
        (b"(c) ", b"1"),
        (b"ANNO", b"a\0\0"),
        (b"NAME", b"second"),
        (b"AUTH", b"Ada"),
        (b"(c) ", b"2"),
        (b"AUTH", b""),
        (b"ANNO", b"b"),
    ]);
    let texts = TextChunks::parse(&file).unwrap().unwrap();
    assert_eq!(texts.name, text("first"));
    assert_eq!(texts.author, text("Ada"));
    assert_eq!(texts.copyright, text("1"));
    assert_eq!(texts.annotations, [b"a", b"b"]);
    let faults = [b"NAME", b"(c) ", b"AUTH"].map(|id| TextChunkFault::RepeatedChunk(*id));
    assert_eq!(texts.faults, faults);
}

#[test]
fn replaced_and_removed() {
    let without = encode_with(|_| {});
    assert_eq!(TextChunks::parse(&without), Ok(None));
    let file = encode_with(|encoder| {
        encoder.set_text_chunks(&full_texts()).unwrap();
        encoder.set_text_chunks(&TextChunks::new()).unwrap();
    });
    assert_eq!(file, without);
}

/// An error leaves the encoder as it was.
#[test]
fn null_at_end() {
    let changes: [fn(&mut TextChunks); 4] = [
        |texts| texts.name = text("a\0"),
        |texts| texts.author = text("\0"),
        |texts| texts.copyright = text("a\0"),
        |texts| texts.annotations.push(b"a\0".to_vec()),
    ];
    let file = encode_with(|encoder| {
        encoder.set_text_chunks(&full_texts()).unwrap();
        for change in changes {
            let mut texts = TextChunks::new();
            change(&mut texts);
            let error = encoder.set_text_chunks(&texts);
            assert_eq!(error, Err(MetadataError::NullAtEnd));
        }
    });
    assert_eq!(TextChunks::parse(&file), Ok(Some(full_texts())));
}

/// The texts count towards the maximum file size of 2 GiB.
#[test]
fn space_for_texts() {
    let mono = spec(ChannelMap::MONO);
    let mut texts = TextChunks::new();
    texts.name = text("Morning");
    let max_frames = Encoder::<i8>::new(mono).unwrap().remaining_frames().get() as u64;
    let mut encoder = Encoder::<i8>::resume(mono, Frame::new(max_frames - 15)).unwrap();
    assert_eq!(encoder.set_text_chunks(&texts), Err(MetadataError::TooLong));
    assert_eq!(encoder.remaining_frames().get(), 15);
    let mut end = Vec::new();
    encoder.finish(&mut end);
    assert_eq!(end.len() as u64, (max_frames - 15) % 2);
    let mut encoder = Encoder::<i8>::resume(mono, Frame::new(max_frames - 16)).unwrap();
    encoder.set_text_chunks(&texts).unwrap();
    assert_eq!(encoder.remaining_frames().get(), 0);
}

#[test]
fn wrong_file_len() {
    let mut file = file(&[(b"ANNO", b"ab")]);
    let found = file.len() as u64;
    file[7] -= 2;
    let texts = TextChunks::parse(&file).unwrap().unwrap();
    let stated = found - 2;
    let fault = TextChunkFault::FileLenMismatch { stated, found };
    assert_eq!(texts.annotations, [b"ab"]);
    assert_eq!(texts.faults, [fault]);
}

/// Some programs append chunks without updating the size of the file.
#[test]
fn incomplete_chunks_after_the_stated_end() {
    let complete = file(&[(b"NAME", b"ab")]);
    let with_chunk = |id: &[u8; 4]| {
        let mut file = complete.clone();
        file.extend_from_slice(id);
        file.extend_from_slice(b"\0\0\0\x09abc");
        file
    };
    let file = with_chunk(b"JUNK");
    let texts = TextChunks::parse(&file).unwrap().unwrap();
    assert_eq!(texts.name, text("ab"));
    let file = with_chunk(b"AUTH");
    let needed = file.len() as u64 + 6;
    let error = ChunkError::Truncated { needed };
    assert_eq!(TextChunks::parse(&file), Err(error));
}

/// Files with floating-point samples have the type `AIFC`.
#[test]
fn aifc() {
    let mut encoder = Encoder::<f32>::new(spec(ChannelMap::MONO)).unwrap();
    encoder.set_text_chunks(&full_texts()).unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    assert_eq!(&file[8..12], b"AIFC");
    assert_eq!(TextChunks::parse(&file), Ok(Some(full_texts())));
}

#[test]
fn errors() {
    assert_eq!(TextChunks::parse(b"FORM"), Err(ChunkError::NotAiff));
    for id in [b"NAME", b"COMM"] {
        let file = file(&[(id, b"ab")]);
        let needed = file.len() as u64;
        let error = ChunkError::Truncated { needed };
        assert_eq!(TextChunks::parse(&file[..file.len() - 1]), Err(error));
    }
}
