//! Tests of compressed files.
//!
//! The samples of the files in `tests/data`, which FFmpeg encoded, are compared with those of FFmpeg
//! by the program `compare` in `benchmarks`.

use tutti_buffers::{ChannelCount, InterleavedMut, SampleFormat};
use tutti_units::{Frame, Samples};
use tutti_wav::{Compression, DecodeError, Decoder, Header, HeaderError, Markers, decode};

use crate::parse_header::{format_chunk, wav_file};

const A_LAW: &[u8] = include_bytes!("../data/a_law.wav");
const MU_LAW: &[u8] = include_bytes!("../data/mu_law.wav");
const MICROSOFT_ADPCM: &[u8] = include_bytes!("../data/microsoft_adpcm.wav");
const IMA_ADPCM: &[u8] = include_bytes!("../data/ima_adpcm.wav");

const PREDICTORS: [[i16; 2]; 7] = [
    [256, 0],
    [512, -256],
    [0, 0],
    [192, 64],
    [240, 0],
    [460, -208],
    [392, -232],
];

/// Returns the interleaved samples of a file.
fn decode_samples(file: &[u8]) -> Vec<i16> {
    let audio = decode(file).unwrap().into_audio_buf::<i16>();
    let mut samples = vec![0; audio.frames().get() * audio.channels().count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    samples
}

/// Returns a `fmt ` chunk with the fields that both ADPCM formats have.
fn adpcm_format_chunk(
    tag: u16,
    channels: u16,
    bits: u16,
    bytes_per_block: u16,
    frames_per_block: u16,
) -> Vec<u8> {
    let mut body = format_chunk(tag, channels, bytes_per_block, bits);
    let extension_len: u16 = if tag == 2 { 32 } else { 2 };
    body.extend(extension_len.to_le_bytes());
    body.extend(frames_per_block.to_le_bytes());
    if tag == 2 {
        body.extend(7u16.to_le_bytes());
        body.extend(
            PREDICTORS
                .as_flattened()
                .iter()
                .flat_map(|f| f.to_le_bytes()),
        );
    }
    body
}

/// Returns a file with one of the ADPCM formats, and with a `fact` chunk if `stated_frames` is given.
fn adpcm_file(format: &[u8], stated_frames: Option<u32>, data: &[u8]) -> Vec<u8> {
    let fact = stated_frames.map(u32::to_le_bytes);
    let mut chunks = vec![(b"fmt ", format)];
    chunks.extend(fact.iter().map(|fact| (b"fact", &fact[..])));
    chunks.push((b"data", data));
    wav_file(&chunks)
}

/// Decodes a file with one byte for each code, in ascending order.
fn decode_all_codes(tag: u16) -> Vec<i16> {
    let codes: Vec<u8> = (0..=255).collect();
    decode_samples(&wav_file(&[
        (b"fmt ", &format_chunk(tag, 1, 1, 8)),
        (b"data", &codes),
    ]))
}

/// Table 1a of G.711: the character signals before the inversion of the even bits, and the values at
/// the decoder output, which have 13 bits. The values between them are evenly spaced.
#[test]
fn a_law_table() {
    let samples = decode_all_codes(6);
    let decode = |signal: u8| samples[usize::from(signal ^ 0b0101_0101)];
    for (first, value, interval) in [
        (0b1000_0000, 1, 2),
        (0b1010_0000, 66, 4),
        (0b1011_0000, 132, 8),
        (0b1100_0000, 264, 16),
        (0b1101_0000, 528, 32),
        (0b1110_0000, 1056, 64),
        (0b1111_0000, 2112, 128),
    ] {
        let count = if first == 0b1000_0000 { 32 } else { 16 };
        for index in 0..count {
            let expected = (value + interval * i16::from(index)) * 8;
            assert_eq!(decode(first + index), expected);
            // Table 1b is the same without the first bit.
            assert_eq!(decode(first + index - 0b1000_0000), -expected);
        }
    }
    assert_eq!(decode(0b1111_1111), 4032 * 8);
}

/// Table 2a of G.711, with values of 14 bits.
#[test]
fn mu_law_table() {
    let samples = decode_all_codes(7);
    for (first, value, interval) in [
        (0b1111_1111, 0, 2),
        (0b1110_1111, 33, 4),
        (0b1101_1111, 99, 8),
        (0b1100_1111, 231, 16),
        (0b1011_1111, 495, 32),
        (0b1010_1111, 1023, 64),
        (0b1001_1111, 2079, 128),
        (0b1000_1111, 4191, 256),
    ] {
        for index in 0..16u8 {
            let expected = (value + interval * i16::from(index)) * 4;
            assert_eq!(samples[usize::from(first - index)], expected);
            assert_eq!(samples[usize::from(first - index - 0b1000_0000)], -expected);
        }
    }
    assert_eq!(samples[0b1000_0000], 8031 * 4);
}

#[test]
fn headers() {
    for (file, compression, channel_count, frames, frames_per_block) in [
        (A_LAW, Compression::ALaw, 1, 2400, 1),
        (MU_LAW, Compression::MuLaw, 1, 2400, 1),
        (
            MICROSOFT_ADPCM,
            Compression::MicrosoftAdpcm,
            2,
            8 * 244,
            244,
        ),
        (IMA_ADPCM, Compression::ImaAdpcm, 2, 8 * 249, 249),
    ] {
        let header = Header::parse(file).unwrap();
        assert_eq!(header.compression(), Some(compression));
        assert_eq!(header.sample_format(), SampleFormat::I16);
        assert_eq!(header.spec().channels.channels().count(), channel_count);
        assert_eq!(header.frames(), Frame::new(frames));
        assert_eq!(header.frames_per_block(), Samples::new(frames_per_block));
        assert_eq!(decode_samples(file).len(), frames as usize * channel_count);
    }
    let file = wav_file(&[(b"fmt ", &format_chunk(1, 1, 2, 16)), (b"data", &[0; 4])]);
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.compression(), None);
    assert_eq!(header.frames_per_block(), Samples::new(1));
}

