//! Tests of reading ID3 tags.

use tutti_buffers::InterleavedMut;
use tutti_mp3::{
    DecodeError, Decoder, Id3v1Tag, Id3v2Contents, Id3v2Fault, Id3v2Tag, Picture, PictureKind,
    PictureSource, SliceReader,
};
use tutti_units::Frame;

use crate::{STEREO, decode};

/// Written by FFmpeg 8, with a tag of version 2.3, a picture, and an ID3v1 tag.
const TAGS: &[u8] = include_bytes!("../data/tags.mp3");

/// The identifiers of version 2.2 and those of version 2.3 with the same meaning.
const SHORT_IDS: &str = "\
    BUF:RBUF CNT:PCNT COM:COMM CRA:AENC EQU:EQUA ETC:ETCO GEO:GEOB IPL:IPLS LNK:LINK \
    MCI:MCDI MLL:MLLT PIC:APIC POP:POPM REV:RVRB RVA:RVAD SLT:SYLT STC:SYTC TAL:TALB \
    TBP:TBPM TCM:TCOM TCO:TCON TCR:TCOP TDA:TDAT TDY:TDLY TEN:TENC TFT:TFLT TIM:TIME \
    TKE:TKEY TLA:TLAN TLE:TLEN TMT:TMED TOA:TOPE TOF:TOFN TOL:TOLY TOR:TORY TOT:TOAL \
    TP1:TPE1 TP2:TPE2 TP3:TPE3 TP4:TPE4 TPA:TPOS TPB:TPUB TRC:TSRC TRD:TRDA TRK:TRCK \
    TSI:TSIZ TSS:TSSE TT1:TIT1 TT2:TIT2 TT3:TIT3 TXT:TEXT TXX:TXXX TYE:TYER UFI:UFID \
    ULT:USLT WAF:WOAF WAR:WOAR WAS:WOAS WCM:WCOM WCP:WCOP WPB:WPUB WXX:WXXX";

fn decoder(file: &[u8]) -> Decoder<SliceReader<'_>> {
    Decoder::new(SliceReader::new(file)).unwrap()
}

/// Returns the ID3v2 tag of a file with `tag` before the audio.
#[track_caller]
fn parse(tag: &[u8]) -> Id3v2Tag {
    let file = [tag, STEREO].concat();
    decoder(&file).id3v2_tag().unwrap().unwrap()
}

/// Returns the contents of the only frame of a tag of `version`.
#[track_caller]
fn contents(version: u8, id: &[u8], contents: &[u8]) -> Id3v2Contents {
    let mut parsed = parse(&tag(version, 0, &frame(version, id, 0, contents)));
    assert_eq!(parsed.faults, []);
    assert_eq!(parsed.frames.len(), 1);
    parsed.frames.remove(0).contents
}

fn synchsafe(number: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| (number >> shift & 0x7F) as u8)
}

fn tag(version: u8, flags: u8, body: &[u8]) -> Vec<u8> {
    let header = [b'I', b'D', b'3', version, 0, flags];
    [&header[..], &synchsafe(body.len()), body].concat()
}

fn frame(version: u8, id: &[u8], format_flags: u8, contents: &[u8]) -> Vec<u8> {
    let len = contents.len();
    let mut frame = id.to_vec();
    match version {
        2 => frame.extend_from_slice(&(len as u32).to_be_bytes()[1..]),
        3 => frame.extend_from_slice(&(len as u32).to_be_bytes()),
        _ => frame.extend_from_slice(&synchsafe(len)),
    }
    if version > 2 {
        frame.extend_from_slice(&[0, format_flags]);
    }
    frame.extend_from_slice(contents);
    frame
}

fn text(texts: &[&str]) -> Id3v2Contents {
    Id3v2Contents::Text(texts.iter().map(|&text| text.into()).collect())
}

