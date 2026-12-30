//! EXIF directory-walk regressions, checked against the vendored ExifTool.
//!
//! Each test runs `third-party/exiftool/exiftool -j -struct -G` (the pinned
//! 13.59, not whatever `exiftool` is on PATH) and the exif-oxide binary with
//! the same arguments, then compares only the named keys, so each regression is
//! pinned even where the compat gate allowlists other keys of the same file.

#![cfg(feature = "integration-tests")]

use serde_json::{Map, Value};
use std::io::Write;
use std::process::{Command, Stdio};

const VENDORED_EXIFTOOL: &str = "third-party/exiftool/exiftool";

/// Run `program -j -struct -G <requests> <path>` and return its one JSON object.
fn first_object_with_requests(program: &str, requests: &[&str], path: &str) -> Map<String, Value> {
    let output = Command::new(program)
        .args(["-j", "-struct", "-G"])
        .args(requests)
        .arg(path)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {program}: {e}"));
    parse_first_object(program, path, &output.stdout)
}

fn first_object(program: &str, path: &str) -> Map<String, Value> {
    first_object_with_requests(program, &[], path)
}

fn parse_first_object(program: &str, path: &str, stdout: &[u8]) -> Map<String, Value> {
    let parsed: Value = serde_json::from_slice(stdout).unwrap_or_else(|e| {
        panic!(
            "{program} {path}: stdout is not JSON ({e}): {}",
            String::from_utf8_lossy(stdout)
        )
    });
    match parsed {
        Value::Array(mut items) if items.len() == 1 => match items.remove(0) {
            Value::Object(map) => map,
            other => panic!("{program} {path}: expected an object, got {other}"),
        },
        other => panic!("{program} {path}: expected a one-element array, got {other}"),
    }
}

/// Assert that exif-oxide and vendored ExifTool agree on each key for `path`,
/// including agreeing that a key is absent.
fn assert_keys_match_vendored(path: &str, keys: &[&str]) {
    let expected = first_object(VENDORED_EXIFTOOL, path);
    let actual = first_object(env!("CARGO_BIN_EXE_exif-oxide"), path);
    for key in keys {
        assert_eq!(
            actual.get(*key),
            expected.get(*key),
            "{path}: {key} differs from vendored ExifTool (left: exif-oxide, right: ExifTool)"
        );
    }
}

/// Standard EXIF directories (IFD0, IFD1, GPS) use ProcessExif in ExifTool
/// (`$$tagTablePtr{PROCESS_PROC} || \&Image::ExifTool::Exif::ProcessExif` in
/// ExifTool.pm ProcessDirectory), and ExifTool warns about none of these files.
/// exif-oxide used to detour through a registry processor that always returned
/// Err, then emitted "Processor EXIF::BinaryData failed: ..." on each of them.
#[test]
fn no_spurious_processor_warning_across_formats() {
    for path in [
        "test-images/apple/iphone_5s_01.jpg",
        "test-images/canon/eos_1ds_mark_ii.jpg",
        "test-images/canon/eos_5d_mark_iv.cr2",
        "test-images/nikon/d3500_01.jpg",
        "test-images/nikon/d3500.nef",
        "test-images/olympus/e_m10_mk_iii_01.orf",
        "test-images/panasonic/dc-g9m2.rw2",
        "test-images/pentax/k_1_mk_ii.dng",
        "test-images/samsung/sgh_t999.jpg",
        "test-images/sony/a7cr_01.jpg",
        "test-images/example.tiff",
    ] {
        assert_keys_match_vendored(path, &["ExifTool:Warning"]);
    }
}

/// ExifTool keys its PROCESSED map on `DirStart + DataPos + Base + $$self{BASE}`
/// (ExifTool.pm ProcessDirectory), adding the JPEG's TIFF-header offset once.
/// exif-oxide added it twice for subdirectories reached through a pointer tag,
/// so on this file InteropIFD's address collided with IFD1's, IFD1 was skipped
/// as a cycle, and its tags (Compression, ThumbnailOffset, ThumbnailLength)
/// were lost.
#[test]
fn ifd1_not_mistaken_for_a_revisited_interop_ifd() {
    assert_keys_match_vendored(
        "test-images/google/pixel_01.jpg",
        &[
            "ExifTool:Warning",
            "EXIF:Compression",
            "EXIF:ThumbnailOffset",
            "EXIF:ThumbnailLength",
        ],
    );
}

