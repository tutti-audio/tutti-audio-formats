//! Tests of the texts in the `LIST` chunks with the type `INFO`.

use tutti_buffers::{ChannelMap, Interleaved};
use tutti_units::Frame;
use tutti_wav::{
    ChunkError, Encoder, Header, Info, InfoFault, InfoId, InfoText, Marker, Markers, MetadataError,
    chunks, decode,
};

use crate::parse_header::{format_chunk, wav_file};
use crate::spec;

/// Written by FFmpeg 8, with the texts before the samples.
const INFO_WAV: &[u8] = include_bytes!("../data/info.wav");

/// Creates the contents of a `LIST` chunk.
fn list(list_type: &[u8; 4], chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    [&list_type[..], &wav_file(chunks)[12..]].concat()
}

fn parse(file: &[u8]) -> Info {
    Info::parse(file).unwrap().unwrap()
}

/// Encodes a mono file with an odd number of bytes in its samples.
fn encode_with(texts: &[InfoText]) -> Vec<u8> {
    let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
    encoder.set_info(texts).unwrap();
    encoder
        .set_markers(&[Marker::new(Default::default(), "Start")])
        .unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    encoder
        .encode(Interleaved::mono(&[1, 2, 3]), &mut file)
        .unwrap();
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.stated_file_len(), file.len() as u64);
    assert_eq!(Markers::parse(&file).unwrap().unwrap().markers.len(), 1);
    let audio = decode(&file).unwrap().into_audio_buf::<u8>();
    assert_eq!(audio.as_planes().plane(0), [1, 2, 3]);
    file
}

#[test]
fn texts_of_ffmpeg() {
    let info = parse(INFO_WAV);
    let expected = [
        InfoText::new(InfoId::NAME, "Mörgen"),
        InfoText::new(InfoId::ARTIST, "Ada"),
        InfoText::new(InfoId::PRODUCT, "Days"),
        InfoText::new(InfoId(*b"IPRT"), "3"),
        InfoText::new(InfoId::COMMENTS, "x"),
    ];
    let mut texts = info.texts.clone();
    texts.retain(|text| text.id != InfoId::SOFTWARE);
    texts.sort_by_key(|text| expected.iter().position(|other| other.id == text.id));
    assert_eq!(texts, expected);
    assert_eq!(info.faults, []);
    assert_eq!(info.get(InfoId::ARTIST), Some(&b"Ada"[..]));
    assert_eq!(info.get(InfoId::GENRE), None);
}

/// Every list is used, and a text ends at the first null character.
#[test]
fn several_lists() {
    let file = wav_file(&[
        (
            b"LIST",
            &list(b"INFO", &[(b"INAM", b"first\0rest\0"), (b"ICMT", b"")]),
        ),
        (b"fmt ", &format_chunk(1, 1, 2, 16)),
        (b"LIST", &list(b"adtl", &[(b"INAM", b"not a title\0")])),
        (b"data", &[]),
        (b"LIST", &list(b"INFO", &[(b"INAM", b"no null")])),
    ]);
    let info = parse(&file);
    let expected = [
        InfoText::new(InfoId::NAME, "first"),
        InfoText::new(InfoId::COMMENTS, ""),
        InfoText::new(InfoId::NAME, "no null"),
    ];
    assert_eq!(info.texts, expected);
    assert_eq!(info.get(InfoId::NAME), Some(&b"first"[..]));
}

#[test]
fn no_texts() {
    let other = list(b"adtl", &[(b"INAM", b"not a title\0")]);
    assert_eq!(Info::parse(&wav_file(&[(b"LIST", &other)])), Ok(None));
    assert_eq!(Info::parse(&wav_file(&[(b"LIST", b"INF")])), Ok(None));
    // The identifier of the next chunk is not the type of an empty list.
    let file = wav_file(&[(b"LIST", b""), (b"INFO", b"")]);
    assert_eq!(Info::parse(&file), Ok(None));
    assert_eq!(parse(&wav_file(&[(b"LIST", b"INFO")])).texts, []);
}

#[test]
fn incomplete_list() {
    let complete = list(b"INFO", &[(b"INAM", b"ab\0\0"), (b"IART", b"cde\0")]);
    for len in 17..complete.len() {
        let info = parse(&wav_file(&[(b"LIST", &complete[..len])]));
        assert_eq!(info.texts, [InfoText::new(InfoId::NAME, "ab")], "{len}");
        assert_eq!(info.faults, [InfoFault::ListTooShort], "{len}");
    }
}

/// Some programs leave out the padding of the last text.
#[test]
fn missing_padding() {
    let mut contents = list(b"INFO", &[(b"INAM", b"abc")]);
    contents.pop();
    let info = parse(&wav_file(&[(b"LIST", &contents)]));
    assert_eq!(info.texts, [InfoText::new(InfoId::NAME, "abc")]);
    assert_eq!(info.faults, []);
}

/// Zeros after the texts are padding, also if the size of the list includes them.
#[test]
fn padding_after_texts() {
    let texts = list(b"INFO", &[(b"INAM", b"ab\0\0")]);
    for len in 1..=20 {
        let contents = [&texts[..], &vec![0; len]].concat();
        let info = parse(&wav_file(&[(b"LIST", &contents)]));
        assert_eq!(info.texts, [InfoText::new(InfoId::NAME, "ab")]);
        assert_eq!(info.faults, []);
    }
}

