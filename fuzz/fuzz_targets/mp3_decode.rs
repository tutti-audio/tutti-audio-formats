#![no_main]
//! Any bytes: the decoder does not panic, and keeps its guarantees if it opens the file.

use libfuzzer_sys::fuzz_target;
use tutti_audio_formats_fuzz::check_decoder;
use tutti_mp3::Decoder;

fuzz_target!(|file: &[u8]| check_decoder::<Decoder<_>>(file));
