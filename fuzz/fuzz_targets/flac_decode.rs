#![no_main]
//! Any bytes, also with correct checksums: the decoder does not panic, and keeps its guarantees if
//! it opens the file.

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use tutti_audio_formats_fuzz::{
    check_decoder, check_decoder_without_seeking, has_overlapping_frames, repair_flac, repair_ogg,
    to_ogg,
};
use tutti_buffers::{AudioBuf, I24, InterleavedMut, Sample, SampleFormat};
use tutti_flac::{Decoder, EncoderOptions};
use tutti_units::{Frame, SampleRate};

fn check(file: &[u8]) {
    if has_overlapping_frames(file) {
        check_decoder_without_seeking::<Decoder<_>>(file);
    } else {
        check_decoder::<Decoder<_>>(file);
    }
    compare_with_claxon(file);
    check_application_blocks(file);
    check_metadata(file);
    check_checksum(file);
}

/// Checks that verifying the checksum does not change the next samples.
fn check_checksum(file: &[u8]) {
    let Ok(mut decoder) = Decoder::new(Cursor::new(file)) else {
        return;
    };
    let mut expected = decoder.with_reader(Cursor::new(file)).unwrap();
    for frames in [10, 5000] {
        _ = decoder.verify_checksum();
        assert_eq!(decoder.position(), expected.position());
        let samples = decode_integers(&mut decoder, frames);
        assert!(samples == decode_integers(&mut expected, frames));
        if samples.is_err() {
            return;
        }
    }
}

/// Checks that reading the application blocks does not change the next samples, and that the blocks
/// are parts of the file.
fn check_application_blocks(file: &[u8]) {
    let Ok(mut decoder) = Decoder::new(Cursor::new(file)) else {
        return;
    };
    let mut expected = decoder.with_reader(Cursor::new(file)).unwrap();
    for frames in [10, 5000] {
        if let Ok(blocks) = decoder.application_blocks() {
            let len = blocks
                .iter()
                .map(|block| 8 + block.data.len())
                .sum::<usize>();
            assert!(len <= file.len());
        }
        assert_eq!(decoder.position(), expected.position());
        let samples = decode_integers(&mut decoder, frames);
        assert!(samples == decode_integers(&mut expected, frames));
        if samples.is_err() {
            return;
        }
    }
}

/// Checks that the metadata is the same after it is stored in a new file.
fn check_metadata(file: &[u8]) {
    let Ok(mut decoder) = Decoder::new(Cursor::new(file)) else {
        return;
    };
    let fields = match decoder.vorbis_comment() {
        Ok(Some(comment)) => comment.fields,
        _ => Vec::new(),
    };
    let mut pictures = decoder.pictures().unwrap_or_default();
    let mut cue_sheets = decoder.cue_sheets().unwrap_or_default();
    if fields.is_empty() && pictures.is_empty() && cue_sheets.is_empty() {
        return;
    }
    let mut options = EncoderOptions::new();
    // Every decoded field is valid.
    options.comment_fields(&fields).unwrap();
    // The specification does not allow some of the pictures and cue sheets.
    pictures.retain(|picture| options.picture(picture).is_ok());
    cue_sheets.retain(|cue_sheet| options.cue_sheet(cue_sheet).is_ok());
    let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16]);
    let encoded = options.encode(&audio).unwrap();
    let mut decoder = Decoder::new(Cursor::new(&encoded)).unwrap();
    let comment = decoder.vorbis_comment().unwrap();
    assert_eq!(comment.map_or(Vec::new(), |comment| comment.fields), fields);
    assert_eq!(decoder.pictures().unwrap(), pictures);
    assert_eq!(decoder.cue_sheets().unwrap(), cue_sheets);
    decoder.verify_checksum().unwrap();
}

/// Checks that the samples are the same as those of another decoder, up to the first error of one.
///
/// Decoding all samples wrong in the same way does not change anything else that is checked.
fn compare_with_claxon(file: &[u8]) {
    let (Ok(mut decoder), Ok(mut reader)) = (
        Decoder::new(Cursor::new(file)),
        claxon::FlacReader::new(file),
    ) else {
        return;
    };
    let info = reader.streaminfo();
    let channel_count = decoder.spec().channels.channels();
    assert_eq!(info.channels as usize, channel_count.count());
    let unused_bits = match decoder.sample_format() {
        SampleFormat::I8 => 8,
        SampleFormat::I16 => 16,
        SampleFormat::I24 => 24,
        _ => 32,
    } - info.bits_per_sample;
    let mut blocks = reader.blocks();
    let mut position = 0;
    while let Ok(Some(block)) = blocks.read_next_or_eof(Vec::new()) {
        let frames = block.duration() as usize;
        let Ok(samples) = decode_integers(&mut decoder, frames) else {
            return;
        };
        let len = samples.len() / channel_count.count();
        assert!(
            len == frames || decoder.frames() == Some(decoder.position()),
            "{len} frames instead of the {frames} of claxon at frame {position}"
        );
        for (index, sample) in samples.into_iter().enumerate() {
            let (frame, channel) = (index / channel_count.count(), index % channel_count.count());
            let expected = block.sample(channel as u32, frame as u32);
            assert_eq!(
                sample >> unused_bits,
                expected,
                "a different sample than claxon at frame {}, channel {channel}",
                position + frame
            );
        }
        position += frames;
        if position > 1 << 18 {
            return;
        }
    }
}