#[test]
fn tags_of_ffmpeg() {
    let mut decoder = decoder(TAGS);
    let tag = decoder.id3v2_tag().unwrap().unwrap();
    assert_eq!(tag.version, 3);
    assert_eq!(tag.faults, []);
    assert_eq!(tag.text(*b"TIT2"), Some("Mörgen 朝"));
    assert_eq!(tag.text(*b"TPE1"), Some("Ada"));
    assert_eq!(tag.text(*b"TRCK"), Some("3/9"));
    assert_eq!(tag.text(*b"TCON"), Some("Jazz"));
    assert_eq!(tag.text(*b"TYER"), Some("2024"));
    assert_eq!(tag.text(*b"TALB"), None);
    let comment = Id3v2Contents::DescribedText {
        description: "comment".into(),
        texts: vec!["x".into()],
    };
    assert!(tag.frames.iter().any(|frame| frame.contents == comment));
    let pictures: Vec<_> = tag.pictures().collect();
    assert_eq!(pictures.len(), 1);
    assert_eq!(pictures[0].kind, PictureKind::FrontCover);
    assert_eq!(pictures[0].description, "Red");
    let PictureSource::Image { media_type, data } = &pictures[0].source else {
        panic!("the picture is in the file");
    };
    assert_eq!(media_type, "image/png");
    assert!(data.starts_with(b"\x89PNG\r\n") && data.ends_with(b"IEND\xAE\x42\x60\x82"));

    let expected = Id3v1Tag {
        title: "Mörgen 朝".into(),
        artist: "Ada".into(),
        album: Vec::new(),
        year: "2024".into(),
        comment: "x".into(),
        track: Some(3),
        genre: 8,
    };
    assert_eq!(decoder.id3v1_tag().unwrap(), Some(expected));
}

#[test]
fn no_tags() {
    let mut decoder = decoder(STEREO);
    assert_eq!(decoder.id3v2_tag().unwrap(), None);
    assert_eq!(decoder.id3v1_tag().unwrap(), None);
}

/// Reading the tags does not change which samples are decoded next.
#[test]
fn decode_around_tags() {
    let expected = decode(TAGS);
    let mut decoder = decoder(TAGS);
    let mut samples: Vec<f32> = Vec::new();
    for len in [0, 1, 600, 900] {
        decoder.id3v2_tag().unwrap();
        decoder.id3v1_tag().unwrap();
        assert_eq!(decoder.position().get(), samples.len() as u64);
        let mut block = vec![0.0; len];
        let frames = decoder.decode(InterleavedMut::mono(&mut block)).unwrap();
        assert!(frames.get() == len);
        samples.extend(block);
    }
    assert!(samples == expected[..samples.len()]);
}

/// The encodings of the specification, and what follows the end of a text.
#[test]
fn text_encodings() {
    for version in [3, 4] {
        let check = |bytes: &[u8], expected: &str| {
            let found = contents(version, b"TIT2", bytes);
            assert_eq!(found, text(&[expected]), "{version} {bytes:?}");
        };
        check(b"\0ab", "ab");
        check(b"\0ab\0", "ab");
        check(b"\0\xE9\x80", "é\u{80}");
        check(b"\x01\xFF\xFEa\0\x34\xD8\x1E\xDD", "a𝄞");
        check(b"\x01\xFE\xFF\0a\xD8\x34\xDD\x1E\0\0", "a𝄞");
        check(b"\x01\0a", "a");
        check(b"\x01\xFF\xFE\x34\xD8a\0", "\u{FFFD}a");
        check(b"\x01\xFF\xFEa\0b", "a");
        check(b"\x01", "");
        check(b"\x02\0a\0b", "ab");
        check(b"\x03\xC3\xA9", "é");
        check(b"\x03\xC3", "\u{FFFD}");
    }
}

/// Only version 2.4 allows several texts. Before, everything after the first one is ignored.
#[test]
fn several_texts() {
    let list = b"\0a\0\0b\0";
    assert_eq!(contents(4, b"TPE1", list), text(&["a", "", "b"]));
    assert_eq!(contents(3, b"TPE1", list), text(&["a"]));
    assert_eq!(contents(2, b"TP1", list), text(&["a"]));
    let list = b"\x01\xFF\xFEa\0\0\0\xFE\xFF\0b\0\0\0c";
    assert_eq!(contents(4, b"TPE1", list), text(&["a", "b", "c"]));
}

