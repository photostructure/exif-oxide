//! Classic-argv conformance with ExifTool's option handling.
//!
//! These tests are deliberately asset-free (they build their own temp files)
//! and carry no feature gate so CI always runs them.
//!
//! The consumer contract they protect is exiftool-vendored.js:
//! - `VersionTask.ts:7` requires `-ver` output to match
//!   `/^\d{1,3}\.\d{1,3}(?:\.\d{1,3})?$/`.
//! - `ReadTask.ts` sends option/value pairs (`-api <val>`, `-use MWG`, ...)
//!   that must never be mistaken for file paths: a phantom JSON entry with
//!   `SourceFile: "Filter=..."` makes ReadTask throw
//!   (`ReadTask.ts:192-197` rejects unexpected SourceFile values).

use std::io::Write;
use std::process::Command;

fn exif_oxide() -> Command {
    Command::new(env!("CARGO_BIN_EXE_exif-oxide"))
}

/// Create a temp file with unrecognizable content; extraction may fail, but
/// the JSON array must still contain exactly one entry for this path.
fn scratch_file() -> tempfile::NamedTempFile {
    let mut f = tempfile::NamedTempFile::new().expect("create temp file");
    f.write_all(&[0x00, 0x01, 0x02, 0x03])
        .expect("write temp file");
    f
}

/// `-ver` must print the emulated ExifTool version, not the crate version.
/// ExifTool: exiftool:14 (`my $version = '13.59';`), printed at exiftool:779-793.
#[test]
fn test_ver_prints_exiftool_version_constant() {
    let out = exif_oxide().arg("-ver").output().expect("run -ver");
    assert!(out.status.success(), "-ver must exit 0");
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
    assert_eq!(
        stdout,
        format!("{}\n", exif_oxide::EXIFTOOL_VERSION),
        "-ver must print the ExifTool compatibility version"
    );
    // exiftool-vendored.js VersionTask.ts:7
    let version = stdout.trim();
    let parts: Vec<&str> = version.split('.').collect();
    assert!(
        (2..=3).contains(&parts.len())
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit())),
        "-ver output {version:?} must match VersionTask's /^\\d{{1,3}}\\.\\d{{1,3}}(?:\\.\\d{{1,3}})?$/"
    );
}

/// Option values (the exiftool-vendored.js default ReadTask payload) must not
/// be treated as file paths. ExifTool skips option values via %optArgs
/// (exiftool:260-300).
#[test]
fn test_option_values_do_not_become_files() {
    let f = scratch_file();
    let path = f.path().to_str().unwrap().to_string();
    // Subset of the real ReadTask payload (ReadTask.ts:118-158), stdin framing aside.
    let out = exif_oxide()
        .args([
            "-json",
            "-fast",
            "-api",
            "Filter=if (Image::ExifTool::IsUTF8(\\$_) < 0) { }",
            "-api",
            "struct=1",
            "-use",
            "MWG",
            "-api",
            "keepUTCTime",
            "-all",
            &path,
            "-ignoreMinorErrors",
        ])
        .output()
        .expect("run exif-oxide");
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
    let json: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout must be JSON ({e}): {stdout:?}"));
    let entries = json.as_array().expect("JSON array");
    assert_eq!(
        entries.len(),
        1,
        "exactly one entry (option values must not become phantom files): {json}"
    );
    assert_eq!(
        entries[0]["SourceFile"].as_str(),
        Some(path.as_str()),
        "SourceFile must echo the requested path"
    );
}

/// ExifTool flags the consumer sends (or that -G-mode emulation promises to
/// tolerate) are accepted as no-ops instead of "Unknown option" exits.
#[test]
fn test_compat_flags_accepted_as_noops() {
    let f = scratch_file();
    let path = f.path().to_str().unwrap().to_string();
    let out = exif_oxide()
        .args([
            "-j",
            "-json",
            "-G",
            "-G1",
            "-g",
            "-struct",
            "-q",
            "-a",
            "-e",
            "-m",
            "-ignoreMinorErrors",
            "-fast",
            "-fast2",
            "-duplicates",
            "-all",
            &path,
        ])
        .output()
        .expect("run exif-oxide");
    assert!(
        out.status.success(),
        "compat flags must not be rejected; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).expect("JSON stdout");
    assert_eq!(json.as_array().expect("array").len(), 1);
}

/// `-x TAG` (exclusion) is accepted and ignored in M1a (decision 5,
/// _todo/20260830-P1-stay-open-m1a.md); its value must not become a file.
#[test]
fn test_exclude_value_consumed() {
    let f = scratch_file();
    let path = f.path().to_str().unwrap().to_string();
    let out = exif_oxide()
        .args(["-x", "Composite:ImageSize", "-all", &path])
        .output()
        .expect("run exif-oxide");
    assert!(out.status.success());
    let json: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).expect("JSON stdout");
    let entries = json.as_array().expect("array");
    assert_eq!(entries.len(), 1, "-x value must not become a file: {json}");
    assert_eq!(entries[0]["SourceFile"].as_str(), Some(path.as_str()));
}

