#![no_main]
//! Any bytes: the decoder does not panic, and keeps its guarantees if it opens the file.

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use tutti_audio_formats_fuzz::check_decoder;
use tutti_buffers::InterleavedMut;
use tutti_mp3::Decoder;

/// Checks that reading the tags does not change the samples.
fn check_tags(file: &[u8]) {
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
    let tag = decoder.id3v2_tag().unwrap();
    assert_eq!(decoder.id3v2_tag().unwrap(), tag);
    decoder.id3v1_tag().unwrap();
    assert_eq!(decoder.position(), expected.position());
    assert!(decode(&mut decoder) == decode(&mut expected));
}

fuzz_target!(|file: &[u8]| {
    check_decoder::<Decoder<_>>(file);
    check_tags(file);
});