#[test]
fn described_contents() {
    let found = contents(4, b"TXXX", b"\x03key\0a\0b");
    let expected = Id3v2Contents::DescribedText {
        description: "key".into(),
        texts: vec!["a".into(), "b".into()],
    };
    assert_eq!(found, expected);

    // The address is always in ISO 8859-1.
    let found = contents(3, b"WXXX", b"\x01\xFF\xFEk\0\0\0http://a.b/\xE9\0junk");
    let expected = Id3v2Contents::DescribedUrl {
        description: "k".into(),
        url: "http://a.b/é".into(),
    };
    assert_eq!(found, expected);
    let found = contents(4, b"WCOM", b"http://a.b\0junk");
    assert_eq!(found, Id3v2Contents::Url("http://a.b".into()));

    for id in [b"COMM", b"USLT"] {
        let found = contents(3, id, b"\x01eng\xFF\xFEk\0\0\0\xFF\xFEa\0\n\0b\0");
        let expected = Id3v2Contents::LongText {
            language: *b"eng",
            description: "k".into(),
            text: "a\nb".into(),
        };
        assert_eq!(found, expected);
    }
}

#[test]
fn pictures() {
    let picture = |kind, description: &str, source| {
        Id3v2Contents::Picture(Picture {
            kind,
            description: description.into(),
            source,
        })
    };
    let image = |media_type: &str, data: &[u8]| PictureSource::Image {
        media_type: media_type.into(),
        data: data.into(),
    };
    let found = contents(4, b"APIC", b"\x03image/png\0\x04\xC3\xA9\0\0data\0");
    let expected = picture(PictureKind::BackCover, "é", image("image/png", b"\0data\0"));
    assert_eq!(found, expected);
    // In UTF-16, the description ends at a character of zero, not at the first two bytes of zero.
    let found = contents(3, b"APIC", b"\x01\0\x14\xFE\xFF\x01\0\0a\0\0data");
    let expected = picture(PictureKind::PublisherLogo, "Āa", image("", b"data"));
    assert_eq!(found, expected);
    let found = contents(3, b"APIC", b"\0-->\0\x15\0http://a.b/c.png");
    let source = PictureSource::Uri("http://a.b/c.png".into());
    assert_eq!(found, picture(PictureKind::Reserved(0x15), "", source));
    for (format, media_type) in [
        (b"PNG", "image/png"),
        (b"JPG", "image/jpeg"),
        (b"GIF", "GIF"),
    ] {
        let bytes = [&b"\0"[..], format, b"\0a\0data"].concat();
        let expected = picture(PictureKind::Other, "a", image(media_type, b"data"));
        assert_eq!(contents(2, b"PIC", &bytes), expected);
    }
}

/// Contents that do not have the format of their frame are returned as they are.
#[test]
fn other_contents() {
    for (id, bytes) in [
        (b"PRIV", &b"owner\0data"[..]),
        (b"TIT2", b""),
        (b"TIT2", b"\x04a"),
        (b"TXXX", b"\0key"),
        (b"WXXX", b"\0key"),
        (b"COMM", b"\0en"),
        (b"COMM", b"\0engkey"),
        (b"APIC", b"\0image/png"),
        (b"APIC", b"\0image/png\0"),
        (b"APIC", b"\0image/png\0\x03cover"),
    ] {
        let expected = Id3v2Contents::Other(bytes.to_vec());
        assert_eq!(contents(3, id, bytes), expected, "{bytes:?}");
    }
}

/// The identifiers of version 2.2 have three characters.
#[test]
fn short_ids() {
    let ids: Vec<(&str, &str)> = SHORT_IDS
        .split_ascii_whitespace()
        .map(|ids| ids.split_once(':').unwrap())
        .chain([("TCP", "TCP "), ("XYZ", "XYZ ")])
        .collect();
    let frames: Vec<_> = ids
        .iter()
        .map(|(id, _)| frame(2, id.as_bytes(), 0, b"\0a\0"))
        .collect();
    let tag = parse(&tag(2, 0, &frames.concat()));
    assert_eq!(tag.version, 2);
    let found: Vec<_> = tag
        .frames
        .iter()
        .map(|frame| str::from_utf8(&frame.id).unwrap())
        .collect();
    let expected: Vec<_> = ids.iter().map(|&(_, id)| id).collect();
    assert_eq!(found, expected);
    assert_eq!(tag.text(*b"TCP "), Some("a"));
}

