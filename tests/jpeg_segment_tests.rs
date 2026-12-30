//! JPEG segment-walk regressions, each checked against vendored ExifTool 13.59
//! (`third-party/exiftool/exiftool -j -struct -G`).
//!
//! ExifTool reference: lib/Image/ExifTool.pm ProcessJPEG.

#![cfg(feature = "integration-tests")]

use exif_oxide::formats::extract_metadata;
use std::path::Path;

/// ExtendedXMP.jpg and PhotoMechanic.jpg carry XMP APP1 segments but no Exif
/// APP1. ProcessJPEG sends only `Exif\0` APP1 data to ProcessTIFF
/// (ExifTool.pm, `$$segDataPt =~ /^(.{0,4})Exif\0./is`); XMP goes to the XMP
/// parser. ExifTool reports no warning for either file, so handing the XMP
/// packet to the TIFF parser ("Invalid TIFF byte order marker") is a defect.
#[test]
fn test_xmp_only_jpeg_is_not_parsed_as_tiff() {
    for file in [
        "third-party/exiftool/t/images/ExtendedXMP.jpg",
        "third-party/exiftool/t/images/PhotoMechanic.jpg",
    ] {
        let data = extract_metadata(Path::new(file), false, false, None).unwrap();
        assert!(
            data.warnings.is_empty(),
            "{file}: ExifTool emits no warning, got {:?}",
            data.warnings
        );
        assert!(
            !data.tags.iter().any(|t| t.name == "ExifByteOrder"),
            "{file}: no Exif segment, so no File:ExifByteOrder"
        );
    }
}
