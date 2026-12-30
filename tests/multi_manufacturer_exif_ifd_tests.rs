//! Multi-Manufacturer ExifIFD Group Assignment Tests
//!
//! ExifIFD group assignment must not depend on the camera maker: every image
//! yields tags with group1 `IFD0` and `ExifIFD`, and its ExifIFD tags keep
//! group `EXIF`, whatever MakerNotes the file also carries.
//!
//! ExifTool Reference: lib/Image/ExifTool/Exif.pm manufacturer-agnostic processing
//!
//! Note: These tests require the `integration-tests` feature to be enabled and
//! external test assets to be available. They are automatically skipped in published crates.

#![cfg(feature = "integration-tests")]

use exif_oxide::formats::extract_metadata;
use exif_oxide::ExifData;

mod common;
use common::{
    APPLE_IMG_3755_JPG, CANON_EOS_R50V_JPG, CANON_EOS_R5_MARK_II_JPG, CANON_T3I_CR2, CANON_T3I_JPG,
    FUJIFILM_XE5_JPG, NIKON_Z8_JPG, NIKON_Z8_NEF, OLYMPUS_C2000Z_JPG, PANASONIC_G9_II_JPG,
    SONY_A7C_ARW, SONY_A7C_JPG,
};

fn extract(image_path: &str) -> ExifData {
    extract_metadata(std::path::Path::new(image_path), false, false, None)
        .unwrap_or_else(|e| panic!("exif-oxide failed on {image_path}: {e}"))
}

/// The number of tags with group1 `group1`.
fn count_group1(exif_data: &ExifData, group1: &str) -> usize {
    exif_data.tags.iter().filter(|t| t.group1 == group1).count()
}

/// Every image yields IFD0 and ExifIFD tags, and its ExifIFD tags carry group
/// `EXIF`.
fn assert_exif_ifd_assignment(image_path: &str) {
    let exif_data = extract(image_path);
    let ifd0 = count_group1(&exif_data, "IFD0");
    let exif_ifd = count_group1(&exif_data, "ExifIFD");
    assert!(
        ifd0 >= 3,
        "{image_path}: {ifd0} IFD0 tags, expected at least 3"
    );
    assert!(
        exif_ifd >= 5,
        "{image_path}: {exif_ifd} ExifIFD tags, expected at least 5"
    );
    for tag in exif_data.tags.iter().filter(|t| t.group1 == "ExifIFD") {
        assert_eq!(
            tag.group, "EXIF",
            "{image_path}: ExifIFD tag {} has group {}",
            tag.name, tag.group
        );
    }
}

#[test]
fn test_canon_exif_ifd_group_assignment() {
    for image_path in [
        CANON_T3I_JPG,
        CANON_T3I_CR2,
        CANON_EOS_R50V_JPG,
        CANON_EOS_R5_MARK_II_JPG,
    ] {
        assert_exif_ifd_assignment(image_path);
    }
}

#[test]
fn test_nikon_exif_ifd_group_assignment() {
    for image_path in [NIKON_Z8_JPG, NIKON_Z8_NEF] {
        assert_exif_ifd_assignment(image_path);
    }
}

#[test]
fn test_sony_exif_ifd_group_assignment() {
    for image_path in [SONY_A7C_JPG, SONY_A7C_ARW] {
        assert_exif_ifd_assignment(image_path);
    }
}

#[test]
fn test_other_manufacturers_exif_ifd() {
    for image_path in [
        FUJIFILM_XE5_JPG,
        PANASONIC_G9_II_JPG,
        APPLE_IMG_3755_JPG,
        "test-images/casio/ex_zr100.jpg",
        OLYMPUS_C2000Z_JPG,
        "test-images/pentax/k_1_mk_ii.jpg",
    ] {
        assert_exif_ifd_assignment(image_path);
    }
}

/// MakerNotes must not pull standard ExifIFD tags out of the EXIF group.
#[test]
fn test_maker_notes_exif_ifd_interaction() {
    for image_path in [CANON_T3I_JPG, NIKON_Z8_JPG, SONY_A7C_JPG] {
        let exif_data = extract(image_path);
        assert!(
            exif_data.tags.iter().any(|t| t.group == "MakerNotes"),
            "{image_path}: no MakerNotes tags"
        );
        for name in ["ExifVersion", "DateTimeOriginal", "ExposureTime"] {
            assert!(
                exif_data
                    .tags
                    .iter()
                    .any(|t| t.name == name && t.group == "EXIF" && t.group1 == "ExifIFD"),
                "{image_path}: no EXIF {name} in the ExifIFD"
            );
        }
    }
}
