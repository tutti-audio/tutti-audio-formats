//! Reading headers other programs write, and refusing what is not one.

use tutti_buffers::{ChannelMap, I24, SampleFormat};
use tutti_units::Frame;
use tutti_wav::{DecodeError, Header, HeaderError, decode, encode};

use crate::{audio, spec};

/// A file of the given chunks, each padded to an even length.
fn riff(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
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

/// A plain `fmt ` body at 48 kHz.
fn fmt(tag: u16, channels: u16, frame_bytes: u16, bits: u16) -> Vec<u8> {
    let rate = 48_000u32;
    let mut body = tag.to_le_bytes().to_vec();
    body.extend_from_slice(&channels.to_le_bytes());
    body.extend_from_slice(&rate.to_le_bytes());
    body.extend_from_slice(&(rate * u32::from(frame_bytes)).to_le_bytes());
    body.extend_from_slice(&frame_bytes.to_le_bytes());
    body.extend_from_slice(&bits.to_le_bytes());
    body
}

fn refusal(file: &[u8]) -> HeaderError {
    Header::parse(file).unwrap_err()
}

#[test]
fn chunks_around_the_samples_are_passed_over() {
    let file = riff(&[
        (b"bext", &[7; 5]),
        (b"fmt ", &fmt(1, 1, 2, 16)),
        (b"LIST", b"INFO"),
        (b"data", &[1, 0, 2, 0]),
        (b"id3 ", &[9; 3]),
    ]);
    let read = decode(&file).unwrap();
    assert_eq!(read.into_audio_buf::<i16>().as_planes().plane(0), [1, 2]);
}

/// A 12-bit sample is stored in the high bits of two bytes.
#[test]
fn a_narrow_sample_is_read_at_the_width_of_its_bytes() {
    let file = riff(&[(b"fmt ", &fmt(1, 1, 2, 12)), (b"data", &[0xF0, 0x7F])]);
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.format(), SampleFormat::I16);
    let read = decode(&file).unwrap();
    assert_eq!(read.into_audio_buf::<i16>().as_planes().plane(0), [0x7FF0]);
}

/// Passing as many bytes as each refusal asks for reads the header, and never asks for a byte of
/// the samples.
#[test]
fn a_short_read_says_how_much_to_read() {
    let file = riff(&[
        (b"JUNK", &[0; 31]),
        (b"fmt ", &fmt(3, 2, 8, 32)),
        (b"data", &[0; 16]),
    ]);
    let samples = file.len() - 16;
    let mut len = 0;
    let header = loop {
        match Header::parse(&file[..len]) {
            Ok(header) => break header,
            Err(HeaderError::Truncated { needed }) => {
                assert!(needed > len as u64, "asks for more than it had");
                len = needed as usize;
            }
            Err(other) => panic!("{other}"),
        }
    };
    assert_eq!(len, samples);
    assert_eq!(header.frames(), Frame::new(2));
}

#[test]
fn a_file_cut_short_is_an_error_until_its_length_is_given() {
    let whole = encode(&audio::<i16>(spec(ChannelMap::STEREO), 10)).unwrap();
    // Seven frames and half of one.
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
fn what_is_not_a_wav_file_is_refused() {
    assert_eq!(refusal(b"FORM\0\0\0\0AIFF"), HeaderError::NotWave);
    assert_eq!(refusal(b"RIFF\0\0\0\0AVI "), HeaderError::NotWave);
    assert_eq!(refusal(b"RI"), HeaderError::Truncated { needed: 20 });
    assert_eq!(refusal(b"RF64\xFF\xFF\xFF\xFFWAVE"), HeaderError::NotWave);
    assert_eq!(refusal(&riff(&[(b"data", &[0; 2])])), HeaderError::NoFormat);
    assert_eq!(
        refusal(&riff(&[(b"fmt ", &[0; 14])])),
        HeaderError::ShortFormat(14)
    );
}

#[test]
fn a_format_that_does_not_add_up_is_refused() {
    let with = |fmt: Vec<u8>| refusal(&riff(&[(b"fmt ", &fmt), (b"data", &[0; 8])]));
    // A-law, 64-bit integers, 16-bit floats and no bits at all.
    for (tag, bits) in [(6, 8), (1, 64), (3, 16), (1, 0)] {
        assert_eq!(
            with(fmt(tag, 1, bits / 8, bits)),
            HeaderError::Unsupported { tag, bits }
        );
    }
    assert_eq!(with(fmt(1, 0, 0, 16)), HeaderError::NoChannels);
    assert_eq!(
        with(fmt(1, 2, 2, 16)),
        HeaderError::FrameBytes {
            expected: 4,
            found: 2
        }
    );
    // More bytes than the field holds: 65535 channels of 32 bits.
    assert_eq!(
        with(fmt(1, u16::MAX, 0xFFFC, 32)),
        HeaderError::FrameBytes {
            expected: 262_140,
            found: 0xFFFC
        }
    );
    let mut no_rate = fmt(1, 1, 2, 16);
    no_rate[4..8].fill(0);
    assert_eq!(with(no_rate), HeaderError::NoSampleRate);
    // An extensible tag with no extension.
    assert_eq!(with(fmt(0xFFFE, 1, 2, 16)), HeaderError::ShortFormat(16));
}

#[test]
fn samples_are_read_only_as_what_they_are() {
    let file = encode(&audio::<i16>(spec(ChannelMap::MONO), 2)).unwrap();
    let header = Header::parse(&file).unwrap();
    assert_eq!(
        header.decoder::<f32>().err(),
        Some(DecodeError::Format {
            expected: SampleFormat::F32,
            found: SampleFormat::I16
        })
    );
}

/// The rules `WAVEFORMATEXTENSIBLE` adds: an extension of 22 bytes or more, a container of whole
/// bytes, and no more valid bits than it holds. Fewer are only information.
#[test]
fn an_extensible_format_is_held_to_its_rules() {
    let with = |at: usize, value: u16| {
        let mut file = encode(&audio::<I24>(spec(ChannelMap::STEREO), 1)).unwrap();
        file[at..at + 2].copy_from_slice(&value.to_le_bytes());
        Header::parse(&file).map(|header| header.format())
    };
    assert_eq!(with(36, 21), Err(HeaderError::ShortExtension(21)));
    assert_eq!(
        with(38, 25),
        Err(HeaderError::ValidBits {
            valid: 25,
            container: 24
        })
    );
    assert_eq!(with(38, 20), Ok(SampleFormat::I24));

    let mut file = encode(&audio::<I24>(spec(ChannelMap::STEREO), 1)).unwrap();
    file[34..36].copy_from_slice(&20u16.to_le_bytes());
    file[38..40].copy_from_slice(&20u16.to_le_bytes());
    assert_eq!(
        Header::parse(&file),
        Err(HeaderError::Unsupported { tag: 1, bits: 20 })
    );
}
