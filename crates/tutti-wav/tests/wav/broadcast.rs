//! Tests for the `bext` chunk.

use tutti_units::Frame;
use tutti_wav::{BroadcastError, BroadcastExtension, BroadcastFault, Date, LoudnessKind, Time};

use crate::parse_header::{format_chunk, wav_file};

/// Creates the contents of a `bext` chunk, whose fields up to the version have the values of a file
/// that FFmpeg 8 wrote.
fn extension_chunk(version: u16, loudness: [u16; 5], coding_history: &[u8]) -> Vec<u8> {
    let mut contents = vec![0; 602];
    contents[..6].copy_from_slice(b"Take 3");
    contents[256..261].copy_from_slice(b"Tutti");
    contents[288..292].copy_from_slice(b"REF1");
    contents[320..346].copy_from_slice(b"2026-12-2413:05:59\x00\xF2\x05\x2A\x01\0\0\0");
    contents[346..348].copy_from_slice(&version.to_le_bytes());
    for (index, value) in loudness.into_iter().enumerate() {
        contents[412 + 2 * index..][..2].copy_from_slice(&value.to_le_bytes());
    }
    contents.extend_from_slice(coding_history);
    contents
}

fn file_with(contents: &[u8]) -> Vec<u8> {
    wav_file(&[
        (b"bext", contents),
        (b"fmt ", &format_chunk(1, 1, 2, 16)),
        (b"data", &[0; 8]),
    ])
}

fn parse(contents: &[u8]) -> BroadcastExtension {
    BroadcastExtension::parse(&file_with(contents))
        .unwrap()
        .unwrap()
}

/// Returns the date and time of a file with these fields, and the number of faults.
fn date_and_time(date: &[u8; 10], time: &[u8; 8]) -> (Option<Date>, Option<Time>, usize) {
    let mut contents = extension_chunk(0, [0; 5], b"");
    contents[320..330].copy_from_slice(date);
    contents[330..338].copy_from_slice(time);
    let extension = parse(&contents);
    (extension.date, extension.time, extension.faults.len())
}

#[test]
fn fields_of_version_1() {
    let mut contents = extension_chunk(1, [1; 5], b"A=PCM\r\nA=MPEG1L2\r\n\0\0");
    contents[348] = 6;
    contents[411] = 7;
    let extension = parse(&contents);
    assert_eq!(extension.description, b"Take 3");
    assert_eq!(extension.originator, b"Tutti");
    assert_eq!(extension.originator_reference, b"REF1");
    let date = Date {
        year: 2026,
        month: 12,
        day: 24,
    };
    assert_eq!(extension.date, Some(date));
    let time = Time {
        hour: 13,
        minute: 5,
        second: 59,
    };
    assert_eq!(extension.time, Some(time));
    assert_eq!(extension.time_reference, Frame::new(5_000_000_000));
    assert_eq!(extension.version, 1);
    let unique_id = extension.unique_id.unwrap();
    assert_eq!((unique_id[0], unique_id[63]), (6, 7));
    assert_eq!(extension.coding_history, b"A=PCM\r\nA=MPEG1L2\r\n");
    assert_eq!(extension.loudness, Default::default());
    assert_eq!(extension.faults, []);
}

/// Version 0 has other bytes in the place of the identifier, which are reserved.
#[test]
fn fields_of_version_0() {
    let mut contents = extension_chunk(0, [1; 5], b"");
    contents[348] = 6;
    let extension = parse(&contents);
    assert_eq!(extension.unique_id, None);
    assert_eq!(extension.loudness, Default::default());
    assert_eq!(extension.coding_history, b"");
    assert_eq!(parse(&extension_chunk(1, [0; 5], b"")).unique_id, None);
}

/// The stored values are the examples and limits in section 2.4 of the specification.
#[test]
fn loudness() {
    let loudness = |values| {
        let extension = parse(&extension_chunk(2, values, b""));
        (extension.loudness, extension.faults)
    };
    let (values, faults) = loudness([0xF728, 0x04FC, 0xD8F1, 0x270F, 0xFFFF]);
    assert_eq!(values.integrated, Some(-22.64));
    assert_eq!(values.range, Some(12.76));
    assert_eq!(values.max_true_peak, Some(-99.99));
    assert_eq!(values.max_momentary, Some(99.99));
    assert_eq!(values.max_short_term, Some(-0.01));
    assert_eq!(faults, []);

    assert_eq!(loudness([0x7FFF; 5]), (Default::default(), vec![]));

    let (values, faults) = loudness([0xD8F0, 0xFFFF, 0x2710, 0x8000, 0]);
    assert_eq!(values.max_short_term, Some(0.0));
    let invalid = [
        (LoudnessKind::Integrated, -100.0),
        (LoudnessKind::Range, -0.01),
        (LoudnessKind::MaxTruePeak, 100.0),
        (LoudnessKind::MaxMomentary, -327.68),
    ];
    assert_eq!(
        faults,
        invalid.map(|(kind, value)| BroadcastFault::InvalidLoudness { kind, value })
    );
    let (_, faults) = loudness([0, 0, 0, 0, 0x2710]);
    let kind = LoudnessKind::MaxShortTerm;
    assert_eq!(
        faults,
        [BroadcastFault::InvalidLoudness { kind, value: 100.0 }]
    );
    assert_eq!(values.integrated, None);
    assert_eq!(values.range, None);
    assert_eq!(values.max_true_peak, None);
    assert_eq!(values.max_momentary, None);
}

