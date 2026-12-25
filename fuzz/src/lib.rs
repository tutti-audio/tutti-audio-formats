//! The guarantees that the fuzz targets check.

mod checksums;
mod decoder;
mod random;
mod round_trip;

pub use checksums::{has_overlapping_frames, repair_flac, repair_ogg, to_ogg};
pub use decoder::{FileDecoder, check_decoder, check_decoder_without_seeking};
pub use round_trip::{
    aiff, check_aiff_file, check_mp3_round_trip, check_mp3_tag, check_vorbis_round_trip,
    check_wav_file, flac, wav,
};
