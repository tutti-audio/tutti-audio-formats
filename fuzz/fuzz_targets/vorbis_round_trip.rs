#![no_main]
//! Any signal: encoding returns an error if it should, or a valid file with the same properties and
//! number of frames, whose errors are not louder than the signal.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| tutti_audio_formats_fuzz::check_vorbis_round_trip(input));