/// Some tags are changed so that they contain nothing that looks like the start of an MP3 frame.
#[test]
fn unsynchronized() {
    let expected = Id3v2Contents::Other(vec![0xFF, 0xE0, 0xFF, 0, 0xFF]);
    let changed = [0xFF, 0, 0xE0, 0xFF, 0, 0, 0xFF, 0];
    for version in [2, 3] {
        let id = &b"PRIV"[..if version == 2 { 3 } else { 4 }];
        // The size is the one before the change.
        let mut body = frame(version, id, 0, &[0; 5]);
        body.truncate(body.len() - 5);
        body.extend(changed);
        let tag = parse(&tag(version, 0x80, &body));
        assert_eq!(tag.frames[0].contents, expected);
        assert_eq!(tag.faults, []);
    }
    // In version 2.4, the size is the one after the change. The flag of the tag is for all frames.
    let body = frame(4, b"PRIV", 0x02, &changed);
    let only_frame = parse(&tag(4, 0, &body));
    let all_frames = parse(&tag(4, 0x80, &frame(4, b"PRIV", 0, &changed)));
    for tag in [only_frame, all_frames] {
        assert_eq!(tag.frames[0].contents, expected);
        assert_eq!(tag.faults, []);
    }
}

/// A group and a size can precede the contents.
#[test]
fn additional_fields() {
    let check = |version, flags, contents: &[u8]| {
        let tag = parse(&tag(version, 0, &frame(version, b"TIT2", flags, contents)));
        assert_eq!(tag.text(*b"TIT2"), Some("a"), "{version} {flags:#x}");
    };
    check(3, 0x20, b"G\0a");
    check(4, 0x40, b"G\0a");
    check(4, 0x01, b"\0\0\0\x02\0a");
    check(4, 0x41, b"G\0\0\0\x02\0a");
    // The additional fields are also unsynchronized.
    check(4, 0x43, b"\xFF\0\0\0\0\x02\0a");
}

/// The numbers of the kinds, from the description of the `APIC` frame.
#[test]
fn picture_kinds() {
    let kinds = [
        PictureKind::Other,
        PictureKind::PngFileIcon,
        PictureKind::FileIcon,
        PictureKind::FrontCover,
        PictureKind::BackCover,
        PictureKind::LinerNotes,
        PictureKind::MediaLabel,
        PictureKind::LeadArtist,
        PictureKind::Artist,
        PictureKind::Conductor,
        PictureKind::Band,
        PictureKind::Composer,
        PictureKind::Lyricist,
        PictureKind::RecordingLocation,
        PictureKind::DuringRecording,
        PictureKind::DuringPerformance,
        PictureKind::VideoCapture,
        PictureKind::BrightColoredFish,
        PictureKind::Illustration,
        PictureKind::ArtistLogo,
        PictureKind::PublisherLogo,
        PictureKind::Reserved(21),
    ];
    for (number, kind) in (0..).zip(kinds) {
        let bytes = [0, 0, number, 0];
        let Id3v2Contents::Picture(picture) = contents(3, b"APIC", &bytes) else {
            panic!("the picture {number} is valid");
        };
        assert_eq!(picture.kind, kind);
    }
}

