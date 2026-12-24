//! Tests of the pictures in the comment header.

use tutti_buffers::AudioBuf;
use tutti_units::SampleRate;
use tutti_vorbis::{
    CommentField, CommentHeader, DecodeError, Decoder, EncoderOptions, MetadataError, Picture,
    PictureKind, PictureSource, SliceReader,
};

/// A picture encoded by mutagen 1.47.
const MUTAGEN: &str = "AAAABAAAAAppbWFnZS9qcGVnAAAABVLDvGNrAAAAAQAAAAIAAAAYAAAAAAAAAAT/2P/Z";
/// Encoded by libvorbis through FFmpeg 8, with two pictures that mutagen 1.47 added.
const PICTURES: &[u8] = include_bytes!("../data/pictures.ogg");
/// The bytes of an empty image with an empty media type.
const EMPTY: [u8; 32] = [0; 32];

fn back_cover() -> Picture {
    Picture {
        description: "Rück".into(),
        width: 1,
        height: 2,
        color_depth: 24,
        ..Picture::new(PictureKind::BackCover, "image/jpeg", b"\xFF\xD8\xFF\xD9")
    }
}

fn header(fields: Vec<CommentField>) -> CommentHeader {
    CommentHeader {
        vendor: String::new(),
        fields,
    }
}

fn parse(contents: &str) -> Result<Picture, DecodeError> {
    let header = header(vec![CommentField::new("METADATA_BLOCK_PICTURE", contents)]);
    header.pictures().next().unwrap()
}

/// Encodes bytes as Base64, independently of the crate.
fn base64(bytes: &[u8]) -> String {
    let alphabet: Vec<char> = ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain(['+', '/'])
        .collect();
    let bits: Vec<u8> = bytes
        .iter()
        .flat_map(|byte| (0..8).rev().map(move |bit| byte >> bit & 1))
        .collect();
    let mut text: String = bits
        .chunks(6)
        .map(|bits| {
            let number = (0..6).fold(0, |number, index| {
                number << 1 | usize::from(bits.get(index).copied().unwrap_or(0))
            });
            alphabet[number]
        })
        .collect();
    while !text.len().is_multiple_of(4) {
        text.push('=');
    }
    text
}

fn options(fields: &[CommentField]) -> Result<EncoderOptions, MetadataError> {
    EncoderOptions::new().comment_fields(fields).cloned()
}

#[test]
fn picture_of_mutagen() {
    assert_eq!(parse(MUTAGEN).unwrap(), back_cover());
    let expected = CommentField::new("METADATA_BLOCK_PICTURE", MUTAGEN);
    assert_eq!(CommentField::from_picture(&back_cover()), Ok(expected));
}

#[test]
fn file_of_mutagen() {
    let mut decoder = Decoder::new(SliceReader::new(PICTURES)).unwrap();
    let header = decoder.comment_header().unwrap();
    assert_eq!(header.get("artist"), Some("Ada"));
    let pictures: Vec<Picture> = header.pictures().map(Result::unwrap).collect();
    let expected = [
        (PictureKind::FrontCover, "Vörne"),
        (PictureKind::BackCover, ""),
    ];
    assert_eq!(pictures.len(), 2);
    for (picture, (kind, description)) in pictures.iter().zip(expected) {
        assert_eq!(picture.kind, kind);
        assert_eq!(picture.description, description);
        assert_eq!((picture.width, picture.height), (2, 2));
        assert_eq!((picture.color_depth, picture.color_count), (24, 0));
        let PictureSource::Image { media_type, data } = &picture.source else {
            panic!("the picture is in the file");
        };
        assert_eq!(media_type, "image/png");
        assert!(data.starts_with(b"\x89PNG\r\n") && data.ends_with(b"IEND\xAE\x42\x60\x82"));
    }
}

