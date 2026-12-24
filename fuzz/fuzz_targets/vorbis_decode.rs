#![no_main]
//! Any bytes, also with correct checksums: the decoder does not panic, and keeps its guarantees if
//! it opens the file.

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use tutti_audio_formats_fuzz::{check_decoder, repair_ogg};
use tutti_buffers::{AudioBuf, InterleavedMut};
use tutti_units::SampleRate;
use tutti_vorbis::{
    CommentField, CommentHeader, Decoder, EncoderOptions, MetadataError, Picture, PictureKind,
};

/// Checks that the comments are the same after they are stored in a new file, and that reading them
/// does not change the samples.
fn check_comments(file: &[u8]) {
    let Ok(mut decoder) = Decoder::new(Cursor::new(file)) else {
        return;
    };
    let mut expected = decoder.with_reader(Cursor::new(file)).unwrap();
    let channel_count = decoder.spec().channels.channels();
    let decode = |decoder: &mut Decoder<_>| {
        let mut samples = vec![0.0; 100 * channel_count.count()];
        let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
        let frames = decoder.decode(block).ok()?;
        let bits: Vec<_> = samples.into_iter().map(f32::to_bits).collect();
        Some((frames, bits))
    };
    assert!(decode(&mut decoder) == decode(&mut expected));
    let comments = decoder.comment_header();
    assert_eq!(decoder.position(), expected.position());
    assert!(decode(&mut decoder) == decode(&mut expected));
    let Ok(comments) = comments else {
        return;
    };
    check_pictures(&comments);
    let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.5]);
    let mut options = EncoderOptions::new();
    let encoded = match options.comment_fields(&comments.fields) {
        Ok(options) => options.encode(&audio),
        Err(error) => {
            // A file with several icons can be read, but not written.
            assert!(
                matches!(error, MetadataError::RepeatedIcon(kind) if count(&comments, kind) > 1)
            );
            return;
        }
    };
    let mut decoder = Decoder::new(Cursor::new(encoded.unwrap())).unwrap();
    assert_eq!(decoder.comment_header().unwrap().fields, comments.fields);
}

fn count(comments: &CommentHeader, kind: PictureKind) -> usize {
    let pictures = comments.pictures().flatten();
    pictures.filter(|picture| picture.kind == kind).count()
}

/// Checks that each picture that can be encoded is the same after it.
fn check_pictures(comments: &CommentHeader) {
    for picture in comments.pictures().flatten() {
        let Ok(field) = CommentField::from_picture(&picture) else {
            continue;
        };
        let header = CommentHeader {
            vendor: String::new(),
            fields: vec![field],
        };
        let pictures: Vec<Picture> = header.pictures().map(Result::unwrap).collect();
        assert_eq!(pictures, [picture]);
    }
}

fuzz_target!(|file: &[u8]| {
    check_decoder::<Decoder<_>>(file);
    check_comments(file);
    // Almost every change of a file makes a checksum wrong, which would hide the rest of the decoder.
    let repaired = repair_ogg(file);
    if repaired != file {
        check_decoder::<Decoder<_>>(&repaired);
        check_comments(&repaired);
    }
    // Few changes create another part.
    if repaired.first().is_some_and(|&byte| byte == b'O') && file.len().is_multiple_of(4) {
        check_decoder::<Decoder<_>>(&[&repaired[..], &repaired].concat());
    }
});
