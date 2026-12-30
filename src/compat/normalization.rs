//! Value normalization for ExifTool compatibility
//!
//! The comparison is exact: for a given argv, exif-oxide's output must equal
//! ExifTool's (Matthew's answer 56-11 retired TRUST-EXIFTOOL.md §5's
//! decimal-GPS and number-vs-string deviations). Number tokens are compared
//! as written (`parse_json_exact`). The only normalization removes run-to-run
//! variation in ExifTool's own output, never a difference in exif-oxide's.

use serde_json::Value;

/// Normalize one tool's output for comparison.
pub fn normalize_for_comparison(mut data: Value) -> Value {
    if let Some(obj) = data.as_object_mut() {
        // ExifTool 13.59 orders the alternatives in an ambiguous
        // Composite:LensID nondeterministically: six runs of
        // `third-party/exiftool/exiftool -j -G -Composite:LensID
        // test-images/nikon/d3500.jpg` gave "... f/3.5-5.6G or ... f/3.5-5.6G VR"
        // four times and the reverse order twice. Sorting the alternatives on
        // both sides removes only that run-to-run variation.
        if let Some(Value::String(lens)) = obj.get_mut("Composite:LensID") {
            if lens.contains(" or ") {
                let mut parts: Vec<&str> = lens.split(" or ").collect();
                parts.sort();
                *lens = parts.join(" or ");
            }
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::{analyze_tag_differences, parse_json_exact, DifferenceType};

    /// Normalize and compare one supported tag, from each tool's JSON text for
    /// the value (the gate compares every key with analyze_all_tag_differences;
    /// the normalization and the equality test are the same).
    fn kind(tag: &str, exiftool: &str, ours: &str) -> DifferenceType {
        let parse = |value: &str| {
            normalize_for_comparison(parse_json_exact(&format!(r#"{{"{tag}": {value}}}"#)).unwrap())
        };
        analyze_tag_differences("x.jpg", &parse(exiftool), &parse(ours))
            .into_iter()
            .find(|d| d.tag == tag)
            .unwrap_or_else(|| panic!("{tag} was not compared"))
            .difference_type
    }

    /// Every one of these pairs differs in the printed output; the comparison
    /// must not call any of them a match.
    #[test]
    fn comparison_reports_every_output_difference() {
        let cases = [
            ("EXIF:FNumber", "2.8", "2.8004"),
            ("EXIF:FNumber", "14.0", "14"),
            ("EXIF:FocalLength", r#""34.0 mm""#, r#""34 mm""#),
            ("EXIF:ExposureTime", "4", r#""4""#),
            ("EXIF:Make", r#""Canon""#, r#""Canon ""#),
            ("EXIF:Model", r#""X""#, r#""X  ""#),
            ("EXIF:GPSLatitude", "37.774983333333", "37.7749833333334"),
            ("EXIF:GPSAltitude", "25.24672793", "25.2"),
            ("EXIF:LensSerialNumber", "1234", r#""1234""#),
            ("EXIF:Software", "1.00", "1.0"),
            ("File:FileSize", "2697", "2698"),
            ("ExifTool:ExifToolVersion", "13.59", r#""13.59""#),
        ];
        for (tag, exiftool, ours) in cases {
            assert_ne!(
                kind(tag, exiftool, ours),
                DifferenceType::Working,
                "{tag}: ExifTool {exiftool} vs exif-oxide {ours} must not match"
            );
        }
    }

    #[test]
    fn identical_values_match() {
        assert_eq!(
            kind("EXIF:Make", r#""Canon""#, r#""Canon""#),
            DifferenceType::Working
        );
        assert_eq!(
            kind("EXIF:Software", "1.00", "1.00"),
            DifferenceType::Working
        );
    }

    #[test]
    fn same_number_written_differently_is_labelled_a_format_mismatch() {
        assert_eq!(
            kind("EXIF:Software", "1.00", "1.0"),
            DifferenceType::ValueFormatMismatch
        );
    }

    #[test]
    fn lens_id_alternatives_compare_in_any_order() {
        assert_eq!(
            kind(
                "Composite:LensID",
                r#""Lens A or Lens B""#,
                r#""Lens B or Lens A""#
            ),
            DifferenceType::Working
        );
    }
}
