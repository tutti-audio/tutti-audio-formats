//! Tests of reading and writing cue sheets (RFC 9639, section 8.7).

use tutti_buffers::ChannelMap;
use tutti_flac::{
    CueSheet, CueTrack, DecodeError, Decoder, EncoderOptions, IndexPoint, MetadataError,
    SliceReader,
};
use tutti_units::Frame;

use crate::{spec, test_audio};

/// A file with a sector for each of six positions, whose cue sheet `flac` 1.5.0 created from a text
/// file.
const CUE_SHEET_FLAC: &[u8] = include_bytes!("../data/cue_sheet.flac");

fn cue_sheets(file: &[u8]) -> Result<Vec<CueSheet>, DecodeError> {
    Decoder::new(SliceReader::new(file)).unwrap().cue_sheets()
}

fn index_point(number: u8, offset: u64) -> IndexPoint {
    IndexPoint { number, offset }
}

/// The cue sheet of [`CUE_SHEET_FLAC`].
fn cd() -> CueSheet {
    CueSheet {
        catalog_number: "1234567890123".into(),
        lead_in_frames: 88_200,
        is_cd: true,
        tracks: vec![
            CueTrack {
                isrc: "ABCDE1234567".into(),
                ..CueTrack::new(1, Frame::ZERO)
            },
            CueTrack {
                has_pre_emphasis: true,
                index_points: vec![index_point(0, 0), index_point(1, 588), index_point(2, 1764)],
                ..CueTrack::new(2, Frame::new(1176))
            },
        ],
        lead_out: Frame::new(3528),
    }
}

/// A cue sheet with the largest values that are not allowed for a CD.
fn positions() -> CueSheet {
    CueSheet {
        catalog_number: "~ ".repeat(63) + "ab",
        lead_in_frames: 1,
        ..CueSheet::new(
            [
                CueTrack {
                    is_audio: false,
                    index_points: (1..=255).map(|number| index_point(number, 7)).collect(),
                    ..CueTrack::new(254, Frame::new(u64::MAX))
                },
                CueTrack::new(1, Frame::new(5)),
            ],
            Frame::new(11),
        )
    }
}

fn encode(cue_sheets: &[CueSheet]) -> Vec<u8> {
    let mut options = EncoderOptions::new();
    for cue_sheet in cue_sheets {
        options.cue_sheet(cue_sheet).unwrap();
    }
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 100);
    let file = options.encode(&audio).unwrap();
    assert_eq!(tutti_flac::decode(&file).unwrap(), audio.into());
    file
}

#[test]
fn cue_sheet_of_flac() {
    assert_eq!(cue_sheets(CUE_SHEET_FLAC).unwrap(), [cd()]);
}

/// The encoded block has the same bytes as the one of `flac`.
#[test]
fn encoded_block() {
    let block_header = [5, 0, 552_u16.to_be_bytes()[0], 552_u16.to_be_bytes()[1]];
    let find = |file: &[u8]| {
        let position = file
            .windows(17)
            .position(|bytes| &bytes[4..] == b"1234567890123")
            .unwrap();
        file[position..position + 4 + 552].to_vec()
    };
    let expected = find(CUE_SHEET_FLAC);
    assert_eq!(expected[..4], block_header);
    // The block is the last one.
    let mut encoded = find(&encode(&[cd()]));
    assert_eq!(encoded[0], 0x80 | 5);
    encoded[0] = 5;
    assert_eq!(encoded, expected);
}

#[test]
fn round_trip() {
    let empty = CueSheet::new([], Frame::ZERO);
    let expected = [cd(), positions(), empty];
    assert_eq!(cue_sheets(&encode(&expected)).unwrap(), expected);
    assert_eq!(cue_sheets(&encode(&[])).unwrap(), []);
}

/// The lead-out of a CD has the number 170, and other ones 255.
#[test]
fn lead_out_number() {
    for (cue_sheet, number) in [(cd(), 170), (positions(), 255)] {
        let mut options = EncoderOptions::new();
        options.cue_sheet(&cue_sheet).unwrap();
        let encoder = options.encoder::<i16>(spec(ChannelMap::MONO)).unwrap();
        let header = encoder.header();
        let lead_out = header.as_bytes().last_chunk::<36>().unwrap();
        assert_eq!(lead_out[..8], cue_sheet.lead_out.get().to_be_bytes());
        assert_eq!(lead_out[8], number);
        assert_eq!(lead_out[9..], [0; 27]);
    }
}