/// Compressed and encrypted frames are left out, and so are those with unknown flags.
#[test]
fn unsupported_frames() {
    for (version, flags) in [
        (3, 0x80),
        (3, 0x40),
        (3, 0x01),
        (4, 0x08),
        (4, 0x04),
        (4, 0x80),
        // The size has four bytes, but the frame only two.
        (4, 0x01),
    ] {
        let frames = [
            frame(version, b"TIT2", flags, b"\0a"),
            frame(version, b"TPE1", 0, b"\0b"),
        ];
        let tag = parse(&tag(version, 0, &frames.concat()));
        assert_eq!(tag.faults, [Id3v2Fault::UnsupportedFrame(*b"TIT2")]);
        assert_eq!(tag.frames.len(), 1, "{version} {flags:#x}");
        assert_eq!(tag.text(*b"TPE1"), Some("b"));
    }
    // The number of the group is missing.
    for (version, flags) in [(3, 0x20), (4, 0x40)] {
        let tag = parse(&tag(version, 0, &frame(version, b"TIT2", flags, b"")));
        assert_eq!(tag.faults, [Id3v2Fault::UnsupportedFrame(*b"TIT2")]);
        assert_eq!(tag.frames, []);
    }
    // The specification requires to ignore a tag that is compressed as a whole.
    let compressed = tag(2, 0x40, &frame(2, b"TT2", 0, b"\0a"));
    let file = [&compressed, STEREO].concat();
    assert_eq!(decoder(&file).id3v2_tag().unwrap(), None);
}

#[test]
fn extended_header() {
    // In version 2.3, the size does not include itself.
    let third = b"\0\0\0\x06\0\0\0\0\0\0";
    let fourth = b"\0\0\0\x0C\x01\x20\x05\0\0\0\0\0";
    for (version, header) in [(3, &third[..]), (4, fourth)] {
        let frame = frame(version, b"TIT2", 0, b"\0a");
        let found = parse(&tag(version, 0x40, &[header, &frame].concat()));
        assert_eq!(found.text(*b"TIT2"), Some("a"));
        assert_eq!(found.faults, []);
        let too_long = parse(&tag(version, 0x40, b"\0\0\x01\0\0\0"));
        assert_eq!(too_long.faults, [Id3v2Fault::InvalidFrame { found: 0 }]);
    }
    // In version 2.3, the extended header is also unsynchronized.
    let header = b"\0\0\0\x0A\x80\0\0\0\0\0\xFF\0\0\0\0";
    let body = [&header[..], &frame(3, b"TIT2", 0, b"\0a")].concat();
    let found = parse(&tag(3, 0xC0, &body));
    assert_eq!(found.text(*b"TIT2"), Some("a"));
    assert_eq!(found.faults, []);
}

/// In version 2.4, each byte of the size of a frame has only seven bits.
#[test]
fn invalid_frame_sizes() {
    let mut frame = frame(4, b"TIT2", 0, &[0; 200]);
    assert_eq!(frame[4..8], [0, 0, 1, 72]);
    let valid = parse(&tag(4, 0, &frame));
    assert_eq!((valid.frames.len(), valid.faults.len()), (1, 0));
    // With eight bits, this would be the same size.
    frame[4..8].copy_from_slice(&[0, 0, 0, 200]);
    let invalid = parse(&tag(4, 0, &frame));
    assert_eq!(invalid.frames, []);
    assert_eq!(invalid.faults, [Id3v2Fault::InvalidFrame { found: 0 }]);
}

#[test]
fn padding_and_invalid_frames() {
    let first = frame(4, b"TIT2", 0, b"\0a");
    for (after, is_valid) in [
        (&[0; 1][..], true),
        (&[0; 50], true),
        (b"TPE1", false),
        (b"tpe1\0\0\0\x02\0\0\0a", false),
        (b"TPE1\0\0\0\x03\0\0\0a", false),
        (b"TPE1\0\0\0\x80\0\0\0a", false),
    ] {
        let tag = parse(&tag(4, 0, &[&first, after].concat()));
        assert_eq!(tag.text(*b"TIT2"), Some("a"));
        assert_eq!(tag.frames.len(), 1);
        let fault = Id3v2Fault::InvalidFrame { found: 1 };
        assert_eq!(tag.faults, if is_valid { vec![] } else { vec![fault] });
    }
}

