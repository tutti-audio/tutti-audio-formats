//! Tests for files with 64-bit sizes (RF64 and BW64).

use tutti_units::Frame;
use tutti_wav::{Header, HeaderError, Instrument, InstrumentError, decode};

use crate::parse_header::format_chunk;

/// The value of a 32-bit size that is stored in the `ds64` chunk instead.
const IN_SIZE_CHUNK: u32 = u32::MAX;

/// Creates the contents of a `ds64` chunk.
fn size_chunk(file_size: u64, data_size: u64, table: &[(&[u8; 4], u64)]) -> Vec<u8> {
    let mut body = file_size.to_le_bytes().to_vec();
    body.extend_from_slice(&data_size.to_le_bytes());
    body.extend_from_slice(&[0; 8]);
    body.extend_from_slice(&(table.len() as u32).to_le_bytes());
    for (id, size) in table {
        body.extend_from_slice(*id);
        body.extend_from_slice(&size.to_le_bytes());
    }
    body
}

/// Creates a file from chunk identifiers, stored 32-bit sizes, and contents.
fn file_with(file_id: &[u8; 4], file_size: u32, chunks: &[(&[u8; 4], u32, &[u8])]) -> Vec<u8> {
    let mut file = file_id.to_vec();
    file.extend_from_slice(&file_size.to_le_bytes());
    file.extend_from_slice(b"WAVE");
    for (id, size, body) in chunks {
        file.extend_from_slice(*id);
        file.extend_from_slice(&size.to_le_bytes());
        file.extend_from_slice(body);
        file.resize(file.len().next_multiple_of(2), 0);
    }
    file
}

/// Creates a mono 16-bit file whose `ds64` chunk contains the size of the samples.
fn mono_file(file_id: &[u8; 4], sizes: &[u8], data_size: u32, samples: &[u8]) -> Vec<u8> {
    let format = format_chunk(1, 1, 2, 16);
    file_with(
        file_id,
        IN_SIZE_CHUNK,
        &[
            (b"ds64", sizes.len() as u32, sizes),
            (b"fmt ", 16, &format),
            (b"data", data_size, samples),
        ],
    )
}

#[test]
fn more_than_4_gib() {
    let sizes = size_chunk(6_000_000_072, 6_000_000_000, &[]);
    for file_id in [b"RF64", b"BW64"] {
        let header = Header::parse(&mono_file(file_id, &sizes, IN_SIZE_CHUNK, &[])).unwrap();
        assert_eq!(header.frames(), Frame::new(3_000_000_000));
        assert_eq!(header.stated_file_len(), 6_000_000_080);
        let decoder = header.decoder::<i16>().unwrap();
        assert_eq!(
            decoder.byte_range(Frame::new(2_999_999_999)..Frame::new(u64::MAX)),
            6_000_000_078..6_000_000_080
        );
    }
}

/// The start of a file that FFmpeg 8 wrote with `-rf64 always`, with the first two of its frames.
#[test]
fn file_from_ffmpeg() {
    let file = b"\
        RF64\xFF\xFF\xFF\xFFWAVEds64\x1C\x00\x00\x00*\x01\x00\x00\x00\x00\x00\x00\xC0\
        \x00\x00\x00\x00\x00\x00\x000\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00fmt \
        \x10\x00\x00\x00\x01\x00\x02\x00\x80\xBB\x00\x00\x00\xEE\x02\x00\x04\x00\x10\x00\
        LIST\x1A\x00\x00\x00INFOISFT\x0E\x00\x00\x00Lavf62.12.103\x00data\xFF\xFF\xFF\
        \xFF\x00\x00\x00\x00z\x01z\x01";
    let header = Header::parse(file).unwrap();
    assert_eq!(header.frames(), Frame::new(48));
    assert_eq!(header.stated_file_len(), 306);
    let first_frames = header.with_file_len(file.len() as u64);
    assert_eq!(first_frames.frames(), Frame::new(2));
    let bytes = first_frames
        .decoder::<i16>()
        .unwrap()
        .byte_range(Frame::new(1)..Frame::new(2));
    assert_eq!(
        file[bytes.start as usize..bytes.end as usize],
        [0x7A, 0x01, 0x7A, 0x01]
    );
}

/// A 32-bit size is only replaced if it is `u32::MAX`.
#[test]
fn stored_32_bit_sizes() {
    let sizes = size_chunk(1000, 1000, &[(b"fmt ", 1000)]);
    let mut file = mono_file(b"RF64", &sizes, 4, &[1, 0, 2, 0]);
    let stated = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&stated.to_le_bytes());
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.stated_file_len(), file.len() as u64);
    let read = decode(&file).unwrap();
    assert_eq!(read.into_audio_buf::<i16>().as_planes().plane(0), [1, 2]);
}

/// In a RIFF file, `u32::MAX` is a size like any other, and `ds64` an unknown chunk.
#[test]
fn riff_file_with_a_size_chunk() {
    let file = mono_file(b"RIFF", &size_chunk(10, 10, &[]), IN_SIZE_CHUNK, &[]);
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.frames(), Frame::new(u64::from(u32::MAX / 2)));
    assert_eq!(header.stated_file_len(), u64::from(u32::MAX) + 8);
}