#[test]
fn incomplete_blocks() {
    let file = encode(&[cd()]);
    let start = 42 + 4;
    for len in [0, 127, 128, 136, 137, 395, 396, 431, 432, 444, 551] {
        let mut file = file.clone();
        file[start - 2..start].copy_from_slice(&(len as u16).to_be_bytes());
        file.drain(start + len..start + 552);
        let error = cue_sheets(&file).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the file is invalid: a cue sheet is incomplete",
            "{len}"
        );
    }
    let mut file = file;
    file[start + 395] = 0;
    let error = cue_sheets(&file).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the file is invalid: a cue sheet has no lead-out"
    );
}

/// Asserts that a changed cue sheet cannot be stored, and that the options do not change.
fn assert_invalid(cue_sheet: CueSheet, reason: &str, change: impl FnOnce(&mut CueSheet)) {
    let mut options = EncoderOptions::new();
    options.cue_sheet(&cue_sheet).unwrap();
    let mut invalid = cue_sheet.clone();
    change(&mut invalid);
    match options.cue_sheet(&invalid) {
        Err(MetadataError::InvalidCueSheet(found)) => assert!(found.contains(reason), "{found}"),
        result => panic!("{result:?} instead of {reason}"),
    }
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 1);
    let file = options.encode(&audio).unwrap();
    assert_eq!(cue_sheets(&file).unwrap(), [cue_sheet]);
}

#[test]
fn invalid_cds() {
    const NOT_IN_SECTOR: &str = "multiple of 588";
    assert_invalid(cd(), "13 digits", |sheet| {
        sheet.catalog_number = "123456789012".into();
    });
    assert_invalid(cd(), "13 digits", |sheet| {
        sheet.catalog_number = "123456789012a".into();
    });
    assert_invalid(cd(), "two seconds", |sheet| sheet.lead_in_frames -= 1);
    assert_invalid(cd(), NOT_IN_SECTOR, |sheet| sheet.lead_out = Frame::new(1));
    assert_invalid(cd(), NOT_IN_SECTOR, |sheet| {
        sheet.tracks[1].position = Frame::new(587);
    });
    assert_invalid(cd(), NOT_IN_SECTOR, |sheet| {
        sheet.tracks[1].index_points[2].offset = 589;
    });
    assert_invalid(cd(), "track number", |sheet| sheet.tracks[0].number = 100);
    assert_invalid(cd(), "too many", |sheet| {
        sheet.tracks[0].index_points = (0..=100).map(|number| index_point(number, 0)).collect();
    });
    // These are the highest numbers.
    let mut sheet = cd();
    sheet.catalog_number.clear();
    sheet.tracks[0].number = 99;
    sheet.tracks[0].index_points = (0..=99).map(|number| index_point(number, 0)).collect();
    EncoderOptions::new().cue_sheet(&sheet).unwrap();
}

#[test]
fn invalid_positions() {
    for number in [0, 255] {
        assert_invalid(positions(), "track number", |sheet| {
            sheet.tracks[0].number = number;
        });
    }
    assert_invalid(positions(), "same number", |sheet| {
        sheet.tracks[1].number = 254;
    });
    for catalog_number in ["a".repeat(129), "é".into(), "\n".into(), "a\0".into()] {
        assert_invalid(positions(), "catalog number", |sheet| {
            sheet.catalog_number = catalog_number;
        });
    }
    for isrc in [
        "ABCDE123456",
        "ABCDE12345678",
        "ABCDE-123456",
        "ABCDE12345é",
    ] {
        assert_invalid(positions(), "ISRC", |sheet| {
            sheet.tracks[1].isrc = isrc.into();
        });
    }
    for index_points in [vec![], vec![index_point(2, 0)]] {
        assert_invalid(positions(), "0 or 1", |sheet| {
            sheet.tracks[1].index_points = index_points;
        });
    }
    for numbers in [[0, 2], [1, 1], [1, 0]] {
        assert_invalid(positions(), "successive", |sheet| {
            sheet.tracks[1].index_points = numbers.map(|number| index_point(number, 0)).into();
        });
    }
    assert_invalid(positions(), "too many", |sheet| {
        sheet.tracks[1].index_points = (0..=255).map(|number| index_point(number, 0)).collect();
    });
}

/// Reading the cue sheets does not change the position.
#[test]
fn decode_around_cue_sheets() {
    let mut decoder = Decoder::new(SliceReader::new(CUE_SHEET_FLAC)).unwrap();
    let mut samples = [0i16; 2 * 100];
    for start in [0, 100] {
        let channels = decoder.spec().channels.channels();
        let block = tutti_buffers::InterleavedMut::new(&mut samples, channels).unwrap();
        decoder.decode(block).unwrap();
        // The file has these samples.
        for (index, samples) in samples.chunks(2).enumerate() {
            let position = start + index as i16;
            assert_eq!(samples, [position % 200, -(position % 300)]);
        }
        decoder.cue_sheets().unwrap();
        assert_eq!(decoder.position(), Frame::new(start as u64 + 100));
    }
}
