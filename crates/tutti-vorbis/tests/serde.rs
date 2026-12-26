//! The `serde` feature: a quality comes back equal as its value, and a value the constructor
//! refuses is refused.

#![cfg(feature = "serde")]

use tutti_vorbis::Quality;

#[test]
fn a_quality_saves_as_its_value_and_reads_back() {
    for (value, json) in [(0.0, "0.0"), (0.25, "0.25"), (1.0, "1.0")] {
        let quality = Quality::new(value).unwrap();
        assert_eq!(serde_json::to_string(&quality).unwrap(), json);
        assert_eq!(serde_json::from_str::<Quality>(json).unwrap(), quality);
    }
}

#[test]
fn a_quality_outside_zero_to_one_is_refused() {
    for json in ["-0.1", "1.5"] {
        let error = serde_json::from_str::<Quality>(json).unwrap_err();
        assert!(error.to_string().contains("is not from 0 to 1"), "{error}");
    }
}