/// The unknown-option guard must survive the option table: short junk that is
/// neither an option nor a wildcard still fails loudly (classic mode).
#[test]
fn test_unknown_short_option_still_rejected() {
    let f = scratch_file();
    let path = f.path().to_str().unwrap().to_string();
    let out = exif_oxide()
        .args(["-zz", &path])
        .output()
        .expect("run exif-oxide");
    assert!(!out.status.success(), "-zz must be rejected");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Unknown option -zz"),
        "stderr must name the option: {stderr:?}"
    );
}

// ---- T2: JSON error/warning contract (ExifTool -G output emulation) --------

/// An existing-but-unparseable file yields one JSON entry whose error lives
/// under the `ExifTool:Error` key - never a lowercase `errors` array, which is
/// invisible to the consumer (ReadTask.ts:111 overwrites `tags.errors`;
/// ErrorsAndWarnings.ts:22-29 reads only `Error`/`Warning` tag keys).
///
/// Probed (vendored ExifTool 13.59): `exiftool -j -struct -G unknown.bin` =>
/// `"ExifTool:Error": "Unknown file type"` right after ExifTool:ExifToolVersion
/// (JSON key naming: exiftool:2949 `$allGroup ? "$group:$tagName" : $tagName`).
#[test]
fn test_unparseable_file_uses_exiftool_error_key() {
    let f = scratch_file();
    let path = f.path().to_str().unwrap().to_string();
    let out = exif_oxide()
        .args(["-all", &path])
        .output()
        .expect("run exif-oxide");
    let json: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).expect("JSON stdout");
    let entries = json.as_array().expect("array");
    assert_eq!(entries.len(), 1);
    let obj = entries[0].as_object().expect("object");
    assert_eq!(obj["SourceFile"].as_str(), Some(path.as_str()));
    assert!(
        obj.get("ExifTool:Error").is_some_and(|v| v.is_string()),
        "entry must carry ExifTool:Error: {json}"
    );
    assert!(
        !obj.contains_key("errors"),
        "lowercase 'errors' key must not be serialized: {json}"
    );
}

/// A missing file produces a stderr line and NO JSON entry.
///
/// Probed (vendored ExifTool 13.59): `exiftool -j /nonexistent-file.jpg` =>
/// stdout empty, stderr `Error: File not found - /nonexistent-file.jpg`
/// (exiftool:2312-2318). The consumer surfaces that stderr line as the task
/// error (ExifToolTask.ts:59-71). Classic-mode exit code stays 0 (decision 6:
/// deferred; batch-cluster ignores exit codes).
#[test]
fn test_missing_file_stderr_and_no_json_entry() {
    let out = exif_oxide()
        .args(["-all", "/nonexistent-dir/nonexistent-file.jpg"])
        .output()
        .expect("run exif-oxide");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Error: File not found - /nonexistent-dir/nonexistent-file.jpg"),
        "stderr must carry the ExifTool-style line: {stderr:?}"
    );
    assert!(
        stdout.trim().is_empty(),
        "no JSON output when every file is missing (ExifTool prints nothing): {stdout:?}"
    );
}

/// Successful parses must not carry invented `System:*DetectionStatus` or
/// `Warning:Xxx` multi-keys - errors/warnings appear ONLY as
/// `ExifTool:Error`/`ExifTool:Warning` (decision 3,
/// _todo/20260830-P1-stay-open-m1a.md).
#[test]
fn test_no_invented_system_or_warning_keys() {
    // A minimal valid GIF exercises the format-processing path that used to
    // insert System:GifDetectionStatus.
    let mut f = tempfile::Builder::new()
        .suffix(".gif")
        .tempfile()
        .expect("create temp gif");
    // GIF89a, 1x1 logical screen, no color map.
    f.write_all(b"GIF89a\x01\x00\x01\x00\x00\x00\x00")
        .expect("write gif");
    let path = f.path().to_str().unwrap().to_string();

    let out = exif_oxide()
        .args(["-all", &path])
        .output()
        .expect("run exif-oxide");
    let json: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).expect("JSON stdout");
    let entries = json.as_array().expect("array");
    assert_eq!(entries.len(), 1);
    let obj = entries[0].as_object().expect("object");
    let bad: Vec<&String> = obj
        .keys()
        .filter(|k| k.starts_with("System:") || k.starts_with("Warning:"))
        .collect();
    assert!(
        bad.is_empty(),
        "no invented System:/Warning: keys allowed, found {bad:?} in {json}"
    );
}

/// The ExifTool:ExifToolVersion JSON value is the emulated ExifTool version
/// constant (decision 2), not the crate version, written as a JSON number like
/// ExifTool's.
#[test]
fn test_exiftool_version_json_value() {
    let mut f = tempfile::Builder::new()
        .suffix(".gif")
        .tempfile()
        .expect("create temp gif");
    f.write_all(b"GIF89a\x01\x00\x01\x00\x00\x00\x00")
        .expect("write gif");
    let path = f.path().to_str().unwrap().to_string();

    let out = exif_oxide()
        .args([path.as_str()])
        .output()
        .expect("run exif-oxide");
    let json: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.stdout).unwrap()).expect("JSON stdout");
    assert_eq!(
        json[0]["ExifTool:ExifToolVersion"].to_string(),
        exif_oxide::EXIFTOOL_VERSION,
        "ExifToolVersion must report the emulated ExifTool version"
    );
}
