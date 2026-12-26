//! The `serde` feature: each saved setting comes back equal under the name it saves as, and an
//! unknown name is refused.

#![cfg(feature = "serde")]

use tutti_flac::CompressionLevel;

#[test]
fn each_compression_level_saves_under_its_name_and_reads_back() {
    for (level, json) in [
        (CompressionLevel::Fast, r#""Fast""#),
        (CompressionLevel::Standard, r#""Standard""#),
        (CompressionLevel::Best, r#""Best""#),
    ] {
        assert_eq!(serde_json::to_string(&level).unwrap(), json);
        assert_eq!(
            serde_json::from_str::<CompressionLevel>(json).unwrap(),
            level
        );
    }
}

#[test]
fn a_name_that_is_no_compression_level_is_refused() {
    let error = serde_json::from_str::<CompressionLevel>(r#""Smallest""#).unwrap_err();
    assert!(error.to_string().contains("unknown variant"), "{error}");
}
