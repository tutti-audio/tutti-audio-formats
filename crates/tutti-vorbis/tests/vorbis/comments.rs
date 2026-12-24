//! Tests of the comment header.

use tutti_buffers::{AudioBuf, InterleavedMut};
use tutti_units::SampleRate;
use tutti_vorbis::{
    CommentField, CommentHeader, DecodeError, Decoder, EncoderOptions, MetadataError, Quality,
    SliceReader, encode,
};

use crate::ogg::{Options, Stream};
use crate::{decode, decode_with_lewton};

/// Encoded by libvorbis through FFmpeg 8, with a title, an artist and another field.
const COMMENTS: &[u8] = include_bytes!("../data/comments.ogg");

fn decoder(file: &[u8]) -> Decoder<SliceReader<'_>> {
    Decoder::new(SliceReader::new(file)).unwrap()
}

/// Returns the packet of a comment header.
fn packet(vendor: &[u8], fields: &[&[u8]], framing: u8) -> Vec<u8> {
    let mut packet = b"\x03vorbis".to_vec();
    let mut push = |text: &[u8]| {
        packet.extend_from_slice(&(text.len() as u32).to_le_bytes());
        packet.extend_from_slice(text);
    };
    push(vendor);
    for field in fields {
        push(field);
    }
    let start = 7 + 4 + vendor.len();
    packet.splice(start..start, (fields.len() as u32).to_le_bytes());
    packet.push(framing);
    packet
}

fn file_with(packet: &[u8]) -> Vec<u8> {
    let mut stream = Stream::from_file(COMMENTS);
    stream.headers[1] = packet.to_vec();
    stream.to_file(Options::default())
}

fn fields() -> Vec<CommentField> {
    vec![
        CommentField::new("TITLE", "Mörgen=1"),
        CommentField::new("ARTIST", "Ada"),
        CommentField::new("artist", ""),
    ]
}

fn audio() -> AudioBuf<f32> {
    let samples: Vec<f32> = (0..5000).map(|index| (index as f32 * 0.05).sin()).collect();
    AudioBuf::from_mono(SampleRate::HZ_48000, &samples)
}

#[test]
fn comments_of_libvorbis() {
    let header = decoder(COMMENTS).comment_header().unwrap();
    let expected = CommentHeader {
        vendor: "Lavf62.12.103".into(),
        fields: vec![
            CommentField::new("encoder", "Lavc62.28.103 libvorbis"),
            CommentField::new("TITLE", "Mörgen=1"),
            CommentField::new("artist", "Ada"),
            CommentField::new("COMMENT2", "x"),
        ],
    };
    assert_eq!(header, expected);
    assert_eq!(header.get("title"), Some("Mörgen=1"));
    assert_eq!(header.get("ALBUM"), None);
}

/// Reading the comments does not change which samples are decoded next, also after an error.
#[test]
fn decode_around_comments() {
    let invalid = file_with(&packet(b"", &[], 0));
    for file in [COMMENTS, &invalid] {
        let expected = decode(file);
        let mut decoder = decoder(file);
        let mut samples: Vec<f32> = Vec::new();
        for len in [0, 100, 400, 1000] {
            assert_eq!(decoder.comment_header().is_ok(), file == COMMENTS);
            assert_eq!(decoder.position().get(), samples.len() as u64);
            let mut block = vec![0.0; len];
            let frames = decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
            samples.extend(&block[..frames.get()]);
        }
        assert!(samples.len() > 1000);
        assert_eq!(samples, expected[..samples.len()]);
    }
}

/// Fields without a valid name are left out. The name can have characters up to `}`.
#[test]
fn unusual_fields() {
    let fields: [&[u8]; 6] = [
        b"no separator",
        b"~=tilde",
        b"tab\t=name",
        b" }=\xFF text",
        b"=",
        b"B=last",
    ];
    // Other bits after the framing bit are ignored.
    let file = file_with(&packet(b"\xFE", &fields, 0xFF));
    let expected = CommentHeader {
        vendor: "\u{FFFD}".into(),
        fields: vec![
            CommentField::new(" }", "\u{FFFD} text"),
            CommentField::new("", ""),
            CommentField::new("B", "last"),
        ],
    };
    assert_eq!(decoder(&file).comment_header().unwrap(), expected);
}

#[test]
fn incomplete_comments() {
    let complete = packet(b"vendor", &[b"A=1", b"B=2"], 1);
    assert_eq!(
        decoder(&file_with(&complete))
            .comment_header()
            .unwrap()
            .fields
            .len(),
        2
    );
    let unset_framing_bit = packet(b"vendor", &[b"A=1", b"B=2"], 0xFE);
    let cut = (7..complete.len()).map(|len| &complete[..len]);
    for packet in cut.chain([&unset_framing_bit[..]]) {
        let file = file_with(packet);
        let result = decoder(&file).comment_header();
        assert!(
            matches!(result, Err(DecodeError::InvalidData(_))),
            "{}",
            packet.len()
        );
    }
}

/// The bytes of the packet, as described in section 5.2.
#[test]
fn encoded_packet() {
    let mut options = EncoderOptions::new();
    options
        .comment_fields(&[CommentField::new("A", "é"), CommentField::new("b", "")])
        .unwrap();
    let file = options.encode(&audio()).unwrap();
    let vendor = concat!("tutti-vorbis ", env!("CARGO_PKG_VERSION"));
    let expected = packet(vendor.as_bytes(), &[b"A=\xC3\xA9", b"b="], 1);
    assert_eq!(Stream::from_file(&file).headers[1], expected);
}

#[test]
fn round_trip() {
    let audio = audio();
    let mut options = EncoderOptions::new();
    options.quality(Quality::MAX);
    let without_comments = options.encode(&audio).unwrap();
    assert_eq!(without_comments, encode(&audio, Quality::MAX).unwrap());

    options
        .comment_fields(&[CommentField::new("OLD", "replaced")])
        .unwrap();
    options.comment_fields(&fields()).unwrap();
    let file = options.encode(&audio).unwrap();
    assert_eq!(decoder(&file).comment_header().unwrap().fields, fields());
    assert_eq!(decode(&file), decode(&without_comments));
    // The files have different serial numbers.
    assert_ne!(file[14..18], without_comments[14..18]);
}

/// Long comments need several pages.
#[test]
fn long_comments() {
    let field = CommentField::new("DESCRIPTION", "text ".repeat(100_000));
    let mut options = EncoderOptions::new();
    options
        .comment_fields(core::slice::from_ref(&field))
        .unwrap();
    let file = options.encode(&audio()).unwrap();
    assert!(decoder(&file).comment_header().unwrap().fields == [field]);
    assert_eq!(decode_with_lewton(&file).len(), 5000);
}

/// An error leaves the options as they were.
#[test]
fn invalid_names() {
    let mut options = EncoderOptions::new();
    options.comment_fields(&fields()).unwrap();
    for name in ["a=b", "~", "é", "a\n"] {
        let error = options
            .comment_fields(&[CommentField::new(name, "")])
            .unwrap_err();
        assert_eq!(error, MetadataError::InvalidFieldName(name.into()));
    }
    let file = options.encode(&audio()).unwrap();
    assert_eq!(decoder(&file).comment_header().unwrap().fields, fields());
}