/// The samples are computed by hand from the algorithm in the specification.
#[test]
fn microsoft_adpcm_block() {
    let format = adpcm_format_chunk(2, 1, 4, 11, 10);
    // The predictor (2, -1), the step 100, and the second and the first sample.
    let mut data = vec![1, 100, 0, 30, 0, 10, 0];
    data.extend([0x1F, 0x70, 0x80, 0x00]);
    let expected = [
        10, 30,   // 2 * 30 - 10 + 1 * 100. The step is then 230 / 256 * 100 = 89.
        150,  // 2 * 150 - 30 - 1 * 89, and a step of 79.
        181,  // 2 * 181 - 150 + 7 * 79, and a step of 614 / 256 * 79 = 189.
        765,  // 2 * 765 - 181, and a step of 169.
        1349, // 2 * 1349 - 765 - 8 * 169, and a step of 507.
        581,  // 2 * 581 - 1349, and a step of 455.
        -187, -955, -1723,
    ];
    assert_eq!(
        decode_samples(&adpcm_file(&format, Some(10), &data)),
        expected
    );
}

/// The prediction is rounded towards zero, the step is at least 16, and samples are limited.
#[test]
fn microsoft_adpcm_limits() {
    let format = adpcm_format_chunk(2, 1, 4, 8, 4);
    let block = |predictor: u8, step: i16, previous: i16, first: i16, codes: u8| {
        let mut data = vec![predictor];
        data.extend([step, previous, first].map(i16::to_le_bytes).as_flattened());
        data.push(codes);
        decode_samples(&adpcm_file(&format, None, &data))[2..].to_vec()
    };
    // 240 / 256 * -3 = -2.8. The step 1 becomes 16.
    assert_eq!(block(4, 1, -3, 0, 0x01), [-2, -1 + 16]);
    assert_eq!(block(0, i16::MAX, 100, 0, 0x78), [i16::MAX, i16::MIN]);
}

/// The change of the step after each code. Predictor 2 is always zero, so that the second code, which
/// is 1, returns the step.
#[test]
fn microsoft_adpcm_steps() {
    let format = adpcm_format_chunk(2, 1, 4, 8, 4);
    let steps = (0..16).map(|code| {
        let data = [2, 0, 1, 0, 0, 0, 0, code << 4 | 1];
        decode_samples(&adpcm_file(&format, None, &data))[3]
    });
    assert!(steps.eq([
        230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230
    ]));
}

