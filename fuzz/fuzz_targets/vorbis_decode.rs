#![no_main]
//! Any bytes, also with correct checksums: the decoder does not panic, and keeps its guarantees if
//! it opens the file.

use libfuzzer_sys::fuzz_target;
use tutti_audio_formats_fuzz::{check_decoder, repair_ogg};
use tutti_vorbis::Decoder;

fuzz_target!(|file: &[u8]| {
    check_decoder::<Decoder<_>>(file);
    // Almost every change of a file makes a checksum wrong, which would hide the rest of the decoder.
    let repaired = repair_ogg(file);
    if repaired != file {
        check_decoder::<Decoder<_>>(&repaired);
    }
});
