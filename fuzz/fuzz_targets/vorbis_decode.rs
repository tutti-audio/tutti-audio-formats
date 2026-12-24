#![no_main]
//! Any bytes, also with correct checksums: the decoder does not panic, and keeps its guarantees if
//! it opens the file.

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use tutti_audio_formats_fuzz::{check_decoder, repair_ogg};
use tutti_buffers::{AudioBuf, InterleavedMut};
use tutti_units::SampleRate;
use tutti_vorbis::{Decoder, EncoderOptions};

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
    let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &[0.5]);
    let mut options = EncoderOptions::new();
    let encoded = options
        .comment_fields(&comments.fields)
        .unwrap()
        .encode(&audio);
    let mut decoder = Decoder::new(Cursor::new(encoded.unwrap())).unwrap();
    assert_eq!(decoder.comment_header().unwrap().fields, comments.fields);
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
});
