//! ExifTool compatibility module
//!
//! This module compares an engine's output (exif-oxide, or another binary under
//! test) with the vendored ExifTool's, for the compatibility gate and the
//! `compare-with-exiftool` tool.
//!
//! Key features:
//! - Exact comparison, number tokens included (`parse_json_exact`)
//! - Structured difference reporting
//! - Support for group-based filtering (File:, EXIF:, etc.)

pub mod comparison;
pub mod filtering;
pub mod gate;
pub mod known_gaps;
pub mod normalization;
pub mod reporting;

pub use comparison::*;
pub use filtering::*;
pub use known_gaps::*;
pub use normalization::*;
pub use reporting::*;

use serde_json::Value;
use std::collections::HashMap;

/// Load supported tags from the configuration file
pub fn load_supported_tags() -> Vec<String> {
    const CONFIG_JSON: &str = include_str!("../../config/supported_tags.json");
    serde_json::from_str(CONFIG_JSON).expect("Failed to parse supported_tags.json")
}

/// Tags whose values depend on filesystem state at read time, not file
/// content, so a committed snapshot of them can never be stably compared.
/// Inode ctime changes on every checkout, sync, or copy; mtime is the checkout
/// time for third-party/exiftool/t/images (exif-oxide reads Canon.jpg's
/// FileModifyDate as the checkout date, the snapshot holds 2025:09:04);
/// atime changes on every read; FileCreateDate (macOS and Windows) is the
/// checkout time too.
const VOLATILE_TAGS: &[&str] = &[
    "File:FileAccessDate",
    "File:FileCreateDate",
    "File:FileInodeChangeDate",
    "File:FileModifyDate",
];

/// `data` without [`VOLATILE_TAGS`].
pub fn without_volatile_tags(data: &Value) -> Value {
    let mut data = data.clone();
    if let Some(obj) = data.as_object_mut() {
        for tag in VOLATILE_TAGS {
            obj.remove(*tag);
        }
    }
    data
}

/// Filter JSON object to only include supported tags
/// Handles group-prefixed tag names from supported_tags.json
pub fn filter_to_supported_tags(data: &Value) -> Value {
    if let Some(obj) = data.as_object() {
        let supported_tags = load_supported_tags();
        let supported_tag_refs: Vec<&str> = supported_tags.iter().map(|s| s.as_str()).collect();

        let filtered: HashMap<String, Value> = obj
            .iter()
            .filter(|(key, _)| {
                // Always include SourceFile
                if key.as_str() == "SourceFile" {
                    return true;
                }

                if VOLATILE_TAGS.contains(&key.as_str()) {
                    return false;
                }

                // Check if the full group:tag key is in the supported list
                supported_tag_refs.contains(&key.as_str())
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        serde_json::to_value(filtered).unwrap()
    } else {
        data.clone()
    }
}

/// Filter JSON object to only include tags from specific groups
/// Groups should be specified with colon (e.g., "File:", "EXIF:", "MakerNotes:")
pub fn filter_to_groups(data: &Value, groups: &[&str]) -> Value {
    if let Some(obj) = data.as_object() {
        let filtered: HashMap<String, Value> = obj
            .iter()
            .filter(|(key, _)| {
                // Always include SourceFile regardless of group filtering
                if key.as_str() == "SourceFile" {
                    return true;
                }

                // Check if key starts with any of the specified groups
                groups.iter().any(|group| key.starts_with(group))
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        serde_json::to_value(filtered).unwrap()
    } else {
        data.clone()
    }
}

/// Filter JSON object to only include specific tags by name
/// Tags should be specified as full tag names (e.g., "Composite:Lens", "EXIF:Make")
pub fn filter_to_custom_tags(data: &Value, tags: &[&str]) -> Value {
    if let Some(obj) = data.as_object() {
        let filtered: HashMap<String, Value> = obj
            .iter()
            .filter(|(key, _)| {
                // Always include SourceFile regardless of tag filtering
                if key.as_str() == "SourceFile" {
                    return true;
                }

                if VOLATILE_TAGS.contains(&key.as_str()) {
                    return false;
                }

                // Check if key matches any of the specified tags exactly
                tags.contains(&key.as_str())
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        serde_json::to_value(filtered).unwrap()
    } else {
        data.clone()
    }
}

/// The ExifTool every oracle comparison runs: the vendored
/// `third-party/exiftool/exiftool`, version [`crate::EXIFTOOL_VERSION`]
/// (`tools/generate_exiftool_json.sh` uses the same executable for snapshots).
/// Never run `exiftool` from PATH: it is usually a different release, so a
/// comparison against it measures the wrong oracle.
pub const VENDORED_EXIFTOOL: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/third-party/exiftool/exiftool");

/// The argv every committed snapshot records (`tools/generate_exiftool_json.sh`
/// writes it into each snapshot): the literal `exiftool -j -struct -G` that
/// docs/TRUST-EXIFTOOL.md names as the output contract. Live comparisons
/// (`run_exiftool`, `compare-with-exiftool`) use it too.
pub const ORACLE_ARGV: &[&str] = &["-j", "-struct", "-G"];

/// Run `engine` (the vendored ExifTool, or the exif-oxide binary under test)
/// with `argv` on one file and return its JSON object, with number tokens kept
/// as written (see [`parse_json_exact`]).
pub fn run_engine(engine: &str, argv: &[&str], file_path: &str) -> Result<Value, String> {
    let output = std::process::Command::new(engine)
        .args(argv)
        .arg(file_path)
        .output()
        .map_err(|e| format!("failed to run {engine}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{engine} exited with {} on {file_path}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| format!("{engine} printed non-UTF-8 JSON for {file_path}: {e}"))?;
    let json = parse_json_exact(&stdout)
        .map_err(|e| format!("{engine} printed invalid JSON for {file_path}: {e}"))?;
    match json.as_array().map(Vec::as_slice) {
        Some([object]) => Ok(object.clone()),
        _ => Err(format!(
            "{engine} printed {json} for {file_path}, not a one-element array"
        )),
    }
}

/// Run the vendored ExifTool on one file.
pub fn run_exiftool(file_path: &str) -> Result<Value, String> {
    run_engine(VENDORED_EXIFTOOL, ORACLE_ARGV, file_path)
}
