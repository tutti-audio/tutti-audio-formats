//! Tests of writing ID3v2 tags.

use tutti_buffers::AudioBuf;
use tutti_mp3::{
    Decoder, EncoderOptions, Id3v2Contents, Id3v2Frame, MetadataError, Picture, PictureKind,
    PictureSource, SliceReader,
};
use tutti_units::SampleRate;

fn encode(frames: &[Id3v2Frame]) -> Result<Vec<u8>, MetadataError> {
    let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.0; 100]);
    let mut options = EncoderOptions::new();
    let options = options.id3v2_frames(frames)?;
    Ok(options.encode(&audio).unwrap())
}

#[track_caller]
fn error(frames: &[Id3v2Frame]) -> MetadataError {
    encode(frames).unwrap_err()
}

fn frame(id: &[u8; 4], contents: Id3v2Contents) -> Id3v2Frame {
    Id3v2Frame { id: *id, contents }
}

fn text(id: &[u8; 4], texts: &[&str]) -> Id3v2Frame {
    let texts = texts.iter().map(|&text| text.into()).collect();
    frame(id, Id3v2Contents::Text(texts))
}

fn described_text(description: &str, texts: &[&str]) -> Id3v2Frame {
    let contents = Id3v2Contents::DescribedText {
        description: description.into(),
        texts: texts.iter().map(|&text| text.into()).collect(),
    };
    frame(b"TXXX", contents)
}

fn url(id: &[u8; 4], url: &str) -> Id3v2Frame {
    frame(id, Id3v2Contents::Url(url.into()))
}

fn described_url(description: &str, url: &str) -> Id3v2Frame {
    let contents = Id3v2Contents::DescribedUrl {
        description: description.into(),
        url: url.into(),
    };
    frame(b"WXXX", contents)
}

fn long_text(id: &[u8; 4], language: &[u8; 3], description: &str, text: &str) -> Id3v2Frame {
    let contents = Id3v2Contents::LongText {
        language: *language,
        description: description.into(),
        text: text.into(),
    };
    frame(id, contents)
}

fn picture(kind: PictureKind, description: &str, source: PictureSource) -> Id3v2Frame {
    Id3v2Frame::picture(Picture {
        kind,
        description: description.into(),
        source,
    })
}

fn image(media_type: &str) -> PictureSource {
    PictureSource::Image {
        media_type: media_type.into(),
        data: vec![0xFF, 0xE0, 0, 1],
    }
}

/// The decoder returns the frames that were encoded.
#[test]
fn all_contents() {
    let frames = [
        text(b"TIT2", &["Morning"]),
        text(b"TPE1", &["Ada", "Łukasz", "東京"]),
        text(b"TALB", &[""]),
        text(b"TCON", &["A", ""]),
        described_text("", &["1"]),
        described_text("Größe", &["2", "3"]),
        url(b"WCOM", "https://example.com/1"),
        url(b"WCOM", "https://example.com/2"),
        url(b"WOAF", "https://example.com/\u{FF}"),
        described_url("Über", "https://example.com"),
        described_url("", ""),
        long_text(b"COMM", b"eng", "", "Line 1\nLine 2"),
        long_text(b"COMM", b"deu", "", "Zeile"),
        long_text(b"COMM", b"eng", "short", "歌"),
        long_text(b"USLT", b"XXX", "", ""),
        picture(PictureKind::FrontCover, "", image("image/png")),
        picture(PictureKind::PublisherLogo, "Logo ✓", image("")),
        picture(PictureKind::PngFileIcon, "icon", image("image/png")),
        picture(
            PictureKind::Other,
            "uri",
            PictureSource::Uri("cover.png".into()),
        ),
        frame(b"PRIV", Id3v2Contents::Other(b"owner\0data".to_vec())),
        frame(b"PRIV", Id3v2Contents::Other(vec![0xFF, 0])),
    ];
    let file = encode(&frames).unwrap();
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    assert_eq!(decoder.frames().unwrap().get(), 100);
    let tag = decoder.id3v2_tag().unwrap().unwrap();
    assert_eq!(tag.version, 4);
    assert_eq!(tag.faults, []);
    assert_eq!(tag.frames, frames);
}

