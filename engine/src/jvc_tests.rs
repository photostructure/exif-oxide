//! JVC.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes hold the values corpus files don't, read by both and compared.

use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, Entry};

/// A JVC JPEG with these JVC::Main entries.
fn jvc_jpeg(entries: &[Entry]) -> Vec<u8> {
    jpeg_from("JVC", "GR-DV700", &[], |start| {
        [b"JVC ", &ifd(start + 4, entries)[..]].concat()
    })
}

#[test]
fn main_tags_match_perl() {
    let versions = |value: &[u8]| jvc_jpeg(&[(2, 7, value.to_vec()), (3, 3, u16s(&[1]))]);
    check_files(&[
        (
            "versions",
            versions(b"1.23 \0\0 4.56\0A b\0 \0"),
            "\"MakerNotes:CPUVersions\": \"1.23,  4.56, A b\"",
        ),
        (
            "one version",
            versions(b"1.23"),
            "\"MakerNotes:CPUVersions\": 1.23",
        ),
        (
            "no versions",
            versions(b" \0 \0"),
            "\"MakerNotes:CPUVersions\": \"\"",
        ),
        (
            "quality",
            versions(b"1.23"),
            "\"MakerNotes:Quality\": \"Normal\"",
        ),
        (
            "unknown quality",
            jvc_jpeg(&[(3, 3, u16s(&[7]))]),
            "\"MakerNotes:Quality\": \"Unknown (7)\"",
        ),
    ]);
}

// ProcessJVCText: values of 3 and 4 characters, a line feed in one, unknown
// tags, and the same tag twice.
#[test]
fn text_notes_match_perl() {
    let text = |note: &[u8]| jpeg_from("Victor", "GC-QX3HD", &[], |_| note.to_vec());
    let quality = "\"MakerNotes:Quality\": \"Fine\"";
    check_files(&[
        (
            "tags",
            text(b"VER:0200QTY:STNDSIZ:1ABC\0\0"),
            "\"MakerNotes:Quality\": \"Normal\"",
        ),
        (
            "version",
            text(b"VER:0200QTY:STNDSIZ:1ABC\0\0"),
            "\"MakerNotes:MakerNoteVersion\": \"0200\"",
        ),
        (
            "three characters",
            text(b"VER:0200QTY:STD"),
            "\"MakerNotes:Quality\": \"Normal\"",
        ),
        (
            "two characters",
            text(b"VER:0200QTY:ST"),
            "MakerNoteVersion",
        ),
        ("line feed", text(b"VER:1\n00 QTY:FINE"), quality),
        ("twice", text(b"VER:0200QTY:STNDQTY:FINE"), quality),
        (
            "unknown quality",
            text(b"VER:0200QTY:ABCD"),
            "\"MakerNotes:Quality\": \"Unknown (ABCD)\"",
        ),
        ("no version", text(b"VER:"), "\"EXIF:Make\""),
    ]);
}
