//! Integration tests for CLI ExifTool compatibility features
//!
//! These tests verify that our CLI correctly handles ExifTool-compatible flags
//! and edge cases in argument parsing.

use std::process::Command;

/// Helper function to run the exif-oxide binary with given arguments.
///
/// Uses the harness-built binary (CARGO_BIN_EXE) instead of `cargo run`:
/// a nested `cargo run` carries different feature flags than `cargo t`, so it
/// used to REBUILD target/debug/exif-oxide mid-test-run and race every other
/// test that spawns the binary.
/// The child does not inherit `RUST_LOG`, so tracing output never lands in the
/// stderr these tests compare exactly.
fn run_exif_oxide(args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_exif-oxide"));
    cmd.args(args).env_remove("RUST_LOG");
    cmd.output().expect("Failed to execute exif-oxide")
}

/// Helper function to run exif-oxide and capture just stdout
fn run_exif_oxide_stdout(args: &[&str]) -> String {
    let output = run_exif_oxide(args);
    String::from_utf8(output.stdout).expect("Invalid UTF-8 in stdout")
}

#[test]
fn test_version_flag_exiftool_style() {
    // Test -ver flag (ExifTool compatibility)
    let output = run_exif_oxide_stdout(&["-ver"]);

    // ExifTool's `-ver` prints only its version: `exiftool -ver` -> "13.59"
    assert_eq!(output, format!("{}\n", exif_oxide::EXIFTOOL_VERSION));
}