/// The index of the step stays in the table.
#[test]
fn ima_adpcm_limits() {
    let format = adpcm_format_chunk(0x11, 1, 4, 8, 9);
    let samples = |index, codes| {
        let data = [0, 0, index, 0, codes, 0, 0, 0];
        decode_samples(&adpcm_file(&format, None, &data))[1..3].to_vec()
    };
    // The last step is 32767. The code 4 adds one of it and an eighth, and 8 subtracts the eighth.
    assert_eq!(samples(88, 0x84), [i16::MAX, i16::MAX - 4095]);
    // The first step is 7, and the code 1 adds a fourth of it.
    assert_eq!(samples(0, 0x11), [1, 2]);
}

/// The samples are computed by hand from the algorithm in the specification.
#[test]
fn ima_adpcm_block() {
    let format = adpcm_format_chunk(0x11, 1, 4, 8, 9);
    // The first sample is 100, and the step at index 3 is 10. The low half of a byte is first.
    let data = [100, 0, 3, 0, 0xF7, 0x08, 0x00, 0x00];
    let expected = [
        100, // The difference is 10 + 5 + 2 + 1, and the index 3 + 8 = 11, for a step of 21.
        118, // -(21 + 10 + 5 + 2), and the index 19, for a step of 45.
        80,  // -(45 >> 3), and the index 18, for a step of 41.
        75,  // 41 >> 3, and so on with steps of 37, 34, 31 and 28.
        80, 84, 88, 91, 94,
    ];
    assert_eq!(decode_samples(&adpcm_file(&format, None, &data)), expected);
}

/// Eight codes of 3 bits have 3 bytes, with the lowest bits first, and 32 of them have 3 words. The
/// words of the two channels alternate.
#[test]
fn ima_adpcm_with_three_bits() {
    let format = adpcm_format_chunk(0x11, 2, 3, 32, 33);
    let codes: Vec<u32> = (0..32).map(|index| index * 5 % 8).collect();
    let mut words = [0u32; 3];
    for (index, code) in codes.iter().enumerate() {
        for bit in 0..3 {
            words[(index * 3 + bit) / 32] |= (code >> bit & 1) << ((index * 3 + bit) % 32);
        }
    }
    let mut data = vec![0, 0, 40, 0, 0xE8, 0x03, 40, 0];
    for word in words {
        data.extend(word.to_le_bytes());
        data.extend([0; 4]);
    }
    let samples = decode_samples(&adpcm_file(&format, None, &data));
    assert_eq!(samples.len(), 66);

    // The steps from index 36.
    const STEPS: [i32; 13] = [
        230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724,
    ];
    let mut index = 40 - 36;
    let mut sample = 0;
    let mut expected = vec![0];
    for code in codes {
        let step = STEPS[index];
        let magnitude = match code & 3 {
            0 => step >> 2,
            1 => (step >> 1) + (step >> 2),
            2 => step + (step >> 2),
            _ => step + (step >> 1) + (step >> 2),
        };
        sample += if code < 4 { magnitude } else { -magnitude };
        index = match code & 3 {
            0 | 1 => index - 1,
            2 => index + 1,
            _ => index + 2,
        };
        expected.push(sample as i16);
    }
    let left: Vec<i16> = samples.iter().copied().step_by(2).collect();
    assert_eq!(left, expected);
    // Each code 0 adds a fourth of the step, which becomes smaller.
    assert_eq!(samples[1], 1000);
    assert_eq!(samples[3], 1000 + (337 >> 2));
    assert_eq!(samples[5], 1000 + (337 >> 2) + (307 >> 2));
}

/// Decodes a range of frames from the bytes that the decoder needs.
fn decode_range(decoder: &Decoder<i16>, file: &[u8], start: u64, end: u64) -> Vec<i16> {
    let channel_count = decoder.header().spec().channels.channels();
    let bytes = decoder.byte_range(Frame::new(start)..Frame::new(end));
    let mut samples = vec![0; (end - start) as usize * channel_count.count()];
    let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
    let bytes = &file[bytes.start as usize..bytes.end as usize];
    decoder.decode(Frame::new(start), bytes, block).unwrap();
    samples
}