/// The bytes are the ones of the specification.
#[test]
fn bytes() {
    let file = encode(&[
        text(b"TIT2", &["Ab"]),
        text(b"TPE1", &["é", "f"]),
        Id3v2Frame::picture(Picture::new(PictureKind::BackCover, "image/png", [7; 200])),
    ])
    .unwrap();
    let mut expected = b"ID3\x04\0\0\0\0\x02\x02".to_vec();
    expected.extend(b"TIT2\0\0\0\x03\0\0\0Ab");
    expected.extend(b"TPE1\0\0\0\x05\0\0\x03\xC3\xA9\0f");
    // 213 bytes, with 7 bits in each byte.
    expected.extend(b"APIC\0\0\x01\x55\0\0\0image/png\0\x04\0");
    expected.extend([7; 200]);
    let size = expected.len() - 10;
    expected[8..10].copy_from_slice(&[(size >> 7) as u8, (size & 127) as u8]);
    assert_eq!(file[..expected.len()], expected);
    assert_eq!(file[expected.len()..][..2], [0xFF, 0xFB]);
}

/// Without frames, the file has no tag, which the standard does not allow to be empty.
#[test]
fn no_frames() {
    let file = encode(&[]).unwrap();
    assert_eq!(file[..2], [0xFF, 0xFB]);
}

#[test]
fn invalid_identifiers() {
    for id in [b"tit2", b"TIT ", b"T\0T2"] {
        let contents = Id3v2Contents::Text(vec!["A".into()]);
        assert_eq!(error(&[frame(id, contents)]), MetadataError::InvalidId(*id));
    }
    for id in [b"TYER", b"TDAT", b"IPLS"] {
        let contents = Id3v2Contents::Other(vec![0]);
        let error = error(&[frame(id, contents)]);
        assert_eq!(error, MetadataError::ReplacedFrame(*id));
    }
}

#[test]
fn contents_of_other_frames() {
    let other = Id3v2Contents::Other(vec![0]);
    for frame in [
        text(b"TIT2", &[]),
        described_text("A", &[]),
        text(b"TXXX", &["A"]),
        text(b"PRIV", &["A"]),
        text(b"WOAF", &["A"]),
        url(b"TIT2", "A"),
        url(b"WXXX", "A"),
        url(b"WOAF", ""),
        long_text(b"TIT2", b"eng", "", ""),
        frame(b"TIT2", other.clone()),
        frame(b"WOAF", other.clone()),
        frame(b"COMM", other.clone()),
        frame(b"USLT", other.clone()),
        frame(b"APIC", other),
        frame(b"PRIV", Id3v2Contents::Other(vec![])),
    ] {
        let id = frame.id;
        assert_eq!(error(&[frame]), MetadataError::InvalidContents(id));
    }
}

#[test]
fn invalid_texts() {
    for invalid in ["A\0B", "A\tB", "A\r"] {
        for frame in [
            text(b"TIT2", &[invalid]),
            described_text(invalid, &["A"]),
            described_url(invalid, "A"),
            long_text(b"COMM", b"eng", invalid, ""),
            long_text(b"COMM", b"eng", "", invalid),
            picture(PictureKind::Other, invalid, image("")),
        ] {
            assert_eq!(
                error(&[frame]),
                MetadataError::ControlCharacter(invalid.into())
            );
        }
    }
    for text in [
        text(b"TIT2", &["A\nB"]),
        long_text(b"COMM", b"eng", "A\nB", ""),
    ] {
        assert_eq!(
            error(&[text]),
            MetadataError::ControlCharacter("A\nB".into())
        );
    }
    for address in ["A\0B", "A\n", "€"] {
        for frame in [
            url(b"WOAF", address),
            described_url("", address),
            picture(PictureKind::Other, "", PictureSource::Uri(address.into())),
        ] {
            assert_eq!(error(&[frame]), MetadataError::InvalidUrl(address.into()));
        }
    }
    let language = long_text(b"COMM", b"e\0g", "", "");
    assert_eq!(error(&[language]), MetadataError::InvalidLanguage(*b"e\0g"));
}