/// Fields without a null character are as long as possible. Bytes after one are not a part of the
/// text: Logic Pro stores other data there.
#[test]
fn text_lengths() {
    let mut contents = extension_chunk(1, [0; 5], b"history");
    contents[..320].fill(b'x');
    let extension = parse(&contents);
    assert_eq!(extension.description, [b'x'; 256]);
    assert_eq!(extension.originator, [b'x'; 32]);
    assert_eq!(extension.originator_reference, [b'x'; 32]);
    assert_eq!(extension.coding_history, b"history");
    contents[0] = 0;
    contents[256 + 5] = 0;
    let extension = parse(&contents);
    assert_eq!(extension.description, b"");
    assert_eq!(extension.originator, b"xxxxx");
}

#[test]
fn dates_and_times() {
    let is_valid = |date, time| {
        let (date, time, faults) = date_and_time(date, time);
        let invalid = usize::from(date.is_none()) + usize::from(time.is_none());
        assert_eq!(faults, invalid);
        (date.is_some(), time.is_some())
    };
    assert_eq!(is_valid(b"0000:01_31", b"00-00 00"), (true, true));
    assert_eq!(is_valid(b"9999.12.31", b"23:59:59"), (true, true));
    assert_eq!(is_valid(b"2024-02-29", b"24:00:00"), (true, false));
    assert_eq!(is_valid(b"2000-02-29", b"00:60:00"), (true, false));
    assert_eq!(is_valid(b"2026-02-29", b"00:00:60"), (false, false));
    assert_eq!(is_valid(b"1900-02-29", b"1:02:03 "), (false, false));
    assert_eq!(is_valid(b"2026-04-31", b"        "), (false, false));
    assert_eq!(is_valid(b"2026-04-30", b"0A:00:00"), (true, false));
    assert_eq!(is_valid(b"2026-00-10", b"00:00:-1"), (false, false));
    assert_eq!(is_valid(b"2026-13-10", b"00:00:00"), (false, true));
    assert_eq!(is_valid(b"2026-12-00", b"00:00:00"), (false, true));
    assert_eq!(is_valid(b"2026-12-32", b"00:00:00"), (false, true));

    // Fields that are not used.
    assert_eq!(date_and_time(&[0; 10], &[0; 8]), (None, None, 0));

    // The fields of a file from Logic Pro.
    let mut contents = extension_chunk(1, [0; 5], b"");
    contents[320..338].copy_from_slice(b"2020-03-2\x0015:13:4\0");
    assert_eq!(
        parse(&contents).faults,
        [
            BroadcastFault::InvalidDate(*b"2020-03-2\0"),
            BroadcastFault::InvalidTime(*b"15:13:4\0")
        ]
    );
}

#[test]
fn chunk_in_the_file() {
    let format = format_chunk(1, 1, 2, 16);
    let samples: (&[u8; 4], &[u8]) = (b"data", &[0; 8]);
    let without = wav_file(&[(b"fmt ", &format), samples]);
    assert_eq!(BroadcastExtension::parse(&without), Ok(None));

    let first = extension_chunk(1, [0; 5], b"");
    let mut second = first.clone();
    second[0] = b'X';
    let chunks = [
        (b"fmt ", &format[..]),
        samples,
        (b"bext", &first),
        (b"bext", &second),
    ];
    let mut file = wav_file(&chunks);
    let extension = BroadcastExtension::parse(&file).unwrap().unwrap();
    assert_eq!(extension.description, b"Take 3");

    let found = file.len() as u64;
    file[4] -= 2;
    let extension = BroadcastExtension::parse(&file).unwrap().unwrap();
    let stated = found - 2;
    let fault = BroadcastFault::FileLenMismatch { stated, found };
    assert_eq!(extension.faults, [fault]);
}

#[test]
fn errors() {
    let error = |file: &[u8]| BroadcastExtension::parse(file).unwrap_err();
    assert_eq!(error(b"FORM\0\0\0\0AIFF"), BroadcastError::NotWav);
    let contents = extension_chunk(1, [0; 5], b"");
    let file = file_with(&contents[..601]);
    assert_eq!(error(&file), BroadcastError::ChunkTooShort(601));
    let file = file_with(&contents);
    let needed = 12 + 8 + 602;
    let truncated = BroadcastError::Truncated { needed };
    assert_eq!(error(&file[..needed as usize - 1]), truncated);
    assert_eq!(
        error(b"BW64\xFF\xFF\xFF\xFFWAVEfmt \0\0\0\0"),
        BroadcastError::MissingSizeChunk
    );
}
