//! Tests of encoding in blocks.

use tutti_buffers::{ChannelCount, ChannelMap, Interleaved, SignalSpec};
use tutti_mp3::{
    BitRate, Decoder, EncodeError, Encoder, EncoderOptions, Id3v2Frame, Quality, SliceReader,
    encode,
};
use tutti_units::SampleRate;

use crate::encode::{buffer, test_signal};

fn stereo() -> SignalSpec {
    SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_44100)
}

fn block(samples: &[f32]) -> Interleaved<'_, f32> {
    Interleaved::new(samples, ChannelCount::STEREO).unwrap()
}

/// Encodes a file whose blocks have `len` frames.
fn encode_in_blocks(mut encoder: Encoder, samples: &[f32], len: usize) -> Vec<u8> {
    let mut file = encoder.header().as_bytes().to_vec();
    for samples in samples.chunks(2 * len) {
        encoder.encode(block(samples), &mut file).unwrap();
    }
    assert_eq!(encoder.position().get(), samples.len() as u64 / 2);
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    file
}

#[test]
fn block_size_does_not_matter() {
    let samples = test_signal(2, 10_000);
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &samples);
    for bit_rate in [
        BitRate::Constant(128_000),
        BitRate::Variable(Quality::default()),
    ] {
        let mut options = EncoderOptions::new();
        options.bit_rate(bit_rate);
        let expected = options.encode(&audio).unwrap();
        for len in [1, 100, 1152, 10_000] {
            let encoder = options.encoder(stereo()).unwrap();
            assert!(
                encode_in_blocks(encoder, &samples, len) == expected,
                "{len}"
            );
        }
    }
}

/// The final header has the size of the initial one, with which the file can already be decoded.
#[test]
fn initial_header() {
    let samples = test_signal(2, 10_000);
    let mut options = EncoderOptions::new();
    let frames = [Id3v2Frame::text(*b"TIT2", "Title")];
    for options in [&options.clone(), options.id3v2_frames(&frames).unwrap()] {
        let mut encoder = options.encoder(stereo()).unwrap();
        let initial = encoder.header();
        let mut file = initial.as_ref().to_vec();
        encoder.encode(block(&samples), &mut file).unwrap();
        assert_eq!(encoder.header(), encoder.header());
        let header = encoder.finish(&mut file);
        assert_eq!(header.as_bytes().len(), initial.as_bytes().len());
        assert_ne!(header, initial);
        // No field states a wrong value until then.
        let initial = initial.as_bytes();
        let name = initial
            .windows(4)
            .position(|bytes| bytes == b"Info")
            .unwrap();
        assert!(initial[name + 4..].iter().all(|&byte| byte == 0));

        let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
        assert_eq!(decoder.spec(), stereo());
        // Without the length, the padding is part of the audio.
        assert!(decoder.frames().unwrap().get() > 10_000);
        let has_tag = decoder.id3v2_tag().unwrap().is_some();
        assert_eq!(has_tag, initial.starts_with(b"ID3"));
    }
}

/// An invalid block changes neither the encoder nor the file.
#[test]
fn invalid_blocks() {
    let samples = test_signal(2, 10_000);
    let mut encoder = Encoder::new(stereo()).unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    encoder
        .encode(block(&samples[..10_000]), &mut file)
        .unwrap();
    let len = file.len();
    let mut invalid = samples.clone();
    invalid[19_999] = f32::NAN;
    let error = encoder.encode(block(&invalid), &mut file);
    assert_eq!(error, Err(EncodeError::InvalidSample));
    let error = encoder.encode(Interleaved::mono(&samples), &mut file);
    let expected = EncodeError::ChannelCountMismatch {
        expected: ChannelCount::STEREO,
        found: ChannelCount::MONO,
    };
    assert_eq!(error, Err(expected));
    assert_eq!((file.len(), encoder.position().get()), (len, 5000));

    encoder
        .encode(block(&samples[10_000..]), &mut file)
        .unwrap();
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    let audio = buffer(ChannelMap::STEREO, 44_100.0, &samples);
    assert!(file == encode(&audio).unwrap());
}

#[cfg(feature = "std")]
mod writer {
    use std::io::{Cursor, Error, ErrorKind, Seek, SeekFrom, Write};

    use tutti_mp3::{SpecError, WriteError, Writer};

    use super::*;

    #[test]
    fn writer_creates_the_same_file() {
        let samples = test_signal(2, 10_000);
        let audio = buffer(ChannelMap::STEREO, 44_100.0, &samples);
        let mut writer = Writer::new(Cursor::new(Vec::new()), stereo()).unwrap();
        for samples in samples.chunks(700) {
            writer.encode(block(samples)).unwrap();
        }
        assert_eq!(writer.position().get(), 10_000);
        assert!(writer.finish().unwrap().into_inner() == encode(&audio).unwrap());

        let mut options = EncoderOptions::new();
        options
            .bit_rate(BitRate::Constant(96_000))
            .id3v2_frames(&[Id3v2Frame::text(*b"TIT2", "Title")])
            .unwrap();
        let mut writer = options.writer(Cursor::new(Vec::new()), stereo()).unwrap();
        writer.encode(block(&samples)).unwrap();
        assert!(writer.finish().unwrap().into_inner() == options.encode(&audio).unwrap());
    }

    /// A file that fails once after some bytes.
    struct FailingFile {
        file: Cursor<Vec<u8>>,
        bytes_before_error: Option<usize>,
    }

    impl Write for FailingFile {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            match &mut self.bytes_before_error {
                None => self.file.write(bytes),
                Some(0) => {
                    self.bytes_before_error = None;
                    Err(Error::from(ErrorKind::StorageFull))
                }
                Some(rest) => {
                    let len = bytes.len().min(*rest);
                    *rest -= len;
                    self.file.write(&bytes[..len])
                }
            }
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Seek for FailingFile {
        fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
            self.file.seek(position)
        }
    }

    /// The bytes that could not be written are written later.
    #[test]
    fn failed_writes_are_repeated() {
        let samples = test_signal(2, 20_000);
        let file = FailingFile {
            file: Cursor::new(Vec::new()),
            bytes_before_error: Some(3000),
        };
        let mut writer = Writer::new(file, stereo()).unwrap();
        let mut error_count = 0;
        for samples in samples.chunks(4000) {
            match writer.encode(block(samples)) {
                Err(WriteError::Io(error)) => {
                    assert_eq!(error.kind(), ErrorKind::StorageFull);
                    error_count += 1;
                }
                result => result.unwrap(),
            }
        }
        assert_eq!(error_count, 1);
        let file = writer.finish().unwrap().file.into_inner();
        let audio = buffer(ChannelMap::STEREO, 44_100.0, &samples);
        assert!(file == encode(&audio).unwrap());
    }

    #[test]
    fn invalid_spec() {
        let spec = SignalSpec::new(ChannelMap::STEREO, SampleRate::HZ_96000);
        let result = Writer::new(Cursor::new(Vec::new()), spec);
        let expected = SpecError::UnsupportedSampleRate(SampleRate::HZ_96000);
        assert!(matches!(
            result,
            Err(WriteError::Encode(EncodeError::Spec(error))) if error == expected
        ));
    }
}
