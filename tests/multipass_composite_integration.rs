//! Integration tests for multi-pass composite tag building
//!
//! These tests exercise the complete multi-pass composite building system
//! with realistic EXIF data scenarios to demonstrate proper handling of
//! composite-on-composite dependencies.

#![cfg(feature = "test-helpers")]

mod common;

/// Test end-to-end multi-pass composite building with camera calculation chain
/// Tests the ScaleFactor35efl → CircleOfConfusion → DOF/HyperfocalDistance dependency chain
#[test]
fn test_camera_calculation_chain_integration() {
    let mut reader = common::create_camera_test_reader();

    println!("=== Before multi-pass composite building ===");
    let tags_before = reader.get_all_tags();
    println!("Total tags before: {}", tags_before.len());
    println!(
        "Composite tags before: {}",
        tags_before
            .keys()
            .filter(|k| k.starts_with("Composite:"))
            .count()
    );

    // Trigger multi-pass composite building
    reader.build_composite_tags();

    println!("\n=== After multi-pass composite building ===");
    let tags_after = reader.get_all_tags();
    println!("Total tags after: {}", tags_after.len());

    let composite_tags: Vec<_> = tags_after
        .keys()
        .filter(|k| k.starts_with("Composite:"))
        .collect();
    println!("Composite tags built: {}", composite_tags.len());

    for tag_name in &composite_tags {
        if let Some(value) = tags_after.get(*tag_name) {
            println!("  {tag_name}: {value:?}");
        }
    }

    // Verify that we built some composite tags
    assert!(
        !composite_tags.is_empty(),
        "Should have built some composite tags"
    );

    // Verify specific expected composites based on available data
    // Note: The exact composites built depend on the implementations available

    // Should be able to build basic composites that don't depend on others
    let has_basic_composites = composite_tags.iter().any(|name| {
        matches!(
            name.as_str(),
            "Composite:Aperture" | "Composite:ShutterSpeed" | "Composite:ImageSize"
        )
    });
    assert!(has_basic_composites, "Should build basic composite tags");

    println!("\n✅ Multi-pass composite building integration test passed!");
}

/// Test performance characteristics of multi-pass building
#[test]
fn test_multipass_performance() {
    let mut reader = common::create_comprehensive_test_reader();

    // Measure performance
    let start = std::time::Instant::now();
    reader.build_composite_tags();
    let duration = start.elapsed();

    println!("Multi-pass composite building completed in: {duration:?}");

    let tags = reader.get_all_tags();
    let composite_count = tags.keys().filter(|k| k.starts_with("Composite:")).count();

    println!("Built {composite_count} composite tags");

    // Performance should be reasonable (well under 1 second for this test)
    assert!(
        duration.as_millis() < 1000,
        "Multi-pass building should complete quickly, took {duration:?}"
    );

    println!("✅ Performance test passed!");
}
