//! Test Canon CameraSettings binary data extraction
//!
//! Canon CameraSettings (MakerNotes tag 0x1) must be decoded into individual
//! tags that print exactly as the vendored ExifTool prints them.

#![cfg(feature = "integration-tests")]

mod common;

const CANON_IMAGES: [&str; 3] = [
    "third-party/exiftool/t/images/Canon.jpg",
    "third-party/exiftool/t/images/Canon1DmkIII.jpg",
    "test-images/canon/eos_rebel_t3i.jpg",
];

#[test]
#[ignore = "RED: exif-oxide emits none of the Canon::CameraSettings tags (read-engine rebuild TPP, milestone 1 item 1)"]
fn test_canon_camerasettings_extraction() {
    for image_path in CANON_IMAGES {
        common::assert_tags_match_exiftool(
            image_path,
            &[
                "MakerNotes:MacroMode",
                "MakerNotes:Quality",
                "MakerNotes:CanonFlashMode",
                "MakerNotes:ContinuousDrive",
                "MakerNotes:FocusMode",
                "MakerNotes:CanonImageSize",
                "MakerNotes:EasyMode",
            ],
        );
    }
}

#[test]
#[ignore = "RED: exif-oxide emits none of the Canon::CameraSettings tags (read-engine rebuild TPP, milestone 1 item 1)"]
fn test_canon_selftimer_extraction() {
    for image_path in CANON_IMAGES {
        common::assert_tags_match_exiftool(image_path, &["MakerNotes:SelfTimer"]);
    }
}
