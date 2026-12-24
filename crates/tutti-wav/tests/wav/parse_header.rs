//! Tests for parsing valid and invalid headers.

use tutti_buffers::{ChannelMap, I24, SampleFormat};
use tutti_units::Frame;
use tutti_wav::{DecodeError, Header, HeaderError, decode, encode};

use crate::{spec, test_audio};

/// Creates a WAV file from chunk identifiers and contents.
pub(crate) fn wav_file(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut file = b"RIFF\0\0\0\0WAVE".to_vec();
    for (id, body) in chunks {
        file.extend_from_slice(*id);
        file.extend_from_slice(&(body.len() as u32).to_le_bytes());
        file.extend_from_slice(body);
        file.resize(file.len().next_multiple_of(2), 0);
    }
    let size = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&size.to_le_bytes());
    file
}

/// Creates the contents of a plain `fmt ` chunk with a sample rate of 48 kHz.
pub(crate) fn format_chunk(tag: u16, channels: u16, frame_bytes: u16, bits: u16) -> Vec<u8> {
    let rate = 48_000u32;
    let mut body = tag.to_le_bytes().to_vec();
    body.extend_from_slice(&channels.to_le_bytes());
    body.extend_from_slice(&rate.to_le_bytes());
    body.extend_from_slice(&(rate * u32::from(frame_bytes)).to_le_bytes());
    body.extend_from_slice(&frame_bytes.to_le_bytes());
    body.extend_from_slice(&bits.to_le_bytes());
    body
}

fn parse_error(file: &[u8]) -> HeaderError {
    Header::parse(file).unwrap_err()
}

#[test]
fn unknown_chunks_are_skipped() {
    let file = wav_file(&[
        (b"bext", &[7; 5]),
        (b"fmt ", &format_chunk(1, 1, 2, 16)),
        (b"LIST", b"INFO"),
        (b"data", &[1, 0, 2, 0]),
        (b"id3 ", &[9; 3]),
    ]);
    let read = decode(&file).unwrap();
    assert_eq!(read.into_audio_buf::<i16>().as_planes().plane(0), [1, 2]);
}

/// 12-bit samples are stored in the most significant bits of two bytes.
#[test]
fn twelve_bit_samples() {
    let file = wav_file(&[
        (b"fmt ", &format_chunk(1, 1, 2, 12)),
        (b"data", &[0xF0, 0x7F]),
    ]);
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.sample_format(), SampleFormat::I16);
    let read = decode(&file).unwrap();
    assert_eq!(read.into_audio_buf::<i16>().as_planes().plane(0), [0x7FF0]);
}

/// Supplying the requested number of bytes each time parses the header without reading any samples.
#[test]
fn truncated_header_reports_needed_bytes() {
    let file = wav_file(&[
        (b"JUNK", &[0; 31]),
        (b"fmt ", &format_chunk(3, 2, 8, 32)),
        (b"data", &[0; 16]),
    ]);
    let samples = file.len() - 16;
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
    assert_eq!(len, samples);
    assert_eq!(header.frames(), Frame::new(2));
}

#[test]
fn incomplete_file() {
    let whole = encode(&test_audio::<i16>(spec(ChannelMap::STEREO), 10)).unwrap();
    // Keep seven and a half frames.
    let cut = &whole[..44 + 7 * 4 + 2];
    let truncated = HeaderError::Truncated {
        needed: whole.len() as u64,
    };
    assert_eq!(decode(cut), Err(DecodeError::Header(truncated)));

    let header = Header::parse(cut).unwrap();
    assert_eq!(header.frames(), Frame::new(10));
    let held = header.with_file_len(cut.len() as u64);
    assert_eq!(held.frames(), Frame::new(7));
    assert_eq!(
        header.with_file_len(1 << 40),
        header,
        "never more than stated"
    );
}

#[test]
fn not_a_wav_file() {
    assert_eq!(parse_error(b"FORM\0\0\0\0AIFF"), HeaderError::NotWav);
    assert_eq!(parse_error(b"RIFF\0\0\0\0AVI "), HeaderError::NotWav);
    assert_eq!(parse_error(b"RI"), HeaderError::Truncated { needed: 20 });
    assert_eq!(
        parse_error(b"RIFX\xFF\xFF\xFF\xFFWAVE"),
        HeaderError::NotWav
    );
    assert_eq!(
        parse_error(&wav_file(&[(b"data", &[0; 2])])),
        HeaderError::MissingFormatChunk
    );
    assert_eq!(
        parse_error(&wav_file(&[(b"fmt ", &[0; 14])])),
        HeaderError::FormatChunkTooShort(14)
    );
}

#[test]
fn invalid_format_chunk() {
    let with = |fmt: Vec<u8>| parse_error(&wav_file(&[(b"fmt ", &fmt), (b"data", &[0; 8])]));
    // MP3, 64-bit integers, 16-bit floats, and zero bits per sample.
    for (format_tag, bits_per_sample) in [(0x55, 8), (1, 64), (3, 16), (1, 0)] {
        assert_eq!(
            with(format_chunk(
                format_tag,
                1,
                bits_per_sample / 8,
                bits_per_sample
            )),
            HeaderError::UnsupportedFormat {
                format_tag,
                bits_per_sample
            }
        );
    }
    assert_eq!(with(format_chunk(1, 0, 0, 16)), HeaderError::NoChannels);
    assert_eq!(
        with(format_chunk(1, 2, 2, 16)),
        HeaderError::FrameSizeMismatch {
            expected: 4,
            found: 2
        }
    );
    // The correct frame size does not fit in the field.
    assert_eq!(
        with(format_chunk(1, u16::MAX, 0xFFFC, 32)),
        HeaderError::FrameSizeMismatch {
            expected: 262_140,
            found: 0xFFFC
        }
    );
    let mut no_rate = format_chunk(1, 1, 2, 16);
    no_rate[4..8].fill(0);
    assert_eq!(with(no_rate), HeaderError::ZeroSampleRate);
    // The extensible fields are missing.
    assert_eq!(
        with(format_chunk(0xFFFE, 1, 2, 16)),
        HeaderError::FormatChunkTooShort(16)
    );
}

#[test]
fn sample_format_mismatch() {
    let file = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 2)).unwrap();
    let header = Header::parse(&file).unwrap();
    assert_eq!(
        header.decoder::<f32>().err(),
        Some(DecodeError::SampleFormatMismatch {
            expected: SampleFormat::F32,
            found: SampleFormat::I16
        })
    );
}

#[test]
fn invalid_extensible_format() {
    let with = |at: usize, value: u16| {
        let mut file = encode(&test_audio::<I24>(spec(ChannelMap::STEREO), 1)).unwrap();
        file[at..at + 2].copy_from_slice(&value.to_le_bytes());
        Header::parse(&file).map(|header| header.sample_format())
    };
    assert_eq!(with(36, 21), Err(HeaderError::ExtensionTooShort(21)));
    assert_eq!(
        with(38, 25),
        Err(HeaderError::TooManyValidBits {
            valid_bits: 25,
            bits_per_sample: 24
        })
    );
    assert_eq!(with(38, 20), Ok(SampleFormat::I24));

    let mut file = encode(&test_audio::<I24>(spec(ChannelMap::STEREO), 1)).unwrap();
    file[34..36].copy_from_slice(&20u16.to_le_bytes());
    file[38..40].copy_from_slice(&20u16.to_le_bytes());
    assert_eq!(
        Header::parse(&file),
        Err(HeaderError::UnsupportedFormat {
            format_tag: 1,
            bits_per_sample: 20
        })
    );
}
