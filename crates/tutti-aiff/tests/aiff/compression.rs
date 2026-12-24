//! Tests of compressed files.

use tutti_aiff::{Compression, DecodeError, Decoder, Header, HeaderError, decode};
use tutti_buffers::{InterleavedMut, SampleFormat};
use tutti_units::{Frame, Samples};

use crate::parse_header::{aiff_file, compressed_common_chunk};

/// A stereo file with 25 packets, which FFmpeg encoded. The header has the number of packets.
pub(crate) const IMA_ADPCM: &[u8] = include_bytes!("../data/ima_adpcm.aifc");
/// The size of the packets of both channels.
pub(crate) const STEREO_PACKET_LEN: usize = 68;

/// Returns the interleaved samples of a file.
fn decode_samples(file: &[u8]) -> Vec<i16> {
    let audio = decode(file).unwrap().into_audio_buf::<i16>();
    let mut samples = vec![0; audio.frames().get() * audio.channels().count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    samples
}

/// Returns a mono file whose header states `frames`.
fn compressed_file(compression: &[u8; 4], frames: u32, data: &[u8]) -> Vec<u8> {
    let common = compressed_common_chunk(frames, 16, compression);
    let sound_data = [&[0; 8], data].concat();
    aiff_file(b"AIFC", &[(b"COMM", &common), (b"SSND", &sound_data)])
}

/// Decodes a file with one byte for each code, in ascending order.
fn decode_all_codes(compression: &[u8; 4]) -> Vec<i16> {
    let codes: Vec<u8> = (0..=255).collect();
    decode_samples(&compressed_file(compression, 256, &codes))
}

/// Table 1a of G.711: the character signals before the inversion of the even bits, and the values at
/// the decoder output, which have 13 bits. The values between them are evenly spaced.
#[test]
fn a_law_table() {
    let samples = decode_all_codes(b"alaw");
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
    let samples = decode_all_codes(b"ulaw");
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
    for (types, compression, frames_per_packet, data_len) in [
        ([b"alaw", b"ALAW"], Compression::ALaw, 1, 2),
        ([b"ulaw", b"ULAW"], Compression::MuLaw, 1, 2),
        ([b"ima4", b"ima4"], Compression::ImaAdpcm, 64, 68),
    ] {
        for compression_type in types {
            let file = compressed_file(compression_type, 2, &vec![0; data_len]);
            let header = Header::parse(&file).unwrap();
            assert_eq!(header.compression(), Some(compression));
            assert_eq!(header.sample_format(), SampleFormat::I16);
            assert_eq!(header.frames_per_packet(), Samples::new(frames_per_packet));
            assert_eq!(header.frames(), Frame::new(2 * frames_per_packet as u64));
        }
    }
    let file = compressed_file(b"NONE", 2, &[0; 4]);
    let header = Header::parse(&file).unwrap();
    assert_eq!(header.compression(), None);
    assert_eq!(header.frames_per_packet(), Samples::new(1));
}

/// The header has the number of frames according to the specification, but often that of packets.
/// For stereo, libsndfile stores half of that.
#[test]
fn frame_counts() {
    let parse = |stated, packets: usize| {
        let file = compressed_file(b"ima4", stated, &vec![0; packets * 34]);
        Header::parse(&file).map(|header| header.frames().get())
    };
    assert_eq!(parse(2, 2), Ok(128));
    assert_eq!(parse(1, 2), Ok(128));
    assert_eq!(parse(0, 2), Ok(128));
    assert_eq!(parse(64, 2), Ok(128));
    assert_eq!(parse(65, 2), Ok(65));
    assert_eq!(parse(128, 2), Ok(128));
    assert_eq!(parse(1, 1), Ok(64));
    assert_eq!(parse(2, 1), Ok(2));
    assert_eq!(parse(0, 0), Ok(0));
    assert_eq!(
        parse(129, 2),
        Err(HeaderError::SoundDataChunkTooShort {
            expected: 3 * 34,
            found: 2 * 34
        })
    );
    // Without packets, the header is always right, also if there is more data.
    for compression_type in [b"ulaw", b"NONE"] {
        let file = compressed_file(compression_type, 2, &[0; 10]);
        assert_eq!(Header::parse(&file).unwrap().frames(), Frame::new(2));
    }
    // The two channels have a packet each.
    let header = Header::parse(IMA_ADPCM).unwrap();
    assert_eq!(header.frames(), Frame::new(25 * 64));
    // An incomplete file ends with a complete packet.
    let len = IMA_ADPCM.len() - 24 * STEREO_PACKET_LEN;
    let frames = |len: usize| header.with_file_len(len as u64).frames().get();
    assert_eq!(
        [len - 1, len, len + 67, len + 68].map(frames),
        [0, 64, 64, 128]
    );
}

/// The samples are computed by hand from the algorithm.
#[test]
fn ima_adpcm_packet() {
    let decode_packet = |state: [u8; 2], codes: &[u8]| {
        let mut packet = [0; 34];
        packet[..2].copy_from_slice(&state);
        packet[2..2 + codes.len()].copy_from_slice(codes);
        decode_samples(&compressed_file(b"ima4", 1, &packet))[..2 * codes.len()].to_vec()
    };
    // The sample before the packet is 0x0100, and the step is 7. The low half of a byte is first.
    // The steps of the codes 7, 9, 4 and 0 are 7, 16, 14 and 17.
    assert_eq!(
        decode_packet([0x01, 0], &[0x97, 0x04]),
        [256 + 11, 267 - 6, 261 + 15, 276 + 2]
    );
    // The index of the step has 7 bits, and the eighth is part of the sample. The steps are 32767 and
    // 29794, an eighth of which is added and then subtracted.
    assert_eq!(
        decode_packet([0, 0x80 | 88], &[0x80]),
        [128 + 4095, 4223 - 3724]
    );
    // The samples and the index are limited.
    assert_eq!(
        decode_packet([0x7F, 0x80 | 88], &[0x87]),
        [i16::MAX, i16::MAX - 4095]
    );
    assert_eq!(
        decode_packet([0x80, 88], &[0x0F]),
        [i16::MIN, -32768 + 4095]
    );
    assert_eq!(decode_packet([0, 0], &[0x11]), [1, 2]);
}

/// The samples are those of libsndfile, which also decodes each packet on its own.
#[test]
fn stereo_file() {
    let samples = decode_samples(IMA_ADPCM);
    assert_eq!(samples.len(), 2 * 25 * 64);
    let frame = |index: usize| [samples[2 * index], samples[2 * index + 1]];
    assert_eq!(
        [0, 1, 63, 64, 1000, 1599].map(frame),
        [
            [-11, 0],
            [19, 3],
            [9193, 9849],
            [-489, 9995],
            [1811, -22583],
            [-2364, -21025]
        ]
    );
    let checksum = samples.iter().fold(0u64, |sum, &sample| {
        sum.wrapping_mul(31).wrapping_add(sample as u64)
    });
    assert_eq!(checksum, 0x14D7D236FE6AF0DF);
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
    let whole = decode_samples(IMA_ADPCM);
    let decoder = Header::parse(IMA_ADPCM).unwrap().decoder::<i16>().unwrap();
    let data_start = (IMA_ADPCM.len() - 25 * STEREO_PACKET_LEN) as u64;
    for (start, end, first, last) in [
        (0, 1600, 0, 25),
        (0, 1, 0, 1),
        (1, 2, 0, 1),
        (63, 65, 0, 2),
        (64, 128, 1, 2),
        (70, 200, 1, 4),
        (1599, 1600, 24, 25),
        (70, 70, 1, 1),
        (1600, 1600, 25, 25),
    ] {
        let position = |packet| data_start + packet * STEREO_PACKET_LEN as u64;
        let range = decoder.byte_range(Frame::new(start)..Frame::new(end));
        assert_eq!(range, position(first)..position(last), "{start}..{end}");
        assert_eq!(
            decode_range(&decoder, IMA_ADPCM, start, end),
            whole[2 * start as usize..2 * end as usize],
            "{start}..{end}"
        );
    }
    let end = IMA_ADPCM.len() as u64;
    assert_eq!(
        decoder.byte_range(Frame::new(1601)..Frame::new(u64::MAX)),
        end..end
    );
}

#[test]
fn damaged_packet() {
    let data_start = IMA_ADPCM.len() - 25 * STEREO_PACKET_LEN;
    let packet = data_start + STEREO_PACKET_LEN;
    let mut file = IMA_ADPCM.to_vec();
    // The second packet of the right channel.
    file[packet + 35] = 89;
    let position = Frame::new(64);
    let error = DecodeError::InvalidPacket { position };
    assert_eq!(decode(&file).unwrap_err(), error);
    let decoder = Header::parse(&file).unwrap().decoder::<i16>().unwrap();
    let mut samples = [7i16; 4];
    let block = InterleavedMut::new(&mut samples, decoder.header().spec().channels.channels());
    let bytes = &file[data_start..packet + STEREO_PACKET_LEN];
    assert_eq!(
        decoder.decode(Frame::new(63), bytes, block.unwrap()),
        Err(error)
    );
    assert_eq!(samples, [7; 4], "the block is unchanged on error");
    // The other packets can be decoded.
    decode_range(&decoder, &file, 0, 64);
    decode_range(&decoder, &file, 128, 1600);
}

/// The bytes must have the size of the block, also where a file cannot have frames.
#[test]
fn frames_after_the_end() {
    let decoder = Header::parse(IMA_ADPCM).unwrap().decoder::<i16>().unwrap();
    let channel_count = decoder.header().spec().channels.channels();
    for start in [1 << 40, u64::MAX / 2, u64::MAX] {
        let mut samples = [7; 4];
        let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
        assert!(matches!(
            decoder.decode(Frame::new(start), &[], block),
            Err(DecodeError::LengthMismatch { found: 0, .. })
        ));
    }
}