/// The pictures of a file keep their order, also among other fields and invalid pictures.
#[test]
fn pictures_of_file() {
    let front = Picture::new(PictureKind::FrontCover, "image/png", vec![7; 100_000]);
    let fields = [
        CommentField::from_picture(&front).unwrap(),
        CommentField::new("TITLE", MUTAGEN),
        CommentField::new("METADATA_BLOCK_PICTURE", "invalid"),
        CommentField::new("metadata_block_picture", MUTAGEN),
    ];
    let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 1000]);
    let file = options(&fields).unwrap().encode(&audio).unwrap();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let header = decoder.comment_header().unwrap();
    assert!(header.fields == fields);
    let mut pictures = header.pictures();
    assert!(pictures.next().unwrap().unwrap() == front);
    let invalid = pictures.next().unwrap();
    assert!(matches!(invalid, Err(DecodeError::InvalidData(_))));
    assert_eq!(pictures.next().unwrap().unwrap(), back_cover());
    assert!(pictures.next().is_none());
}

/// Every byte value and every length of the last group.
#[test]
fn image_bytes() {
    let bytes: Vec<u8> = (0..=255).rev().chain(0..=255).collect();
    for len in (0..8).chain(505..=512) {
        let picture = Picture::new(PictureKind::Other, "", &bytes[..len]);
        let expected = [&EMPTY[..28], &(len as u32).to_be_bytes(), &bytes[..len]].concat();
        let field = CommentField::from_picture(&picture).unwrap();
        assert_eq!(field.contents, base64(&expected), "{len}");
        assert_eq!(parse(&field.contents).unwrap(), picture, "{len}");
    }
}

/// Section 4 of RFC 4648 requires the padding, and section 3.3 forbids other characters.
#[test]
fn invalid_base64() {
    // 32 bytes have one padding character, and 34 have two.
    let one = base64(&EMPTY);
    let two = base64(&[&EMPTY[..], &[0; 2]].concat());
    assert!(one.ends_with("A=") && two.ends_with("A=="));
    assert!(parse(&one).is_ok() && parse(&two).is_ok());
    let invalid = [
        one.trim_end_matches('=').to_owned(),
        two.trim_end_matches('=').to_owned(),
        format!("{one}="),
        format!("{one}{one}"),
        format!("{two}AAAA"),
        format!("{one}\n"),
        one.replacen("AAAA", "AA-A", 1),
        one.replacen("AAAA", "AA_A", 1),
        one.replacen("AAAA", "A=AA", 1),
        format!("{}A===", &two[..two.len() - 4]),
        format!("{}é=", &one[..one.len() - 3]),
    ];
    for contents in invalid {
        let result = parse(&contents);
        assert!(
            matches!(result, Err(DecodeError::InvalidData(_))),
            "{contents:?}"
        );
    }
}

#[test]
fn incomplete_pictures() {
    let mut bytes = EMPTY.to_vec();
    bytes[31] = 3;
    bytes.extend_from_slice(&[1, 2, 3]);
    assert!(parse(&base64(&bytes)).is_ok());
    for len in 0..bytes.len() {
        let result = parse(&base64(&bytes[..len]));
        assert!(matches!(result, Err(DecodeError::InvalidData(_))), "{len}");
    }
    // A length that is larger than the rest.
    bytes[4] = 0xFF;
    assert!(parse(&base64(&bytes)).is_err());
}

/// The numbers of the kinds, which ID3v2 defines.
#[test]
fn kinds() {
    let kinds = [
        (0, PictureKind::Other),
        (1, PictureKind::PngFileIcon),
        (2, PictureKind::FileIcon),
        (3, PictureKind::FrontCover),
        (4, PictureKind::BackCover),
        (5, PictureKind::LinerNotes),
        (6, PictureKind::MediaLabel),
        (7, PictureKind::LeadArtist),
        (8, PictureKind::Artist),
        (9, PictureKind::Conductor),
        (10, PictureKind::Band),
        (11, PictureKind::Composer),
        (12, PictureKind::Lyricist),
        (13, PictureKind::RecordingLocation),
        (14, PictureKind::DuringRecording),
        (15, PictureKind::DuringPerformance),
        (16, PictureKind::VideoCapture),
        (17, PictureKind::BrightColoredFish),
        (18, PictureKind::Illustration),
        (19, PictureKind::ArtistLogo),
        (20, PictureKind::PublisherLogo),
        (21, PictureKind::Reserved(21)),
        (u32::MAX, PictureKind::Reserved(u32::MAX)),
    ];
    for (number, kind) in kinds {
        let mut bytes = EMPTY.to_vec();
        bytes[..4].copy_from_slice(&number.to_be_bytes());
        assert_eq!(parse(&base64(&bytes)).unwrap().kind, kind);
        let field = CommentField::from_picture(&Picture::new(kind, "image/png", []));
        if let PictureKind::Reserved(number) = kind {
            let error = MetadataError::ReservedPictureKind(number);
            assert_eq!(field, Err(error));
        } else {
            assert_eq!(parse(&field.unwrap().contents).unwrap().kind, kind);
        }
    }
}