#[test]
fn sizes_of_other_chunks() {
    let sizes = size_chunk(
        0,
        2,
        &[(b"big2", 5), (b"none", 9), (b"big1", 3), (b"big1", 7)],
    );
    let format = format_chunk(1, 1, 2, 16);
    let chunks: [(&[u8; 4], u32, &[u8]); 5] = [
        (b"ds64", sizes.len() as u32, &sizes),
        (b"big2", IN_SIZE_CHUNK, &[0; 5]),
        (b"big1", IN_SIZE_CHUNK, &[0; 3]),
        (b"fmt ", 16, &format),
        (b"data", IN_SIZE_CHUNK, &[7, 0]),
    ];
    let read = decode(&file_with(b"RF64", IN_SIZE_CHUNK, &chunks)).unwrap();
    assert_eq!(read.into_audio_buf::<i16>().as_planes().plane(0), [7]);

    // A size that is not in the table is the stored one.
    let other_chunk = size_chunk(0, 2, &[(b"next", 5)]);
    let chunks = [(b"ds64", 40, &other_chunk[..]), chunks[1]];
    let file = file_with(b"RF64", IN_SIZE_CHUNK, &chunks);
    let needed = 60 + 8 + (1 << 32) + 8;
    assert_eq!(Header::parse(&file), Err(HeaderError::Truncated { needed }));
}

#[test]
fn largest_sizes() {
    let sizes = size_chunk(u64::MAX, u64::MAX, &[(b"big1", u64::MAX)]);
    let file = mono_file(b"RF64", &sizes, IN_SIZE_CHUNK, &[]);
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.stated_file_len(), u64::MAX);
    let samples_start = file.len() as u64;
    assert_eq!(
        header.frames(),
        Frame::new((u64::MAX - samples_start) / 2),
        "the samples end before a position that does not fit in 64 bits"
    );
    let end = header.decoder::<i16>().unwrap();
    let end = end.byte_range(header.frames()..Frame::new(u64::MAX));
    assert!(end.is_empty());

    let chunks = [(b"ds64", 40, &sizes[..]), (b"big1", IN_SIZE_CHUNK, &[])];
    let file = file_with(b"RF64", IN_SIZE_CHUNK, &chunks);
    let truncated = HeaderError::Truncated { needed: u64::MAX };
    assert_eq!(Header::parse(&file), Err(truncated));
    let truncated = InstrumentError::Truncated { needed: u64::MAX };
    assert_eq!(Instrument::parse(&file), Err(truncated));
}

#[test]
fn invalid_size_chunk() {
    let errors = |chunks: &[(&[u8; 4], u32, &[u8])]| {
        let file = file_with(b"RF64", IN_SIZE_CHUNK, chunks);
        (
            Header::parse(&file).unwrap_err(),
            Instrument::parse(&file).unwrap_err(),
        )
    };
    let format = format_chunk(1, 1, 2, 16);
    assert_eq!(
        errors(&[(b"fmt ", 16, &format)]),
        (
            HeaderError::MissingSizeChunk,
            InstrumentError::MissingSizeChunk
        )
    );
    let too_short = |expected, found| {
        (
            HeaderError::SizeChunkTooShort { expected, found },
            InstrumentError::SizeChunkTooShort { expected, found },
        )
    };
    assert_eq!(errors(&[(b"ds64", 27, &[0; 27])]), too_short(28, 27));
    let sizes = size_chunk(0, 0, &[(b"big1", 1), (b"big2", 1)]);
    assert_eq!(errors(&[(b"ds64", 51, &sizes)]), too_short(52, 51));
}

/// Supplying the requested number of bytes each time parses the header without reading any samples.
#[test]
fn truncated_header_reports_needed_bytes() {
    let sizes = size_chunk(0, 4, &[(b"big1", 1)]);
    let file = mono_file(b"RF64", &sizes, IN_SIZE_CHUNK, &[0; 4]);
    let mut lens = vec![0];
    while let Err(error) = Header::parse(&file[..lens[lens.len() - 1]]) {
        let HeaderError::Truncated { needed } = error else {
            panic!("{error}");
        };
        assert!(needed > lens[lens.len() - 1] as u64);
        lens.push(needed as usize);
    }
    // The fields of the `ds64` chunk, its table, the `fmt ` chunk, and the start of `data`.
    assert_eq!(lens, [0, 20, 48, 60, 68, 84, 92]);
}

#[test]
fn instrument_after_the_samples() {
    let mut sampler = [0; 36];
    sampler[12] = 60;
    let format = format_chunk(1, 1, 2, 16);
    let mut sizes = size_chunk(0, 4, &[(b"smpl", 36)]);
    let mut file = Vec::new();
    // The second time, the size of the file is known.
    for _ in 0..2 {
        file = file_with(
            b"RF64",
            IN_SIZE_CHUNK,
            &[
                (b"ds64", 40, &sizes),
                (b"fmt ", 16, &format),
                (b"data", IN_SIZE_CHUNK, &[0; 4]),
                (b"smpl", IN_SIZE_CHUNK, &sampler),
            ],
        );
        sizes = size_chunk(file.len() as u64 - 8, 4, &[(b"smpl", 36)]);
    }
    let instrument = Instrument::parse(&file).unwrap().unwrap();
    assert_eq!(instrument.base_note, Some(60));
    assert_eq!(instrument.faults, []);
}