/// Checks that a file has the same samples and metadata if it is stored in an Ogg stream.
fn compare_with_ogg(file: &[u8]) {
    let Some(ogg) = to_ogg(file) else {
        return;
    };
    let Ok(mut expected) = Decoder::new(Cursor::new(file)) else {
        assert!(Decoder::new(Cursor::new(&ogg[..])).is_err());
        return;
    };
    let mut decoder = Decoder::new(Cursor::new(&ogg[..])).unwrap();
    assert_eq!(decoder.spec(), expected.spec());
    // The first frame of an Ogg stream can have any position.
    if decoder.frames() != expected.frames() {
        return;
    }
    assert_eq!(decoder.pictures().ok(), expected.pictures().ok());
    // Without a length, only the first frame shows whether both start at the same position. A file
    // without a container has to start at 0.
    let has_no_length = expected.frames().is_none();
    for frames in [1, 5000, 100, 9000] {
        let samples = decode_integers(&mut decoder, frames);
        if samples.as_ref().is_err_and(is_rest_error) {
            return;
        }
        let expected_samples = decode_integers(&mut expected, frames);
        if has_no_length && expected_samples.is_err() && expected.position() == Frame::ZERO {
            return;
        }
        assert!(samples.ok() == expected_samples.ok());
        assert_eq!(decoder.position(), expected.position());
    }
    let position = Frame::new(file.len() as u64 % 5000);
    decoder.seek(position).unwrap();
    expected.seek(position).unwrap();
    let samples = decode_integers(&mut decoder, 50);
    if samples.as_ref().is_err_and(is_rest_error) {
        return;
    }
    assert!(samples.ok() == decode_integers(&mut expected, 50).ok());
    let has_next_part = decoder.next_part().map_err(|error| error.to_string());
    if has_next_part.as_ref().is_err_and(is_rest_error) {
        return;
    }
    assert_eq!(has_next_part.ok(), expected.next_part().ok());
    assert_eq!(decoder.spec(), expected.spec());
}

/// Returns whether an Ogg stream has data after the last frame.
///
/// In a file without a container, only audio is an error, because other data can be a tag.
fn is_rest_error(error: &String) -> bool {
    error.contains("more frames")
}

/// Decodes a block, or returns the text of the error.
fn decode_integers(
    decoder: &mut Decoder<Cursor<&[u8]>>,
    frames: usize,
) -> Result<Vec<i32>, String> {
    fn decode<S: Sample>(
        decoder: &mut Decoder<Cursor<&[u8]>>,
        frames: usize,
        to_integer: impl Fn(S) -> i32,
    ) -> Result<Vec<i32>, String> {
        let channel_count = decoder.spec().channels.channels();
        let mut samples = vec![S::SILENCE; frames * channel_count.count()];
        let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
        let frames = decoder.decode(block).map_err(|error| error.to_string())?;
        samples.truncate(frames.get() * channel_count.count());
        Ok(samples.into_iter().map(to_integer).collect())
    }
    match decoder.sample_format() {
        SampleFormat::I8 => decode(decoder, frames, |sample: i8| sample.into()),
        SampleFormat::I16 => decode(decoder, frames, |sample: i16| sample.into()),
        SampleFormat::I24 => decode(decoder, frames, |sample: I24| {
            sample.convert_to::<i32>() >> 8
        }),
        _ => decode(decoder, frames, |sample: i32| sample),
    }
}

fuzz_target!(|file: &[u8]| {
    check(file);
    // Almost every change of a file makes a checksum wrong, which would hide the rest of the decoder.
    let repaired = repair_flac(file);
    if repaired != file {
        check(&repaired);
    }
    if file.starts_with(b"OggS") {
        check(&repair_ogg(file));
    } else {
        compare_with_ogg(&repaired);
    }
});
