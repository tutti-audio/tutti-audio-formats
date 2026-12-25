//! Tests for parsing valid and invalid headers.

use tutti_aiff::{DecodeError, Header, HeaderError, decode, encode};
use tutti_buffers::{ChannelCount, ChannelMap, SampleFormat};
use tutti_units::{Frame, SampleRate};

use crate::{spec, test_audio};

/// Creates an AIFF file from chunk identifiers and contents.
pub(crate) fn aiff_file(form_type: &[u8; 4], chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut file = b"FORM\0\0\0\0".to_vec();
    file.extend_from_slice(form_type);
    for (id, contents) in chunks {
        file.extend_from_slice(*id);
        file.extend_from_slice(&(contents.len() as u32).to_be_bytes());
        file.extend_from_slice(contents);
        file.resize(file.len().next_multiple_of(2), 0);
    }
    let size = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&size.to_be_bytes());
    file
}

/// Creates the contents of an AIFF `COMM` chunk with a sample rate of 48 kHz.
pub(crate) fn common_chunk(channel_count: u16, frames: u32, bits_per_sample: u16) -> Vec<u8> {
    let mut contents = channel_count.to_be_bytes().to_vec();
    contents.extend_from_slice(&frames.to_be_bytes());
    contents.extend_from_slice(&bits_per_sample.to_be_bytes());
    contents.extend_from_slice(&[0x40, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 0]);
    contents
}

/// Creates the contents of an AIFF-C `COMM` chunk.
pub(crate) fn compressed_common_chunk(
    frames: u32,
    bits_per_sample: u16,
    compression: &[u8; 4],
) -> Vec<u8> {
    let mut contents = common_chunk(1, frames, bits_per_sample);
    contents.extend_from_slice(compression);
    contents.extend_from_slice(&[0, 0]); // An empty compression name.
    contents
}

fn first_channel(file: &[u8]) -> Vec<i16> {
    let audio = decode(file).unwrap();
    assert_eq!(audio.format(), SampleFormat::I16);
    audio.into_audio_buf::<i16>().as_planes().plane(0).to_vec()
}

/// The chunks can be in any order, and the samples can start at an offset.
#[test]
fn chunk_order_and_offset() {
    let common = common_chunk(1, 2, 16);
    let sound_data = [&[0, 0, 0, 4, 0, 0, 0, 0][..], &[9, 9, 9, 9, 0, 1, 0, 2, 9]].concat();
    let common_first = aiff_file(
        b"AIFF",
        &[
            (b"NAME", b"odd"),
            (b"COMM", &common),
            (b"SSND", &sound_data),
        ],
    );
    let common_last = aiff_file(
        b"AIFF",
        &[
            (b"SSND", &sound_data),
            (b"ANNO", b"text"),
            (b"COMM", &common),
        ],
    );
    assert_eq!(first_channel(&common_first), [1, 2]);
    assert_eq!(first_channel(&common_last), [1, 2]);
}

/// 12-bit samples are stored in the most significant bits of two bytes. This is the example in
/// the specification.
#[test]
fn twelve_bit_samples() {
    let sound_data = [0, 0, 0, 0, 0, 0, 0, 0, 0b1010_0001, 0b0111_0000];
    let file = aiff_file(
        b"AIFF",
        &[(b"COMM", &common_chunk(1, 1, 12)), (b"SSND", &sound_data)],
    );
    assert_eq!(first_channel(&file), [0xA170_u16 as i16]);
}

#[test]
fn compression_types() {
    let file = |compression, bits_per_sample, sample: &[u8]| {
        let sound_data = [&[0; 8][..], sample].concat();
        aiff_file(
            b"AIFC",
            &[
                (b"FVER", &[0xA2, 0x80, 0x51, 0x40]),
                (
                    b"COMM",
                    &compressed_common_chunk(1, bits_per_sample, compression),
                ),
                (b"SSND", &sound_data),
            ],
        )
    };
    assert_eq!(first_channel(&file(b"NONE", 16, &[1, 2])), [0x0102]);
    assert_eq!(first_channel(&file(b"sowt", 16, &[1, 2])), [0x0201]);
    for (compression, format) in [
        (b"fl32", SampleFormat::F32),
        (b"FL32", SampleFormat::F32),
        (b"fl64", SampleFormat::F64),
    ] {
        let header = Header::parse(&file(compression, 32, &[0; 8])).unwrap();
        assert_eq!(header.sample_format(), format);
    }
    assert_eq!(
        Header::parse(&file(b"MAC3", 16, &[0; 2])),
        Err(HeaderError::UnsupportedCompression(*b"MAC3"))
    );
}