#[test]
fn frame_ranges() {
    for file in [A_LAW, MU_LAW, MICROSOFT_ADPCM, IMA_ADPCM] {
        let whole = decode_samples(file);
        let header = Header::parse(file).unwrap();
        let channel_count = header.spec().channels.channels().count();
        let decoder = header.decoder::<i16>().unwrap();
        let block = header.frames_per_block().get() as u64;
        let frames = header.frames().get();
        for (start, end) in [
            (0, frames),
            (0, 1),
            (1, 2),
            (block - 1, block + 1),
            (block, 2 * block),
            (block + 5, 3 * block + 7),
            (frames - 1, frames),
            (9, 9),
        ] {
            let expected = &whole[start as usize * channel_count..end as usize * channel_count];
            assert_eq!(
                decode_range(&decoder, file, start, end),
                expected,
                "{:?}, {start}..{end}",
                header.compression()
            );
        }
    }
    let decoder = Header::parse(IMA_ADPCM).unwrap().decoder::<i16>().unwrap();
    let range = |start, end| decoder.byte_range(Frame::new(start)..Frame::new(end));
    let data_start = (IMA_ADPCM.len() - 8 * 256) as u64;
    assert_eq!(range(248, 250), data_start..data_start + 512);
    assert_eq!(range(249, 250), data_start + 256..data_start + 512);
    assert!(range(250, 250).is_empty());
    assert!(range(8 * 249, 9000).is_empty());
}

/// The last block is filled up, or ends early.
#[test]
fn incomplete_last_block() {
    let format = adpcm_format_chunk(0x11, 1, 4, 12, 17);
    let mut data = [0; 24];
    data[0] = 1;
    data[12] = 2;
    let frames = |stated_frames, len: usize| {
        let file = adpcm_file(&format, stated_frames, &data[..len]);
        let frames = Header::parse(&file).unwrap().frames();
        assert_eq!(decode_samples(&file).len() as u64, frames.get());
        frames.get()
    };
    assert_eq!(frames(None, 24), 34);
    assert_eq!(frames(Some(20), 24), 20);
    // More than the blocks have, and the value of programs that do not know the length.
    assert_eq!(frames(Some(35), 24), 34);
    assert_eq!(frames(Some(0), 24), 34);
    assert_eq!(frames(None, 20), 17 + 9);
    assert_eq!(frames(None, 19), 17 + 1);
    assert_eq!(frames(None, 15), 17);

    // A block has fewer frames than fit in it, and all of them are in the data.
    let format = adpcm_format_chunk(0x11, 1, 4, 1000, 9);
    let file = adpcm_file(&format, None, &data);
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    assert_eq!(decoder.header().frames(), Frame::new(9));
    let end = file.len() as u64;
    let range = decoder.byte_range(Frame::new(9)..Frame::new(20));
    assert_eq!(range, end..end);
    assert_eq!(decode_range(&decoder, &file, 9, 9), []);
    assert_eq!(decode_range(&decoder, &file, 8, 9).len(), 1);

    // Blocks with one frame, of which the last one ends early.
    let format = adpcm_format_chunk(0x11, 1, 4, 12, 1);
    let file = adpcm_file(&format, None, &data[..17]);
    assert_eq!(decode_samples(&file), [1, 2]);
    #[cfg(feature = "std")]
    {
        let mut reader = tutti_wav::Reader::new(std::io::Cursor::new(&file)).unwrap();
        let mut samples = [0i16; 3];
        let block = InterleavedMut::new(&mut samples, ChannelCount::MONO).unwrap();
        assert_eq!(reader.decode(block).unwrap(), Samples::new(2));
        assert_eq!(samples, [1, 2, 0]);
    }

    let format = adpcm_format_chunk(2, 2, 4, 16, 4);
    let file = |len| adpcm_file(&format, None, &vec![0; len]);
    let frames = |len| Header::parse(&file(len)).unwrap().frames().get();
    assert_eq!([13, 14, 15, 16, 30, 31].map(frames), [0, 2, 3, 4, 6, 7]);
}