/// The size of the texts is stated in the `ds64` chunk of the file.
#[test]
fn rf64() {
    let mono = spec(ChannelMap::MONO);
    let texts = [InfoText::new(InfoId::NAME, "Morning")];
    let mut encoder = Encoder::<u8>::resume_rf64(mono, Frame::new(1 << 32)).unwrap();
    let remaining_frames = encoder.remaining_frames().get();
    encoder.set_info(&texts).unwrap();
    // The header of the list, its type, the header of the text, and the text.
    let len = 8 + 4 + 8 + 8;
    assert_eq!(encoder.remaining_frames().get(), remaining_frames - len);
    let mut end = Vec::new();
    let header = encoder.finish(&mut end);
    let header_len = header.as_bytes().len() as u64;
    assert_eq!(end.len() as u64, len as u64);
    let parsed = Header::parse(header.as_bytes()).unwrap();
    assert_eq!(
        parsed.stated_file_len(),
        header_len + (1 << 32) + len as u64
    );
}

#[test]
fn replaced_and_removed() {
    let set = |last: &[InfoText]| {
        let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
        encoder
            .set_info(&[InfoText::new(InfoId::ARTIST, "Ada")])
            .unwrap();
        encoder.set_info(last).unwrap();
        let mut file = encoder.header().as_bytes().to_vec();
        let header = encoder.finish(&mut file);
        file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
        Info::parse(&file).unwrap()
    };
    let last = [InfoText::new(InfoId::NAME, "Morning")];
    assert_eq!(set(&last).unwrap().texts, last);
    assert_eq!(set(&[]), None);
}

/// The texts count towards the maximum file size of 4 GiB.
#[test]
fn space_for_texts() {
    let mono = spec(ChannelMap::MONO);
    let texts = [InfoText::new(InfoId::NAME, "Morning")];
    let max_frames = Encoder::<u8>::new(mono).unwrap().remaining_frames().get() as u64;
    let mut encoder = Encoder::<u8>::resume(mono, Frame::new(max_frames - 27)).unwrap();
    assert_eq!(encoder.set_info(&texts), Err(MetadataError::TooLong));
    assert_eq!(encoder.remaining_frames().get(), 27);
    let mut encoder = Encoder::<u8>::resume(mono, Frame::new(max_frames - 28)).unwrap();
    encoder.set_info(&texts).unwrap();
    assert_eq!(encoder.remaining_frames().get(), 0);
}

#[test]
fn wrong_file_len() {
    let mut file = wav_file(&[(b"LIST", &list(b"INFO", &[(b"INAM", b"a\0")]))]);
    let found = file.len() as u64;
    file[4] -= 2;
    let info = parse(&file);
    assert_eq!(info.texts.len(), 1);
    let stated = found - 2;
    assert_eq!(info.faults, [InfoFault::FileLenMismatch { stated, found }]);
}

#[test]
fn errors() {
    assert_eq!(Info::parse(b"RIFF"), Err(ChunkError::NotWav));
    let file = wav_file(&[(b"LIST", &list(b"INFO", &[(b"INAM", b"a\0")]))]);
    let needed = file.len() as u64;
    let error = ChunkError::Truncated { needed };
    assert_eq!(Info::parse(&file[..file.len() - 1]), Err(error));
}

/// The first text is from the example in the specification. The second has an odd size.
#[test]
fn encoded_list() {
    let file = encode_with(&[
        InfoText::new(InfoId::NAME, "Two Trees"),
        InfoText::new(InfoId::COMMENTS, "ab"),
    ]);
    let list = chunks(&file)
        .unwrap()
        .map(Result::unwrap)
        .find(|chunk| &chunk.id == b"LIST");
    let expected = b"INFOINAM\x0A\0\0\0Two Trees\0ICMT\x03\0\0\0ab\0\0";
    assert_eq!(list.unwrap().contents, expected);
}

#[test]
fn round_trip() {
    let texts = [
        InfoText::new(InfoId::ARTIST, "Ada"),
        InfoText::new(InfoId(*b"abc "), [0xFF, 0x80]),
        InfoText::new(InfoId::ARTIST, ""),
    ];
    let info = parse(&encode_with(&texts));
    assert_eq!(info.texts, texts);
    assert_eq!(info.faults, []);
    assert_eq!(Info::parse(&encode_with(&[])), Ok(None));
}

/// An error leaves the encoder as it was.
#[test]
fn invalid_texts() {
    let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
    let valid = InfoText::new(InfoId::ARTIST, "Ada");
    encoder.set_info(core::slice::from_ref(&valid)).unwrap();
    let error = encoder.set_info(&[InfoText::new(InfoId::NAME, "a\0")]);
    assert_eq!(error, Err(MetadataError::NullInText));
    for id in [*b"abc\0", *b"\x7Fabc", *b"ab\xE9c"] {
        let error = encoder.set_info(&[InfoText::new(InfoId(id), "")]);
        assert_eq!(error, Err(MetadataError::InvalidInfoId(id)));
    }
    let mut file = encoder.header().as_bytes().to_vec();
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    assert_eq!(parse(&file).texts, [valid]);
}