/// The first tag before the audio is used, otherwise the last one after it.
#[test]
fn positions() {
    let title = |title: &str| {
        let contents = [b"\0", title.as_bytes()].concat();
        tag(4, 0, &frame(4, b"TIT2", 0, &contents))
    };
    let with_footer = |title: &str| {
        let contents = [b"\0", title.as_bytes()].concat();
        let mut tag = tag(4, 0x10, &frame(4, b"TIT2", 0, &contents));
        let footer = [b"3DI", &tag[3..10]].concat();
        tag.extend(footer);
        tag
    };
    let mut first_version = b"TAG".to_vec();
    first_version.resize(128, 0);
    let ape = [
        &b"APETAGEX\xD0\x07\0\0\x20\0\0\0\0\0\0\0\0\0\0\xA0"[..],
        &[0; 40],
    ]
    .concat();
    let check = |parts: &[&[u8]], expected: &str| {
        let file = parts.concat();
        let tag = decoder(&file).id3v2_tag().unwrap().unwrap();
        assert_eq!(tag.text(*b"TIT2"), Some(expected));
        assert_eq!(tag.faults, []);
    };
    check(&[&title("a"), &title("b"), STEREO, &with_footer("c")], "a");
    check(&[&with_footer("a"), STEREO], "a");
    check(&[&ape, &title("a"), STEREO], "a");
    check(&[STEREO, &with_footer("a"), &with_footer("b")], "b");
    check(&[STEREO, &with_footer("a"), &first_version], "a");
}

#[test]
fn first_version() {
    let mut tag = b"TAG".to_vec();
    tag.extend_from_slice(&[b't'; 30]);
    tag.extend_from_slice(b"artist padded with spaces     ");
    tag.extend_from_slice(b"album\0junk\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
    tag.extend_from_slice(b"1999");
    tag.extend_from_slice(&[b'c'; 30]);
    tag.push(255);
    let parse = |tag: &[u8]| {
        let file = [STEREO, tag].concat();
        decoder(&file).id3v1_tag().unwrap().unwrap()
    };
    let expected = Id3v1Tag {
        title: vec![b't'; 30],
        artist: b"artist padded with spaces".to_vec(),
        album: b"album".to_vec(),
        year: b"1999".to_vec(),
        comment: vec![b'c'; 30],
        track: None,
        genre: 255,
    };
    assert_eq!(parse(&tag), expected);
    // Version 1.1 has the number of the track after a zero.
    tag[125..127].copy_from_slice(&[0, 12]);
    let with_track = parse(&tag);
    assert_eq!(with_track.comment, [b'c'; 28]);
    assert_eq!(with_track.track, Some(12));
    tag[126] = 0;
    assert_eq!(parse(&tag).track, None);
}

/// The other decoder reads a file with the same size and other contents.
#[test]
fn different_file() {
    let decoder = decoder(TAGS);
    let zeros = vec![0; TAGS.len()];
    let mut other = decoder.with_reader(SliceReader::new(&zeros)).unwrap();
    let is_invalid = |error| matches!(error, DecodeError::InvalidData(_));
    assert!(is_invalid(other.id3v2_tag().unwrap_err()));
    assert!(is_invalid(other.id3v1_tag().unwrap_err()));
    let mut same = decoder.with_reader(SliceReader::new(TAGS)).unwrap();
    same.seek(Frame::new(100)).unwrap();
    assert!(same.id3v2_tag().unwrap().is_some());
}

/// Each prefix of a tag is parsed without a panic, and the complete frames are kept.
#[test]
fn incomplete_tags() {
    let body = [
        frame(3, b"TIT2", 0, b"\x01\xFF\xFEa\0"),
        frame(3, b"APIC", 0x20, b"G\0image/png\0\x03\0data"),
        frame(3, b"COMM", 0, b"\0eng\0text"),
    ]
    .concat();
    let whole = parse(&tag(3, 0, &body));
    assert_eq!(whole.frames.len(), 3);
    for len in 0..body.len() {
        let part = parse(&tag(3, 0, &body[..len]));
        assert_eq!(part.frames, whole.frames[..part.frames.len()]);
        let is_whole_frames = [0, 15, 43].contains(&len);
        assert_eq!(part.faults.is_empty(), is_whole_frames, "{len}");
    }
}