/// Links are encoded as ISO-8859-1, unlike the description.
#[test]
fn uri() {
    let mut picture = back_cover();
    picture.source = PictureSource::Uri("bild/ü.png".into());
    picture.color_count = 5;
    let mut bytes = vec![0, 0, 0, 4, 0, 0, 0, 3];
    bytes.extend_from_slice(b"-->\0\0\0\x05R\xC3\xBCck");
    bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 24, 0, 0, 0, 5]);
    bytes.extend_from_slice(b"\0\0\0\x0Abild/\xFC.png");
    let field = CommentField::from_picture(&picture).unwrap();
    assert_eq!(field.contents, base64(&bytes));
    assert_eq!(parse(&field.contents).unwrap(), picture);

    picture.source = PictureSource::Uri("朝.png".into());
    let error = MetadataError::InvalidUri("朝.png".into());
    assert_eq!(CommentField::from_picture(&picture), Err(error));
}

#[test]
fn media_types() {
    for media_type in ["", "image/", "image/png", "image/jpeg"] {
        let picture = Picture::new(PictureKind::Other, media_type, [1]);
        let field = CommentField::from_picture(&picture).unwrap();
        assert_eq!(parse(&field.contents).unwrap(), picture);
    }
    for media_type in ["-->", "image/gif", "image/PNG", "png"] {
        let picture = Picture::new(PictureKind::Other, media_type, [1]);
        let error = MetadataError::InvalidMediaType(media_type.into());
        assert_eq!(CommentField::from_picture(&picture), Err(error));
    }
    let icon = Picture::new(PictureKind::PngFileIcon, "image/jpeg", [1]);
    let error = MetadataError::IconNotPng("image/jpeg".into());
    assert_eq!(CommentField::from_picture(&icon), Err(error));
    // The other kind of icon can have any type.
    let icon = Picture::new(PictureKind::FileIcon, "image/jpeg", [1]);
    assert!(CommentField::from_picture(&icon).is_ok());
}

/// "There may only be one each of picture type (APIC type) 1 and 2 in a Vorbis stream."
#[test]
fn repeated_icons() {
    let field = |kind| CommentField::from_picture(&Picture::new(kind, "image/png", [])).unwrap();
    let png_icon = field(PictureKind::PngFileIcon);
    let icon = field(PictureKind::FileIcon);
    let cover = field(PictureKind::FrontCover);
    let title = CommentField::new("TITLE", icon.contents.clone());
    let valid = [&png_icon, &cover, &icon, &cover, &title].map(Clone::clone);
    assert!(options(&valid).is_ok());

    let lowercase = CommentField::new("metadata_block_picture", icon.contents.clone());
    for (kind, fields) in [
        (PictureKind::FileIcon, [&icon, &cover, &lowercase]),
        (PictureKind::PngFileIcon, [&png_icon, &icon, &png_icon]),
    ] {
        let mut options = options(core::slice::from_ref(&cover)).unwrap();
        let error = options.comment_fields(&fields.map(Clone::clone));
        assert_eq!(error.unwrap_err(), MetadataError::RepeatedIcon(kind));
        // The options are unchanged.
        let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.0; 100]);
        let file = options.encode(&audio).unwrap();
        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        let fields = decoder.comment_header().unwrap().fields;
        assert_eq!(fields, core::slice::from_ref(&cover));
    }
}
