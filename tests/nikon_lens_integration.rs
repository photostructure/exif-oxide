//! Integration test for Nikon lens database with real JPEG file
//!
//! This test validates that the generated Nikon lens database works
//! correctly with actual lens metadata extracted from a real Nikon image.

#![cfg(feature = "integration-tests")]
mod common;

use exif_oxide::implementations::nikon::lens_database::{get_database_stats, lookup_nikon_lens};

#[test]
fn test_nikon_lens_database_integration() {
    // Test the database is properly loaded and has the expected size
    let (total, categories) = get_database_stats();

    // Should have the full ExifTool database (614 entries)
    assert!(
        total >= 600,
        "Database should have at least 600 entries, found {total}"
    );

    println!("Nikon lens database loaded with {total} entries");
    println!("Categories: {categories:?}");
}

#[test]
fn test_lens_lookup_with_known_patterns() {
    // Test some known lens patterns that exist in the ExifTool database

    // AF Nikkor 50mm f/1.8 - ExifTool Nikon.pm:96
    let lens_data_50mm = [0x01, 0x58, 0x50, 0x50, 0x14, 0x14, 0x02, 0x00];
    let result = lookup_nikon_lens(&lens_data_50mm);
    assert_eq!(result, Some("AF Nikkor 50mm f/1.8".to_string()));

    // AF-S Nikkor 300mm f/2.8D IF-ED - ExifTool Nikon.pm:181
    let lens_data_300mm = [0x48, 0x48, 0x8E, 0x8E, 0x24, 0x24, 0x4B, 0x02];
    let result = lookup_nikon_lens(&lens_data_300mm);
    assert_eq!(result, Some("AF-S Nikkor 300mm f/2.8D IF-ED".to_string()));

    // TC-20E [II] teleconverter - ExifTool Nikon.pm:351
    let tc_data = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF2, 0x18];
    let result = lookup_nikon_lens(&tc_data);
    assert!(result.is_some());
    assert!(result.unwrap().contains("TC-20E"));

    // Unknown lens pattern should return None
    let unknown_data = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let result = lookup_nikon_lens(&unknown_data);
    assert_eq!(result, None);

    println!("✓ All known lens pattern lookups working correctly");
}

/// Lens tags on a Nikon Z8 JPEG must print as ExifTool prints them. The
/// MakerNotes lens tags exif-oxide does not decode yet (MakerNotes:Lens,
/// MakerNotes:LensID, ...) are tracked per file by the compatibility gate.
#[test]
fn test_nikon_z8_lens_extraction() {
    common::assert_tags_match_exiftool(
        common::NIKON_Z8_JPG,
        &[
            "EXIF:LensInfo",
            "EXIF:LensMake",
            "EXIF:LensModel",
            "EXIF:LensSerialNumber",
            "XMP:Lens",
        ],
    );
}
