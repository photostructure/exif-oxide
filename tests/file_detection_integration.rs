//! File detection integration tests
//!
//! These tests verify file type detection against real-world sample files.
//! Expected FileType and MIMEType values come from the vendored ExifTool:
//! `third-party/exiftool/exiftool -j -FileType -MIMEType <file>`.
//!
//! Note: These tests require the `integration-tests` feature to be enabled and
//! external test assets to be available. They are automatically skipped in published crates.

#![cfg(feature = "integration-tests")]

use exif_oxide::file_detection::{FileTypeDetectionResult, FileTypeDetector};
use std::fs::File;
use std::path::Path;

/// Detect `path`'s type, failing the test if the fixture is missing.
fn detect(path: &str) -> FileTypeDetectionResult {
    let path = Path::new(path);
    let mut file =
        File::open(path).unwrap_or_else(|e| panic!("missing fixture {}: {e}", path.display()));
    FileTypeDetector::new()
        .detect_file_type(path, &mut file)
        .unwrap_or_else(|e| panic!("detection failed on {}: {e:?}", path.display()))
}

#[test]
fn test_real_file_detection() {
    // ExifTool: FileType HEIC, MIMEType image/heic
    let result = detect("test-images/apple/IMG_9757.heic");
    assert_eq!(result.file_type, "HEIC");
    assert_eq!(result.format, "MOV");
    assert_eq!(result.mime_type, "image/heic");
    assert_eq!(
        result.description,
        "High Efficiency Image Format still image"
    );

    // ExifTool: FileType JPEG, MIMEType image/jpeg
    let result = detect("test-images/olympus/c2020z.jpg");
    assert_eq!(result.file_type, "JPEG");
    assert_eq!(result.format, "JPEG");
    assert_eq!(result.mime_type, "image/jpeg");

    // ExifTool: FileType TIFF, MIMEType image/tiff
    let result = detect("test-images/example.tiff");
    assert_eq!(result.file_type, "TIFF");
    assert_eq!(result.format, "TIFF");
    assert_eq!(result.mime_type, "image/tiff");
}

#[test]
fn test_quicktime_heic_is_heif() {
    // Despite the .heic extension, ExifTool reports FileType HEIF and MIMEType
    // image/heif for this file: its mif1 brand maps to HEIF.
    let result = detect("third-party/exiftool/t/images/QuickTime.heic");
    assert_eq!(
        result.file_type, "HEIF",
        "File type should be HEIF (not HEIC) for mif1 brand"
    );
    assert_eq!(result.format, "MOV");
    assert_eq!(result.mime_type, "image/heif");
    assert_eq!(result.description, "High Efficiency Image Format");
}