/// A JPEG whose GPS pointer targets the InteropIFD (written by Windows Phone 7.5).
/// ExifTool warns "GPS pointer references previous InteropIFD directory" and still
/// processes the GPS directory; for any other revisit it stops.
/// ExifTool: lib/Image/ExifTool.pm ProcessDirectory
fn gps_pointer_to_interop_ifd_jpeg() -> Vec<u8> {
    fn entry(tag: u16, format: u16, count: u32, value: [u8; 4]) -> Vec<u8> {
        let mut e = Vec::with_capacity(12);
        e.extend_from_slice(&tag.to_le_bytes());
        e.extend_from_slice(&format.to_le_bytes());
        e.extend_from_slice(&count.to_le_bytes());
        e.extend_from_slice(&value);
        e
    }
    const SHARED_IFD: u32 = 74;
    let mut tiff = b"II*\0".to_vec();
    tiff.extend_from_slice(&8u32.to_le_bytes());
    // IFD0 at 8: Make, ExifOffset, GPSInfo (GPS points at the InteropIFD)
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend(entry(0x010F, 2, 5, 50u32.to_le_bytes()));
    tiff.extend(entry(0x8769, 4, 1, 56u32.to_le_bytes()));
    tiff.extend(entry(0x8825, 4, 1, SHARED_IFD.to_le_bytes()));
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(b"Test\0\0"); // Make value at 50, padded to 56
                                         // ExifIFD at 56: InteropOffset
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend(entry(0xA005, 4, 1, SHARED_IFD.to_le_bytes()));
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), SHARED_IFD as usize);
    // Shared IFD at 74: read as InteropIFD first, then as GPS
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend(entry(0x0000, 1, 4, [2, 2, 0, 0])); // GPSVersionID
    tiff.extend(entry(0x0001, 2, 2, *b"N\0\0\0")); // InteropIndex / GPSLatitudeRef
    tiff.extend_from_slice(&0u32.to_le_bytes());

    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend(tiff);
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    jpeg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    jpeg.extend(app1);
    jpeg.extend_from_slice(&[0xFF, 0xD9]);
    jpeg
}

#[test]
fn gps_pointer_to_interop_ifd_is_still_processed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("gps_interop.jpg");
    std::fs::write(&path, gps_pointer_to_interop_ifd_jpeg()).expect("write fixture");
    assert_keys_match_vendored(
        path.to_str().expect("utf-8 temp path"),
        &["ExifTool:Warning", "EXIF:GPSLatitudeRef"],
    );
}

/// Run one `-stay_open` command (`-j -struct -G <requests> <path>`) and return
/// the JSON object it printed before the `{ready}` marker.
fn stay_open_first_object(program: &str, requests: &[&str], path: &str) -> Map<String, Value> {
    let mut command = vec!["-j", "-struct", "-G"];
    command.extend_from_slice(requests);
    command.push(path);
    let mut stdin_text = command.join("\n");
    stdin_text.push_str("\n-execute\n-stay_open\nFalse\n");

    let mut child = Command::new(program)
        .args(["-stay_open", "True", "-@", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("failed to spawn {program}: {e}"));
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(stdin_text.as_bytes())
        .expect("write stay_open commands");
    let output = child.wait_with_output().expect("wait for stay_open exit");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (json, _) = stdout
        .split_once("{ready}")
        .unwrap_or_else(|| panic!("{program}: no {{ready}} marker in {stdout}"));
    parse_first_object(program, path, json.as_bytes())
}

/// ExifTool stores its version with `FoundTag('ExifToolVersion', ...)` at the
/// start of ExtractInfo (lib/Image/ExifTool.pm), so it is an ordinary tag in
/// the ExifTool group: `-G` names it `ExifTool:ExifToolVersion`, its JSON value
/// is the number 13.59, and tag requests select it like any other tag.
/// exif-oxide emitted a bare `"ExifToolVersion": "13.59"` string, and only for
/// unfiltered or `-all` requests.
#[test]
fn exiftool_version_matches_vendored_for_each_request() {
    let path = "test-images/canon/eos_1ds_mark_ii.jpg";
    let keys = ["ExifTool:ExifToolVersion", "ExifToolVersion"];
    for requests in [
        &[][..],
        &["-all"],
        &["-all#"],
        &["-*"],
        &["-*:all"],
        &["-ExifTool:all"],
        &["-1ExifTool:all"],
        &["-1ExifTool:ExifToolVersion"],
        &["-ExifToolVersion"],
        &["-ExifToolVersion#"],
        &["-*Version*"],
        &["-FileSize"],
        &["-EXIF:all"],
    ] {
        let expected = first_object_with_requests(VENDORED_EXIFTOOL, requests, path);
        let actual = first_object_with_requests(env!("CARGO_BIN_EXE_exif-oxide"), requests, path);
        let expected_stay_open = stay_open_first_object(VENDORED_EXIFTOOL, requests, path);
        let actual_stay_open =
            stay_open_first_object(env!("CARGO_BIN_EXE_exif-oxide"), requests, path);
        for key in keys {
            assert_eq!(
                actual.get(key),
                expected.get(key),
                "{requests:?}: {key} differs from vendored ExifTool (left: exif-oxide, right: ExifTool)"
            );
            assert_eq!(
                actual_stay_open.get(key),
                expected_stay_open.get(key),
                "-stay_open {requests:?}: {key} differs from vendored ExifTool (left: exif-oxide, right: ExifTool)"
            );
        }
    }
}