#[test]
fn test_version_flag_standard_style() {
    // Test --version flag (standard Unix style)
    let output = run_exif_oxide_stdout(&["--version"]);

    // Standard Unix style: app name and crate version on one line
    assert_eq!(
        output,
        format!("exif-oxide {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn test_help_contains_compatibility_info() {
    // Test that --help shows ExifTool compatibility information
    let output = run_exif_oxide_stdout(&["--help"]);

    // Should contain ExifTool compatibility section
    assert!(output.contains("EXIFTOOL COMPATIBILITY"));
    assert!(output.contains("-ver"));
    assert!(output.contains("-j -json -struct -G"));
    assert!(output.contains("no-ops"));
}

#[test]
fn test_compatibility_flags_ignored() {
    // Test that -j, -struct, -G flags are ignored and don't cause errors
    // We need a test image file for this, so let's create a minimal test
    let test_file = "/tmp/test_nonexistent.jpg";

    let output = run_exif_oxide(&[test_file, "-j", "-struct", "-G", "-FNumber"]);

    // Should not fail due to the compatibility flags
    // The error should be about the missing file, not invalid flags
    // ExifTool prints exactly this for the same argv
    // (`exiftool /tmp/test_nonexistent.jpg -j -struct -G -FNumber`).
    let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");
    assert_eq!(stderr, format!("Error: File not found - {test_file}\n"));
}

#[test]
#[ignore = "RED: exif-oxide exits 0 on a missing file; ExifTool exits 1 (_todo/20261124-P2-cli-exit-status-and-no-file-output.md)"]
fn test_missing_file_exit_status_matches_exiftool() {
    // `exiftool /tmp/test_nonexistent.jpg` exits 1.
    let output = run_exif_oxide(&["/tmp/test_nonexistent.jpg"]);
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn test_short_invalid_filters_error() {
    // Short args that are neither ExifTool options nor wildcards cause errors.
    // (`-a` is ExifTool's -duplicates flag, exiftool:874, so it is no longer
    // rejected; `-z` matches nothing.)
    let test_file = "/tmp/test_nonexistent.jpg";

    let output = run_exif_oxide(&[test_file, "-z"]);

    // Should fail due to the short invalid flag
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");
    assert!(stderr.contains("Unknown option -z"));
}

#[test]
fn test_mixed_compatibility_and_valid_flags() {
    // Test mixing compatibility flags with valid tag filters
    let test_file = "/tmp/test_nonexistent.jpg";

    let output = run_exif_oxide(&[
        test_file,
        "-j",            // compatibility flag (ignored)
        "-FNumber",      // valid tag filter
        "-struct",       // compatibility flag (ignored)
        "-G",            // compatibility flag (ignored)
        "-Orientation#", // valid numeric tag filter
    ]);

    // Should not fail due to the compatibility flags
    // ExifTool prints exactly this for the same argv
    // (`exiftool /tmp/test_nonexistent.jpg -j -FNumber -struct -G -Orientation#`).
    let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");
    assert_eq!(stderr, format!("Error: File not found - {test_file}\n"));
}

#[test]
fn test_debug_logging_for_compatibility_flags() {
    // Test that debug logging shows ignored flags when RUST_LOG=debug
    let test_file = "/tmp/test_nonexistent.jpg";

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_exif-oxide"));
    cmd.args([test_file, "-j", "-struct", "-G"]);
    cmd.env("RUST_LOG", "debug");

    let output = cmd.output().expect("Failed to execute exif-oxide");
    let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");

    // Debug logging shows the raw arguments and the parsed command
    assert!(stderr.contains("CLI args received"), "{stderr}");
    assert!(stderr.contains("Parsed command"), "{stderr}");
}

#[test]
fn test_short_invalid_filters_exit_with_error() {
    // Test that short invalid filters cause immediate error exit
    let test_file = "/tmp/test_nonexistent.jpg";

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_exif-oxide"));
    cmd.args([test_file, "-xy"]);

    let output = cmd.output().expect("Failed to execute exif-oxide");
    let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");

    // Should contain error message about unknown option
    assert!(stderr.contains("Unknown option -xy"));
    assert!(!output.status.success());
}

/// What ExifTool prints, on stdout with exit status 0, when no file is given
/// (`third-party/exiftool/exiftool`, `third-party/exiftool/exiftool -j -struct -G`).
/// ExifTool first runs `perldoc` on itself (its `# print help` block) and
/// prints these two lines only when that fails; where perldoc works it prints
/// its manual instead. exif-oxide is not a Perl script with POD, so the same
/// logic takes the failure branch: these lines are the faithful output.
const EXIFTOOL_NO_FILE_STDOUT: &str =
    "Syntax:  exiftool [OPTIONS] FILE\n\nConsult the exiftool documentation for a full list of options.\n";

#[test]
#[ignore = "RED: exif-oxide exits 2 with a clap error; ExifTool prints its syntax line and exits 0 (_todo/20261124-P2-cli-exit-status-and-no-file-output.md)"]
fn test_no_args_shows_error() {
    let output = run_exif_oxide(&[]);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        EXIFTOOL_NO_FILE_STDOUT
    );
    assert!(output.stderr.is_empty());
    assert!(output.status.success());
}

#[test]
#[ignore = "RED: exif-oxide exits 1 with \"Error: No files specified\"; ExifTool prints its syntax line and exits 0 (_todo/20261124-P2-cli-exit-status-and-no-file-output.md)"]
fn test_only_compatibility_flags_shows_error() {
    let output = run_exif_oxide(&["-j", "-struct", "-G"]);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        EXIFTOOL_NO_FILE_STDOUT
    );
    assert!(output.stderr.is_empty());
    assert!(output.status.success());
}

#[test]
fn test_invalid_short_flags_show_unknown_option_error() {
    // Test that running with invalid short flags shows "Unknown option" error
    let output = run_exif_oxide(&["-y"]);

    let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");
    assert!(stderr.contains("Unknown option -y"));
    assert!(!output.status.success());
}

#[test]
fn test_version_flags_exit_successfully() {
    // Test that version flags exit with success code
    let output_ver = run_exif_oxide(&["-ver"]);
    assert!(output_ver.status.success());

    let output_version = run_exif_oxide(&["--version"]);
    assert!(output_version.status.success());
}

#[test]
fn test_help_flag_exits_successfully() {
    // Test that --help exits with success code
    let output = run_exif_oxide(&["--help"]);
    assert!(output.status.success());

    let stdout = String::from_utf8(output.stdout).expect("Invalid UTF-8");
    assert!(stdout.contains("Usage:"));
    assert!(stdout.contains("Options:"));
}

#[cfg(test)]
mod edge_cases {
    use super::*;

    #[test]
    fn test_version_flag_with_other_args() {
        // -ver prints the version first, and any files on the command line are
        // still processed afterwards - matching ExifTool. Probed (ExifTool
        // 13.59): `exiftool -ver missing.jpg` prints "13.59" on stdout AND
        // "Error: File not found - missing.jpg" on stderr (exiftool:779-793
        // runs -ver inside the normal command loop).
        let output = run_exif_oxide_stdout(&["-ver", "image.jpg", "-FNumber"]);

        let first_line = output.lines().next().expect("version line");
        assert!(
            first_line
                .split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
            "first line must be the bare version number, got {first_line:?}"
        );
    }

    #[test]
    fn test_compatibility_flags_case_sensitivity() {
        // ExifTool matches most options case-insensitively (`my $a = lc $_`,
        // exiftool:696): -STRUCT and -J are the same flags as -struct and -j
        // (`/^(-)?struct$/i` exiftool:1294, `/^(csv|j(son)?)...$/i` :940).
        let test_file = "/tmp/test_nonexistent.jpg";

        let output = run_exif_oxide(&[test_file, "-STRUCT"]);
        let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");
        assert!(stderr.contains("File not found"));
        assert!(!stderr.contains("Unknown option"));

        let output2 = run_exif_oxide(&[test_file, "-J"]);
        let stderr2 = String::from_utf8(output2.stderr).expect("Invalid UTF-8");
        assert!(stderr2.contains("File not found"));
        assert!(!stderr2.contains("Unknown option"));
    }

    #[test]
    fn test_exactly_three_char_filter_valid() {
        // Test that exactly 3-character filters are valid (not rejected as short)
        let test_file = "/tmp/test_nonexistent.jpg";

        let output = run_exif_oxide(&[test_file, "-GPS"]);
        let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");

        // Should work fine - GPS is a valid 3-character filter
        assert!(stderr.contains("File not found"));
        assert!(!stderr.contains("invalid"));
    }

    #[test]
    fn test_two_char_filter_rejected() {
        // Test that exactly 2-character filters cause errors
        let test_file = "/tmp/test_nonexistent.jpg";

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_exif-oxide"));
        cmd.args([test_file, "-AB"]);

        let output = cmd.output().expect("Failed to execute exif-oxide");
        let stderr = String::from_utf8(output.stderr).expect("Invalid UTF-8");

        // Should contain error message about unknown option
        assert!(stderr.contains("Unknown option -AB"));
        assert!(!output.status.success());
    }
}
