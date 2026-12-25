//! Tests of encoding with a Vorbis comment and pictures.

use tutti_buffers::{ChannelMap, Interleaved};
use tutti_flac::{
    CommentField, CompressionLevel, Decoder, Encoder, EncoderOptions, MetadataError, Picture,
    PictureKind, PictureSource, SliceReader, encode,
};

use crate::{discrete, spec, test_audio};

const MASK_FIELD: &str = "WAVEFORMATEXTENSIBLE_CHANNEL_MASK";
/// The maximum size of a metadata block, which has a length of 24 bits.
const MAX_BLOCK_LEN: usize = 0xFF_FFFF;

fn decoder(file: &[u8]) -> Decoder<SliceReader<'_>> {
    Decoder::new(SliceReader::new(file)).unwrap()
}

fn fields() -> Vec<CommentField> {
    vec![
        CommentField::new("TITLE", "Mörgen=1"),
        CommentField::new("ARTIST", "Ada"),
        CommentField::new("ARTIST", ""),
    ]
}

fn cover() -> Picture {
    Picture::new(PictureKind::FrontCover, "image/png", [1, 2, 3])
}

fn link() -> Picture {
    Picture {
        kind: PictureKind::PublisherLogo,
        description: "Lögo".into(),
        width: 1,
        height: 2,
        color_depth: 3,
        color_count: 4,
        source: PictureSource::Uri("logo.png".into()),
    }
}

/// The bytes of the blocks, as described in RFC 9639, sections 8.6 and 8.8.
#[test]
fn encoded_blocks() {
    let mut options = EncoderOptions::new();
    options
        .comment_fields(&[CommentField::new("A", "é")])
        .unwrap()
        .picture(&Picture {
            description: "d".into(),
            ..link()
        })
        .unwrap();
    let header = options
        .encoder::<i16>(spec(ChannelMap::MONO))
        .unwrap()
        .header();
    let header = header.as_bytes();
    assert_eq!(header[4], 0, "not the last block");
    let vendor = concat!("tutti-flac ", env!("CARGO_PKG_VERSION"));
    let comment = [
        &(vendor.len() as u32).to_le_bytes(),
        vendor.as_bytes(),
        b"\x01\0\0\0\x04\0\0\0A=\xC3\xA9",
    ]
    .concat();
    let picture = b"\0\0\0\x14\0\0\0\x03-->\0\0\0\x01d\0\0\0\x01\0\0\0\x02\0\0\0\x03\0\0\0\x04\0\0\0\x08logo.png";
    let expected = [
        &[4, 0, 0, comment.len() as u8],
        &comment[..],
        &[0x80 | 6, 0, 0, picture.len() as u8],
        picture,
    ]
    .concat();
    assert_eq!(header[42..], expected);
}

#[test]
fn round_trip() {
    // The second channel map is stored in the comment too.
    for channels in [ChannelMap::STEREO, discrete(2)] {
        let audio = test_audio::<i16>(spec(channels), 5000);
        let mut options = EncoderOptions::new();
        options.comment_fields(&fields()).unwrap();
        options.picture(&cover()).unwrap().picture(&link()).unwrap();
        let file = options.encode(&audio).unwrap();
        assert_eq!(tutti_flac::decode(&file).unwrap(), audio.clone().into());
        let mut decoder = decoder(&file);
        let comment = decoder.vorbis_comment().unwrap().unwrap();
        assert_eq!(comment.fields, fields());
        assert_eq!(decoder.pictures().unwrap(), [cover(), link()]);
    }
}

#[cfg(feature = "std")]
#[test]
fn writer_with_options() {
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 5000);
    let samples = crate::interleave(&audio);
    let mut options = EncoderOptions::new();
    options.comment_fields(&fields()).unwrap();
    options.compression_level(CompressionLevel::Fast);
    let mut writer = options
        .writer(std::io::Cursor::new(Vec::new()), spec(ChannelMap::MONO))
        .unwrap();
    writer.encode(Interleaved::mono(&samples)).unwrap();
    let file = writer.finish().unwrap().into_inner();
    assert_eq!(file, options.encode(&audio).unwrap());
}

#[test]
fn encoder_with_options() {
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 5000);
    let samples = crate::interleave(&audio);
    let mut options = EncoderOptions::new();
    options.compression_level(CompressionLevel::Fast);
    let mut encoder =
        Encoder::<i16>::with_compression_level(spec(ChannelMap::MONO), CompressionLevel::Fast)
            .unwrap();
    let mut frames = Vec::new();
    encoder
        .encode(Interleaved::mono(&samples), &mut frames)
        .unwrap();
    let header = encoder.finish(&mut frames);
    let expected = [header.as_bytes(), &frames].concat();
    assert_eq!(options.encode(&audio).unwrap(), expected);
}