#[test]
fn invalid_pictures() {
    for media_type in ["-->", "image/ä", "image/\0"] {
        let error = error(&[picture(PictureKind::Other, "", image(media_type))]);
        assert_eq!(error, MetadataError::InvalidMediaType(media_type.into()));
    }
    let icon = picture(PictureKind::PngFileIcon, "", image("image/jpeg"));
    assert_eq!(
        error(&[icon]),
        MetadataError::IconNotPng("image/jpeg".into())
    );
    let reserved = picture(PictureKind::Reserved(21), "", image("image/png"));
    assert_eq!(error(&[reserved]), MetadataError::ReservedPictureKind(21));
    let icons = ["1", "2"].map(|name| picture(PictureKind::FileIcon, name, image("image/png")));
    assert_eq!(
        error(&icons),
        MetadataError::RepeatedIcon(PictureKind::FileIcon)
    );
}

#[test]
fn repeated_frames() {
    for frames in [
        [text(b"TIT2", &["A"]), text(b"TIT2", &["B"])],
        [described_text("A", &["B"]), described_text("A", &["C"])],
        [url(b"WOAF", "A"), url(b"WOAF", "B")],
        [url(b"WCOM", "A"), url(b"WCOM", "A")],
        [described_url("A", "B"), described_url("A", "C")],
        [
            long_text(b"COMM", b"eng", "A", "B"),
            long_text(b"COMM", b"eng", "A", "C"),
        ],
        [
            picture(PictureKind::FrontCover, "A", image("")),
            picture(PictureKind::BackCover, "A", image("")),
        ],
    ] {
        assert_eq!(error(&frames), MetadataError::RepeatedFrame(frames[0].id));
    }
}

/// Frames whose contents are bytes also have rules.
#[test]
fn repeated_other_frames() {
    let other = |id: &[u8; 4], contents: &[u8]| frame(id, Id3v2Contents::Other(contents.into()));
    for (id, first, second) in [
        (b"MCDI", &b"A"[..], &b"B"[..]),
        (b"PCNT", b"\0\0\0\x01", b"\0\0\0\x02"),
        (b"PRIV", b"owner\0A", b"owner\0A"),
        (b"UFID", b"owner\0A", b"owner\0B"),
        (b"POPM", b"email\0A", b"email\0B"),
        (b"EQU2", b"\0name\0A", b"\x01name\0A"),
        (b"USER", b"\0engA", b"\x03engB"),
    ] {
        let frames = [other(id, first), other(id, second)];
        assert_eq!(error(&frames), MetadataError::RepeatedFrame(*id));
    }
    for (id, first, second) in [
        (b"PRIV", &b"owner\0A"[..], &b"owner\0B"[..]),
        (b"UFID", b"owner 1\0A", b"owner 2\0A"),
        (b"USER", b"\0engA", b"\0deuA"),
        (b"UFID", b"A", b"B"),
    ] {
        encode(&[other(id, first), other(id, second)]).unwrap();
    }
}

/// The size has 28 bits.
#[test]
fn too_long() {
    let data = vec![1; 1 << 28];
    let long = frame(b"PRIV", Id3v2Contents::Other(data));
    assert_eq!(error(&[long]), MetadataError::TooLong);
    let half = frame(b"PRIV", Id3v2Contents::Other(vec![1; 1 << 27]));
    let other = frame(b"PRIV", Id3v2Contents::Other(vec![2; 1 << 27]));
    assert_eq!(error(&[half, other]), MetadataError::TooLong);
}

/// An error keeps the frames of the call before.
#[test]
fn error_keeps_the_options() {
    let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.0; 100]);
    let mut options = EncoderOptions::new();
    let title = [text(b"TIT2", &["A"])];
    options.id3v2_frames(&title).unwrap();
    options.id3v2_frames(&[text(b"TIT2", &[])]).unwrap_err();
    assert!(options.encode(&audio).unwrap() == encode(&title).unwrap());
}
