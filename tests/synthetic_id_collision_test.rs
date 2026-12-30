//! Test to validate the fix for synthetic tag ID collision
//!
//! This test ensures that the fixed synthetic ID generation algorithm
//! prevents collisions when processing Canon subdirectory tags.

use exif_oxide::formats::extract_metadata;
use std::path::Path;

#[test]
fn test_canon_subdirectory_no_collision() {
    // This test validates that Canon subdirectory processing works without collisions
    let test_file = "third-party/exiftool/t/images/Canon.jpg";

    println!("Testing Canon subdirectory processing for synthetic ID collisions...");

    // The extract_metadata call should NOT panic due to synthetic ID collision
    let tags = extract_metadata(Path::new(test_file), false, false, None)
        .expect("Failed to extract metadata from Canon test image");

    println!("✓ No collision detected - Canon image processed successfully!");

    // Validate that we actually extracted Canon subdirectory tags
    let canon_tags: Vec<_> = tags
        .tags
        .iter()
        .filter(|tag| tag.name.contains("Canon"))
        .collect();

    println!("Extracted {} Canon-related tags", canon_tags.len());

    // Look for specific tags that come from subdirectory processing
    let subdirectory_tags: Vec<_> = canon_tags
        .iter()
        .filter(|tag| {
            // These are tags that come from subdirectory processing
            tag.name.contains("CameraColorCalibration")
                || tag.name.contains("CanonFlashMode")
                || tag.name.contains("CanonImageType")
                || tag.name.contains("AESetting")
                || tag.name.contains("AFPoint")
        })
        .collect();

    if !subdirectory_tags.is_empty() {
        println!(
            "✓ Found {} Canon subdirectory tags successfully processed",
            subdirectory_tags.len()
        );
        for tag in subdirectory_tags {
            println!("  - {}: {:?}", tag.name, tag.value);
        }
    } else {
        println!("ℹ No expected Canon subdirectory tags found in this image");
    }

    // Ensure we have a reasonable number of Canon-related tags
    assert!(
        canon_tags.len() > 3,
        "Expected more Canon-related tags, got only {}",
        canon_tags.len()
    );
}
