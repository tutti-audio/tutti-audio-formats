#![no_main]
//! Any signal: encoding returns an error, or a file with the same samples and properties. The size
//! of the blocks does not change the file.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| tutti_audio_formats_fuzz::aiff::check_round_trip(input));