#[test]
fn damaged_blocks() {
    for (mut file, state, first_invalid, frames_per_block) in [
        (MICROSOFT_ADPCM.to_vec(), 1, 7, 244),
        (IMA_ADPCM.to_vec(), 6, 89, 249),
    ] {
        let header = Header::parse(&file).unwrap();
        let data_start = file.len() - 8 * 256;
        file[data_start + 256 + state] = first_invalid;
        let position = Frame::new(frames_per_block);
        assert_eq!(
            decode(&file).unwrap_err(),
            DecodeError::InvalidBlock { position }
        );
        let decoder = header.decoder::<i16>().unwrap();
        let mut samples = [7i16; 4];
        let block = InterleavedMut::new(&mut samples, ChannelCount::STEREO).unwrap();
        let error = decoder.decode(
            Frame::new(frames_per_block - 1),
            &file[data_start..data_start + 512],
            block,
        );
        assert_eq!(error, Err(DecodeError::InvalidBlock { position }));
        assert_eq!(samples, [7; 4], "the block is unchanged on error");
        let error = decoder.decode(
            Frame::new(frames_per_block + 3),
            &file[data_start + 256..data_start + 512],
            InterleavedMut::new(&mut samples, ChannelCount::STEREO).unwrap(),
        );
        assert_eq!(error, Err(DecodeError::InvalidBlock { position }));
        // The other blocks can be decoded.
        decode_range(&decoder, &file, 0, frames_per_block);
        decode_range(&decoder, &file, 2 * frames_per_block, 8 * frames_per_block);
    }
}

#[test]
fn invalid_formats() {
    let error = |format: &[u8]| Header::parse(&adpcm_file(format, None, &[0; 64])).unwrap_err();
    let invalid_size = |len, frames| HeaderError::InvalidBlockSize { len, frames };
    let ima = |len, frames| error(&adpcm_format_chunk(0x11, 1, 4, len, frames));
    assert_eq!(ima(8, 10), invalid_size(8, 10));
    assert_eq!(ima(8, 0), invalid_size(8, 0));
    assert_eq!(ima(3, 1), invalid_size(3, 1));
    assert_eq!(ima(0, 0), invalid_size(0, 0));
    let microsoft = |len, frames| error(&adpcm_format_chunk(2, 1, 4, len, frames));
    assert_eq!(microsoft(8, 5), invalid_size(8, 5));
    assert_eq!(microsoft(8, 1), invalid_size(8, 1));

    assert_eq!(
        error(&adpcm_format_chunk(2, 3, 4, 256, 100)),
        HeaderError::TooManyAdpcmChannels(ChannelCount::from(3))
    );
    let mut format = adpcm_format_chunk(2, 1, 4, 8, 4);
    format[30] ^= 1;
    assert_eq!(error(&format), HeaderError::NonstandardPredictors);
    assert_eq!(error(&format[..49]), HeaderError::FormatChunkTooShort(49));
    let format = adpcm_format_chunk(0x11, 1, 4, 8, 9);
    assert_eq!(error(&format[..19]), HeaderError::FormatChunkTooShort(19));
    for (tag, bits) in [(2, 3), (0x11, 5), (0x11, 2), (6, 16), (7, 4)] {
        assert_eq!(
            error(&adpcm_format_chunk(tag, 1, bits, 8, 4)),
            HeaderError::UnsupportedFormat {
                format_tag: tag,
                bits_per_sample: bits
            }
        );
    }
    assert_eq!(
        error(&format_chunk(6, 2, 1, 8)),
        HeaderError::FrameSizeMismatch {
            expected: 2,
            found: 1
        }
    );
}

/// The number of frames in `fact` is ignored if the chunk is too short or states zero.
#[test]
fn stated_frames() {
    let frames = |fact: &[u8]| {
        let format = adpcm_format_chunk(0x11, 1, 4, 8, 9);
        let chunks: [(_, &[u8]); 3] = [(b"fmt ", &format), (b"fact", fact), (b"data", &[0; 16])];
        Header::parse(&wav_file(&chunks)).unwrap().frames().get()
    };
    assert_eq!(frames(&[11, 0, 0, 0]), 11);
    assert_eq!(frames(&[19, 0, 0, 0]), 18);
    assert_eq!(frames(&[0; 4]), 18);
    assert_eq!(frames(&[11, 0, 0]), 18);
}

/// Returns a mono RF64 file, whose sizes are in the `ds64` chunk.
fn large_file(data_size: u64, stated_frames: u64, format: &[u8]) -> Vec<u8> {
    let sizes = [u64::MAX, data_size, stated_frames].map(u64::to_le_bytes);
    let sizes = [sizes.as_flattened(), &[0; 4]].concat();
    let mut file = wav_file(&[
        (b"ds64", &sizes),
        (b"fmt ", format),
        (b"fact", &[0xFF; 4]),
        (b"data", &[]),
    ]);
    file[..4].copy_from_slice(b"RF64");
    let size = file.len() - 4;
    file[size..].copy_from_slice(&[0xFF; 4]);
    file
}

