//! The `serde` feature: each saved setting comes back equal under the names it saves as, and a
//! value the constructor refuses is refused.

#![cfg(feature = "serde")]

use tutti_mp3::{BitRate, Quality};

#[test]
fn each_setting_saves_under_its_names_and_reads_back() {
    for (value, json) in [(0.0, "0.0"), (0.25, "0.25"), (1.0, "1.0")] {
        let quality = Quality::new(value).unwrap();
        assert_eq!(serde_json::to_string(&quality).unwrap(), json);
        assert_eq!(serde_json::from_str::<Quality>(json).unwrap(), quality);
    }
    for (rate, json) in [
        (BitRate::Constant(256_000), r#"{"Constant":256000}"#),
        (
            BitRate::Variable(Quality::new(0.75).unwrap()),
            r#"{"Variable":0.75}"#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&rate).unwrap(), json);
        assert_eq!(serde_json::from_str::<BitRate>(json).unwrap(), rate);
    }
}

#[test]
fn a_quality_outside_zero_to_one_is_refused() {
    for json in ["-0.1", "1.5", r#"{"Variable":2.0}"#] {
        let error = if json.starts_with('{') {
            serde_json::from_str::<BitRate>(json).unwrap_err()
        } else {
            serde_json::from_str::<Quality>(json).unwrap_err()
        };
        assert!(error.to_string().contains("is not from 0 to 1"), "{error}");
    }
}
