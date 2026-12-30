//! Pinned-tag oracle tests: exif-oxide must print specific, high-value tags
//! byte-exact as the vendored ExifTool prints them for the same argv.
//!
//! These run both tools with the numeric GPS selectors that exiftool-vendored
//! passes (`-GPSLatitude# -GPSLongitude# -GPSAltitude# -GPSPosition#`), so
//! string-valued tags like `Composite:GPSPosition` carry ExifTool's Perl
//! `%.15g` stringification and sign. The committed snapshots use the literal
//! `-j -struct -G` argv instead, where GPSPosition is printed in degrees and
//! minutes.

#![cfg(feature = "integration-tests")]
use exif_oxide::compat::{exact_json_text, run_engine, VENDORED_EXIFTOOL};

/// The consumer-shaped argv these tests compare under.
const NUMERIC_GPS_ARGV: &[&str] = &[
    "-j",
    "-struct",
    "-G",
    "-GPSLatitude#",
    "-GPSLongitude#",
    "-GPSAltitude#",
    "-GPSPosition#",
];

/// Composite:GPSPosition must match ExifTool byte-for-byte, including the west/south
/// negative sign and Perl's `%.15g` numeric formatting.
///
/// Regression: exif-oxide previously emitted the two UNSIGNED EXIF coordinates joined with
/// Rust's default f64 Display, e.g. "40.59359722222222 122.38015" instead of ExifTool's
/// "40.5935972222222 -122.38015" (dropped longitude sign + one extra digit of precision).
#[test]
fn gps_position_matches_exiftool_snapshot() {
    for image in [
        "test-images/apple/iphone_13_pro.jpg",
        "test-images/apple/IMG_3755.JPG",
    ] {
        let expected = run_engine(VENDORED_EXIFTOOL, NUMERIC_GPS_ARGV, image)
            .unwrap_or_else(|e| panic!("{e}"));
        let actual = run_engine(env!("CARGO_BIN_EXE_exif-oxide"), NUMERIC_GPS_ARGV, image)
            .unwrap_or_else(|e| panic!("{e}"));
        let key = "Composite:GPSPosition";
        assert_eq!(
            actual.get(key).map(exact_json_text),
            Some(exact_json_text(&expected[key])),
            "{key} mismatch for {image}"
        );
    }
}
