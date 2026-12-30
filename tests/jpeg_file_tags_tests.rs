//! File-group tags that ProcessJPEG derives from the JPEG itself (SOF segment)
//! and from the Exif header (ExifByteOrder), checked against vendored ExifTool
//! 13.59.
//!
//! ExifTool reference: lib/Image/ExifTool.pm ProcessJPEG,
//! `%Image::ExifTool::JPEG::SOF`, `%Image::ExifTool::Extra` ExifByteOrder.

#![cfg(feature = "integration-tests")]

use exif_oxide::formats::extract_metadata;
use exif_oxide::types::{TagEntry, TagValue};
use std::path::Path;

fn file_tag(file: &str, name: &str) -> TagEntry {
    let data = extract_metadata(Path::new(file), false, false, None).unwrap();
    data.tags
        .into_iter()
        .find(|t| t.group == "File" && t.name == name)
        .unwrap_or_else(|| panic!("{file}: no File:{name}"))
}

/// YCbCrSubSampling's PrintConv is `%Image::ExifTool::JPEG::yCbCrSubSampling`.
/// Expected values from:
///   third-party/exiftool/exiftool -j -G -YCbCrSubSampling  t/images/Canon.jpg
///   third-party/exiftool/exiftool -j -G -YCbCrSubSampling# t/images/Canon.jpg
#[test]
fn test_ycbcr_subsampling_print_conv() {
    let tag = file_tag(
        "third-party/exiftool/t/images/Canon.jpg",
        "YCbCrSubSampling",
    );
    assert_eq!(tag.value, TagValue::string("2 2"));
    assert_eq!(tag.print, TagValue::string("YCbCr4:2:0 (2 2)"));
}

/// ExifByteOrder's value is the TIFF header's "II"/"MM"; the PrintConv hash
/// turns it into the long form. Expected values from:
///   third-party/exiftool/exiftool -j -G -ExifByteOrder# t/images/Canon.jpg t/images/Pentax.jpg
///   third-party/exiftool/exiftool -j -G -ExifByteOrder  t/images/Canon.jpg t/images/Pentax.jpg
#[test]
fn test_exif_byte_order_value_is_ii_or_mm() {
    let canon = file_tag("third-party/exiftool/t/images/Canon.jpg", "ExifByteOrder");
    assert_eq!(canon.value, TagValue::string("II"));
    assert_eq!(canon.print, TagValue::string("Little-endian (Intel, II)"));

    let pentax = file_tag("third-party/exiftool/t/images/Pentax.jpg", "ExifByteOrder");
    assert_eq!(pentax.value, TagValue::string("MM"));
    assert_eq!(pentax.print, TagValue::string("Big-endian (Motorola, MM)"));
}