/// Supplying the requested number of bytes each time parses the header without reading any samples.
#[test]
fn truncated_header_reports_needed_bytes() {
    let file = encode(&test_audio::<f32>(spec(crate::discrete(2)), 2)).unwrap();
    let data_start = file.len() - 16;
    let mut len = 0;
    let header = loop {
        match Header::parse(&file[..len]) {
            Ok(header) => break header,
            Err(HeaderError::Truncated { needed }) => {
                assert!(needed > len as u64, "more bytes are requested");
                len = needed as usize;
            }
            Err(other) => panic!("{other}"),
        }
    };
    assert!(len <= data_start);
    assert_eq!(header.frames(), Frame::new(2));
}

#[test]
fn incomplete_file() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 10)).unwrap();
    // Keep seven and a half frames.
    let incomplete = &file[..54 + 7 * 4 + 2];
    let truncated = HeaderError::Truncated {
        needed: file.len() as u64,
    };
    assert_eq!(decode(incomplete), Err(DecodeError::Header(truncated)));
    let header = Header::parse(incomplete).unwrap();
    assert_eq!(header.frames(), Frame::new(10));
    let limited = header.with_file_len(incomplete.len() as u64);
    assert_eq!(limited.frames(), Frame::new(7));
}

/// The `SSND` chunk is only required if there are samples.
#[test]
fn missing_chunks() {
    let parse = |chunks: &[(&[u8; 4], &[u8])]| Header::parse(&aiff_file(b"AIFF", chunks));
    let empty = parse(&[(b"COMM", &common_chunk(1, 0, 16))]).unwrap();
    assert_eq!(empty.frames(), Frame::ZERO);
    assert_eq!(
        parse(&[(b"COMM", &common_chunk(1, 1, 16))]),
        Err(HeaderError::MissingSoundDataChunk)
    );
    assert_eq!(
        parse(&[(b"SSND", &[0; 8])]),
        Err(HeaderError::MissingCommonChunk)
    );
    assert_eq!(
        parse(&[(b"COMM", &common_chunk(1, 2, 16)), (b"SSND", &[0; 11])]),
        Err(HeaderError::SoundDataChunkTooShort {
            expected: 4,
            found: 3
        })
    );
}

#[test]
fn invalid_common_chunk() {
    let parse = |common: &[u8]| {
        Header::parse(&aiff_file(
            b"AIFF",
            &[(b"COMM", common), (b"SSND", &[0; 8])],
        ))
    };
    assert_eq!(parse(&[0; 16]), Err(HeaderError::CommonChunkTooShort(16)));
    for channel_count in [0, 0x8000] {
        assert_eq!(
            parse(&common_chunk(channel_count, 0, 16)),
            Err(HeaderError::InvalidChannelCount(ChannelCount::from(
                channel_count
            )))
        );
    }
    for bits_per_sample in [0, 33] {
        assert_eq!(
            parse(&common_chunk(1, 0, bits_per_sample)),
            Err(HeaderError::InvalidBitsPerSample(bits_per_sample))
        );
    }
    // Zero, a negative number, infinity, and a number that is too large for an `f64`.
    for rate in [[0, 0], [0xC0, 0x0E], [0x7F, 0xFF], [0x60, 0x00]] {
        let mut common = common_chunk(1, 0, 16);
        common[8..10].copy_from_slice(&rate);
        assert_eq!(parse(&common), Err(HeaderError::InvalidSampleRate));
    }
}

#[test]
fn not_an_aiff_file() {
    for bytes in [&b"RIFF\0\0\0\0WAVE"[..], b"FORM\0\0\0\08SVX", b"FX"] {
        assert_eq!(Header::parse(bytes), Err(HeaderError::NotAiff));
    }
}

#[test]
fn sample_rate_is_exact() {
    for rate in [
        8_000.0,
        44_100.0,
        48_000.0 * 1000.0 / 1001.0,
        0.1,
        1e9,
        f64::MIN_POSITIVE,
        f64::MAX,
    ] {
        let mut spec = spec(ChannelMap::MONO);
        spec.sample_rate = SampleRate::new(rate).unwrap();
        let file = encode(&test_audio::<i16>(spec, 1)).unwrap();
        assert_eq!(Header::parse(&file).unwrap().spec(), spec);
    }
}