/// Compressed files have more frames than bytes.
#[test]
fn frame_counts_of_large_files() {
    let format = adpcm_format_chunk(0x11, 1, 4, 256, 505);
    let frames = |data_size, stated_frames| {
        let file = large_file(data_size, stated_frames, &format);
        Header::parse(&file).unwrap().frames().get()
    };
    assert_eq!(frames(1 << 34, 33_000_000_000), 33_000_000_000);
    assert_eq!(frames(1 << 34, 0), (1 << 26) * 505);
    assert_eq!(frames(u64::MAX, 0), u64::MAX);
    let mut file = large_file(u64::MAX, 0, &format);
    file.extend([0; 256]);
    assert!(matches!(
        decode(&file),
        Err(DecodeError::Header(HeaderError::Truncated { .. }))
    ));
}

/// The bytes must have the size of the block, also where a file cannot have frames.
#[test]
fn frames_after_the_end() {
    for file in [A_LAW, IMA_ADPCM] {
        let decoder = Header::parse(file).unwrap().decoder::<i16>().unwrap();
        let channel_count = decoder.header().spec().channels.channels();
        for start in [1 << 40, u64::MAX / 2, u64::MAX] {
            let mut samples = [7; 4];
            let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
            let result = decoder.decode(Frame::new(start), &[], block);
            assert!(matches!(
                result,
                Err(DecodeError::LengthMismatch { found: 0, .. })
            ));
        }
    }
    // The last frame of a block and the first one of the next need both blocks.
    let decoder = Header::parse(IMA_ADPCM).unwrap().decoder::<i16>().unwrap();
    let mut samples = [7; 4];
    let block = InterleavedMut::new(&mut samples, ChannelCount::STEREO).unwrap();
    let start = Frame::new(20 * 249 + 248);
    assert_eq!(decoder.decode(start, &[0; 512], block), Ok(()));
    assert_eq!(samples, [0; 4]);
}

/// A-law and µ-law can have an extensible header, but ADPCM needs fields that it does not have.
#[test]
fn extensible_headers() {
    let parse = |tag: u8, bits| {
        let mut format = format_chunk(0xFFFE, 1, 1, bits);
        format.extend([22, 0, bits as u8, 0, 4, 0, 0, 0, tag, 0]);
        format.extend(*b"\0\0\0\0\x10\0\x80\0\0\xAA\0\x38\x9B\x71");
        let file = wav_file(&[(b"fmt ", &format), (b"data", &[0; 8])]);
        Header::parse(&file).map(|header| header.compression())
    };
    assert_eq!(parse(6, 8), Ok(Some(Compression::ALaw)));
    assert_eq!(parse(7, 8), Ok(Some(Compression::MuLaw)));
    for tag in [2, 0x11] {
        let error = HeaderError::UnsupportedFormat {
            format_tag: tag.into(),
            bits_per_sample: 4,
        };
        assert_eq!(parse(tag, 4), Err(error));
    }
}

/// The offset of a cue point counts from the start of its block, except in files with PCM.
#[test]
fn markers() {
    let positions = |file: &[u8]| {
        let mut file = file.to_vec();
        file.extend(b"cue \x34\0\0\0\x02\0\0\0");
        for (id, block_start, offset) in [(1u32, 512u32, 5u32), (2, 0, 300)] {
            file.extend(
                [id, 0, u32::from_le_bytes(*b"data"), 0, block_start, offset]
                    .map(u32::to_le_bytes)
                    .as_flattened(),
            );
        }
        let markers = Markers::parse(&file).unwrap().unwrap().markers;
        markers
            .iter()
            .map(|marker| marker.position.get())
            .collect::<Vec<_>>()
    };
    assert_eq!(positions(IMA_ADPCM), [2 * 249 + 5, 300]);
    assert_eq!(positions(MICROSOFT_ADPCM), [2 * 244 + 5, 300]);
    assert_eq!(positions(A_LAW), [512 + 5, 300]);
    let pcm = wav_file(&[(b"fmt ", &format_chunk(1, 1, 2, 16)), (b"data", &[0; 2000])]);
    assert_eq!(positions(&pcm), [5, 300]);
}
