#![no_main]
//! Any bytes: decoding does not panic, a part of a file has the same samples as the whole, and
//! encoding the samples again keeps them.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|file: &[u8]| tutti_audio_formats_fuzz::check_aiff_file(file));
