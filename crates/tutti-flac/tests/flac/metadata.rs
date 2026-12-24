//! Tests of reading the Vorbis comment and the pictures.
//!
//! The file was created with `flac` 1.5.0 from 100 samples, and tagged with `metaflac`.

use tutti_flac::{
    CommentField, DecodeError, Decoder, Picture, PictureKind, PictureSource, SliceReader,
    VorbisComment,
};
use tutti_units::Frame;

use crate::decode_blocks::decode_block;

const TAGS_FLAC: &[u8] = include_bytes!("../data/tags.flac");

fn decoder(file: &[u8]) -> Decoder<SliceReader<'_>> {
    Decoder::new(SliceReader::new(file)).unwrap()
}

/// Returns a file without samples that has these metadata blocks.
fn file(blocks: &[(u8, &[u8])]) -> Vec<u8> {
    let mut file = TAGS_FLAC[..42].to_vec();
    for (block_type, contents) in blocks {
        file.push(*block_type);
        file.extend_from_slice(&(contents.len() as u32).to_be_bytes()[1..]);
        file.extend_from_slice(contents);
    }
    file.extend_from_slice(&[0x80 | 1, 0, 0, 0]);
    file
}

/// Returns the contents of a comment block.
fn comment(vendor: &[u8], fields: &[&[u8]]) -> Vec<u8> {
    let mut block = Vec::new();
    let mut push = |text: &[u8]| {
        block.extend_from_slice(&(text.len() as u32).to_le_bytes());
        block.extend_from_slice(text);
    };
    push(vendor);
    let start = 4 + vendor.len();
    for field in fields {
        push(field);
    }
    block.splice(start..start, (fields.len() as u32).to_le_bytes());
    block
}

#[test]
fn comment_of_metaflac() {
    let comment = decoder(TAGS_FLAC).vorbis_comment().unwrap().unwrap();
    let expected = VorbisComment {
        vendor: "reference libFLAC 1.5.0 20250211".into(),
        fields: vec![
            CommentField::new("TITLE", "Mörgen=1"),
            CommentField::new("Artist", "Ada"),
            CommentField::new("ARTIST", "Bo"),
            CommentField::new("COMMENT", ""),
        ],
    };
    assert_eq!(comment, expected);
    assert_eq!(comment.get("title"), Some("Mörgen=1"));
    assert_eq!(comment.get("aRTIST"), Some("Ada"));
    assert_eq!(comment.get_all("artist").collect::<Vec<_>>(), ["Ada", "Bo"]);
    assert_eq!(comment.get("ALBUM"), None);
}

#[test]
fn pictures_of_metaflac() {
    let pictures = decoder(TAGS_FLAC).pictures().unwrap();
    let [cover, back] = &pictures[..] else {
        panic!("{} pictures", pictures.len());
    };
    let PictureSource::Image { media_type, data } = &cover.source else {
        panic!("the image is not in the file");
    };
    assert_eq!(media_type, "image/png");
    assert_eq!(data.len(), 74);
    assert!(data.starts_with(b"\x89PNG") && data.ends_with(b"IEND\xAE\x42\x60\x82"));
    let expected = Picture {
        description: "Cover ☀".into(),
        width: 2,
        height: 3,
        color_depth: 24,
        ..Picture::new(PictureKind::FrontCover, "image/png", data.clone())
    };
    assert_eq!(*cover, expected);
    let expected = Picture {
        kind: PictureKind::BackCover,
        description: "Back".into(),
        width: 20,
        height: 10,
        color_depth: 24,
        color_count: 7,
        source: PictureSource::Uri("http://example.com/b.gif".into()),
    };
    assert_eq!(*back, expected);
}

/// Reading the metadata does not change the position.
#[test]
fn decode_around_metadata() {
    let expected: Vec<i16> = (0..100).collect();
    let mut decoder = decoder(TAGS_FLAC);
    // The next frame is not read yet.
    decoder.vorbis_comment().unwrap();
    assert_eq!(
        decode_block::<i16>(&mut decoder, 40).unwrap(),
        expected[..40]
    );
    decoder.vorbis_comment().unwrap();
    decoder.pictures().unwrap();
    assert_eq!(decoder.position(), Frame::new(40));
    assert_eq!(
        decode_block::<i16>(&mut decoder, 60).unwrap(),
        expected[40..]
    );
}

#[test]
fn no_metadata() {
    let file = file(&[]);
    assert_eq!(decoder(&file).vorbis_comment().unwrap(), None);
    assert_eq!(decoder(&file).pictures().unwrap(), []);
}

/// Fields without a valid name, and the one with the speakers, are left out.
#[test]
fn unusual_fields() {
    let fields: [&[u8]; 7] = [
        b"no separator",
        b"caf\xC3\xA9=name",
        b"tab\t=name",
        b"waveformatextensible_channel_mask=0x4",
        b"A }=\xFF text",
        b"=",
        b"B=last",
    ];
    let file = file(&[
        (4, &comment(b"\xFE", &fields)),
        (4, &comment(b"second", &[])),
    ]);
    let expected = VorbisComment {
        vendor: "\u{FFFD}".into(),
        fields: vec![
            CommentField::new("A }", "\u{FFFD} text"),
            CommentField::new("", ""),
            CommentField::new("B", "last"),
        ],
    };
    assert_eq!(decoder(&file).vorbis_comment().unwrap(), Some(expected));
}

#[test]
fn incomplete_comment() {
    let complete = comment(b"vendor", &[b"A=1", b"B=2"]);
    for len in 0..complete.len() {
        let file = file(&[(4, &complete[..len])]);
        let result = decoder(&file).vorbis_comment();
        assert!(matches!(result, Err(DecodeError::InvalidData(_))), "{len}");
    }
}

#[test]
fn incomplete_picture() {
    // After the stream information, the seek table and the comment.
    let start = 42 + (4 + 18) + (4 + 98) + 4;
    let complete = &TAGS_FLAC[start..start + 124];
    assert_eq!(
        decoder(&file(&[(6, complete)])).pictures().unwrap().len(),
        1
    );
    for len in 0..complete.len() {
        let file = file(&[(6, complete), (6, &complete[..len])]);
        let result = decoder(&file).pictures();
        assert!(matches!(result, Err(DecodeError::InvalidData(_))), "{len}");
    }
}

#[test]
fn kinds_of_pictures() {
    let kinds = [0u32, 1, 2, 6, 17, 20, 21, u32::MAX].map(|number| {
        let mut block = [0; 32];
        block[..4].copy_from_slice(&number.to_be_bytes());
        decoder(&file(&[(6, &block)])).pictures().unwrap()[0].kind
    });
    let expected = [
        PictureKind::Other,
        PictureKind::PngFileIcon,
        PictureKind::FileIcon,
        PictureKind::MediaLabel,
        PictureKind::BrightColoredFish,
        PictureKind::PublisherLogo,
        PictureKind::Reserved(21),
        PictureKind::Reserved(u32::MAX),
    ];
    assert_eq!(kinds, expected);
}