#[test]
fn replaced_fields() {
    let mut options = EncoderOptions::new();
    options.comment_fields(&fields()).unwrap();
    options.comment_fields(&fields()[1..]).unwrap();
    let file = options
        .encode(&test_audio::<i16>(spec(ChannelMap::MONO), 10))
        .unwrap();
    let comment = decoder(&file).vorbis_comment().unwrap().unwrap();
    assert_eq!(comment.fields, fields()[1..]);
}

#[test]
fn default_options() {
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 5000);
    let file = EncoderOptions::new().encode(&audio).unwrap();
    assert_eq!(file, encode(&audio).unwrap());
}

/// An error leaves the options as they were.
#[test]
fn invalid_fields() {
    let mut options = EncoderOptions::new();
    options.comment_fields(&fields()).unwrap();
    for name in ["a=b", "é", "a\n", "\x7F"] {
        let error = options
            .comment_fields(&[CommentField::new(name, "")])
            .unwrap_err();
        assert_eq!(error, MetadataError::InvalidFieldName(name.into()));
    }
    for name in [MASK_FIELD.to_owned(), MASK_FIELD.to_lowercase()] {
        let error = options
            .comment_fields(&[CommentField::new(name, "0x4")])
            .unwrap_err();
        assert_eq!(error, MetadataError::ReservedField);
    }
    let file = options
        .encode(&test_audio::<i16>(spec(ChannelMap::MONO), 10))
        .unwrap();
    let comment = decoder(&file).vorbis_comment().unwrap().unwrap();
    assert_eq!(comment.fields, fields());
}

#[test]
fn invalid_pictures() {
    let mut options = EncoderOptions::new();
    for media_type in ["", "-->", "image/é", "a\0"] {
        let error = options
            .picture(&Picture::new(PictureKind::Other, media_type, []))
            .unwrap_err();
        assert_eq!(error, MetadataError::InvalidMediaType(media_type.into()));
    }
    for number in [3, 21] {
        let picture = Picture::new(PictureKind::Reserved(number), "image/png", []);
        let error = options.picture(&picture).unwrap_err();
        assert_eq!(error, MetadataError::ReservedPictureKind(number));
    }
    for kind in [PictureKind::PngFileIcon, PictureKind::FileIcon] {
        let icon = Picture::new(kind, "image/png", []);
        options.picture(&icon).unwrap();
        assert_eq!(
            options.picture(&icon).unwrap_err(),
            MetadataError::RepeatedIcon(kind)
        );
    }
    let icon = Picture::new(PictureKind::PngFileIcon, "image/jpeg", []);
    let error = EncoderOptions::new().picture(&icon).unwrap_err();
    assert_eq!(error, MetadataError::IconNotPng("image/jpeg".into()));
    options
        .picture(&cover())
        .unwrap()
        .picture(&cover())
        .unwrap();
    let file = options
        .encode(&test_audio::<i16>(spec(ChannelMap::MONO), 10))
        .unwrap();
    assert_eq!(decoder(&file).pictures().unwrap().len(), 4);
}

/// The largest metadata can be decoded again, also with the field for the channel map.
#[test]
fn largest_blocks() {
    let mut options = EncoderOptions::new();
    let error = options
        .comment_fields(&[CommentField::new("A", "x".repeat(MAX_BLOCK_LEN))])
        .unwrap_err();
    let MetadataError::TooLong { len, max_len } = error else {
        panic!("{error}");
    };
    assert_eq!(len, MAX_BLOCK_LEN + 6);
    let field = CommentField::new("A", "x".repeat(max_len - 6));
    options
        .comment_fields(core::slice::from_ref(&field))
        .unwrap();

    // A picture has 32 bytes of numbers.
    let mut picture = Picture::new(PictureKind::Other, "a", vec![7; MAX_BLOCK_LEN - 33]);
    options.picture(&picture).unwrap();
    picture.description.push('x');
    let expected = MetadataError::TooLong {
        len: MAX_BLOCK_LEN + 1,
        max_len: MAX_BLOCK_LEN,
    };
    assert_eq!(options.picture(&picture).unwrap_err(), expected);

    let file = options
        .encode(&test_audio::<i16>(spec(discrete(2)), 10))
        .unwrap();
    let mut decoder = decoder(&file);
    assert_eq!(decoder.spec().channels, discrete(2));
    assert!(decoder.vorbis_comment().unwrap().unwrap().fields == [field]);
    picture.description.clear();
    assert!(decoder.pictures().unwrap() == [picture]);
}
