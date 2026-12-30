//! Casio.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes and QVCI segment hold the values corpus files don't, read by both
//! and compared.

use crate::flashpix_tests::jpeg_in;
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A Casio JPEG with these Casio::Main entries.
fn casio(model: &str, entries: &[Entry]) -> Vec<u8> {
    jpeg_from("CASIO", model, &[], |start| ifd(start, entries))
}

/// A Casio JPEG with these Casio::Type2 entries.
fn casio2(model: &str, entries: &[Entry]) -> Vec<u8> {
    jpeg_from("CASIO COMPUTER CO.,LTD.", model, &[], |start| {
        [b"QVC\0\0\0", &ifd(start + 6, entries)[..]].concat()
    })
}

#[test]
fn main_tags_match_perl() {
    let main = |entry: Entry| casio("QV-4000", &[(1, 3, u16s(&[1])), entry]);
    let date = |date: &[u8]| main((0x15, 2, date.to_vec()));
    check_files(&[
        (
            "firmware date",
            date(b"0301\0\x000912\0\x0034\0\0\0\0"),
            "\"MakerNotes:FirmwareDate\": \"2003:01:09 12:34\"",
        ),
        (
            "firmware date with seconds",
            date(b"9912\0\x003123\0\x005958\0\0"),
            "\"MakerNotes:FirmwareDate\": \"1999:12:31 23:59:58\"",
        ),
        (
            "other firmware date",
            date(b"2003\0a\0\0\0\0"),
            "\"MakerNotes:FirmwareDate\": \"Unknown (2003.a)\"",
        ),
        (
            "distance",
            main((6, 4, u32s(&[1250]))),
            "\"MakerNotes:ObjectDistance\": \"1.25 m\"",
        ),
        (
            "zoom",
            main((0xa, 4, u32s(&[0x12345]))),
            "\"MakerNotes:DigitalZoom\": \"Unknown (0x12345)\"",
        ),
        (
            "flash of the QV-3500EX",
            casio("QV-3500EX", &[(4, 3, u16s(&[4]))]),
            "\"MakerNotes:FlashMode\": \"Off\"",
        ),
        (
            "flash",
            casio("QV-4000", &[(4, 3, u16s(&[4]))]),
            "\"MakerNotes:FlashMode\": \"Red-eye Reduction\"",
        ),
    ]);
}

// Casio::Main PrintIM, whose offset is from its own directory entry.
#[test]
fn print_im_matches_perl() {
    let print_im = b"PrintIM\x000300\0\0\x01\0\x02\0\x01\0\0\0";
    let note = |shift: u32| {
        jpeg_from("CASIO", "QV-2900UX", &[], |start| {
            let mut dir = ifd(start, &[(0xe00, 7, print_im.to_vec())]);
            let offset = 2 + 12 + 4 - shift;
            dir[10..14].copy_from_slice(&offset.to_le_bytes());
            dir
        })
    };
    check_files(&[
        // (the entry is 2 bytes into the notes)
        (
            "entry-based",
            note(2),
            "\"PrintIM:PrintIMVersion\": \"0300\"",
        ),
        ("not", note(0), "\"EXIF:Make\""),
    ]);
}

#[test]
fn type_2_tags_match_perl() {
    let one = |entry: Entry| casio2("EX-Z77", &[(8, 3, u16s(&[1])), entry]);
    let date = |date: &[u8]| one((0x2001, 2, date.to_vec()));
    let point = |values: &[u16]| one((0x2021, 3, u16s(values)));
    let rate = |values: &[u16]| one((0x4001, 3, u16s(values)));
    let position = |text: &str| format!("\"MakerNotes:AFPointPosition\": {text}");
    let files: Vec<(&str, Vec<u8>, String)> = vec![
        (
            "firmware date",
            date(b"0601\0\x001912\0\x0034\0\0\0\0"),
            "\"MakerNotes:FirmwareDate\": \"2006:01:19 12:34\"".into(),
        ),
        (
            "firmware date with seconds",
            date(b"0601\0\x001912\0\x003456\0\0"),
            "\"MakerNotes:FirmwareDate\": \"Unknown (0601..1912..3456)\"".into(),
        ),
        (
            "preview size",
            one((2, 3, u16s(&[320, 240]))),
            "\"MakerNotes:PreviewImageSize\": \"320x240\"".into(),
        ),
        ("point", point(&[1, 2, 1, 3]), position("\"0.5 0.33\"")),
        ("no point", point(&[65535, 2, 1, 3]), position("\"n/a\"")),
        ("half a point", point(&[1, 2]), position("\"n/a\"")),
        (
            "zero denominator",
            point(&[1, 0, 1, 3]),
            position("\"n/a\""),
        ),
        (
            "far",
            one((0x2022, 4, u32s(&[0x2000_0000]))),
            "\"MakerNotes:ObjectDistance\": \"inf\"".into(),
        ),
        (
            "near",
            one((0x2022, 4, u32s(&[70]))),
            "\"MakerNotes:ObjectDistance\": \"0.07 m\"".into(),
        ),
        (
            "known drive mode",
            one((0x3103, 3, u16s(&[240]))),
            "\"MakerNotes:DriveMode\": \"Auto-N\"".into(),
        ),
        (
            "new drive mode",
            one((0x3103, 3, u16s(&[25]))),
            "\"MakerNotes:DriveMode\": \"Continuous (25 fps)\"".into(),
        ),
        (
            "frame rate",
            rate(&[29970]),
            "\"MakerNotes:CaptureFrameRate\": 29.97".into(),
        ),
        (
            "frame rates",
            rate(&[30, 300]),
            "\"MakerNotes:CaptureFrameRate\": \"300-30\"".into(),
        ),
        (
            "low frame rate",
            rate(&[30, 0]),
            "\"MakerNotes:CaptureFrameRate\": 30".into(),
        ),
        (
            "high frame rate",
            rate(&[30000, 0]),
            "\"MakerNotes:CaptureFrameRate\": 30".into(),
        ),
        (
            "no art mode",
            one((0x301b, 3, u16s(&[0]))),
            "\"MakerNotes:ArtMode\": \"Normal\"".into(),
        ),
    ];
    let files: Vec<(&str, Vec<u8>, &str)> = files
        .iter()
        .map(|(name, file, expected)| (*name, file.clone(), &expected[..]))
        .collect();
    check_files(&files);
}

// Both kinds of face information, and a kind that is neither.
#[test]
fn faces_match_perl() {
    let faces = |data: Vec<u8>| casio2("EX-ZR100", &[(0x2089, 7, data)]);
    let mut first = vec![0; 0x60];
    first[0] = 2;
    first[1..5].copy_from_slice(&[2, 0x80, 1, 0xe0]);
    first[0x0d..0x15].copy_from_slice(&[0, 1, 0, 2, 0, 3, 0, 4]);
    let mut second = vec![0; 0x100];
    second[..3].copy_from_slice(&[2, 1, 2]);
    second[4..8].copy_from_slice(&[0x40, 1, 0xf0, 0]);
    second[8] = 1;
    second[0x18..0x20].copy_from_slice(&[1, 0, 2, 0, 3, 0, 4, 0]);
    let detected = "\"MakerNotes:FacesDetected\": 2";
    check_files(&[
        ("type 1", faces(first), detected),
        ("type 2", faces(second), detected),
        (
            "none",
            faces(vec![0; 0x60]),
            "\"MakerNotes:FacesDetected\": 0",
        ),
        ("neither", faces(vec![9; 0x60]), "\"EXIF:Make\""),
    ]);
}

// The notes of Concord cameras, and those of the Optio 330RS and 430RS.
#[test]
fn other_makes_match_perl() {
    let entries: &[Entry] = &[(0x0d, 3, u16s(&[3])), (0x2022, 4, u32s(&[70]))];
    check_files(&[
        (
            "Concord",
            jpeg_from("CONCORD OPTICAL CO,LTD", "Concord 5340z", &[], |start| {
                [b"DCI\0\0\0", &ifd(start + 6, entries)[..]].concat()
            }),
            "\"MakerNotes:FocusMode\"",
        ),
        (
            "Pentax",
            jpeg_from(
                "Asahi Optical Co.,Ltd.",
                "PENTAX Optio 330RS",
                &[],
                |start| [b"AOC\0II", &ifd(start + 6, entries)[..]].concat(),
            ),
            "\"MakerNotes:FocusMode\"",
        ),
    ]);
}

// The APP1 "QVCI" segment.
#[test]
fn qvci_segments_match_perl() {
    let segment = |date: &[u8]| {
        let mut data = b"QVCI\0".to_vec();
        data.resize(0x80, 0);
        data[0x2c] = 3;
        data[0x4d..0x4d + date.len()].copy_from_slice(date);
        data[0x62..0x69].copy_from_slice(b"QV-7000");
        data[0x72..0x7b].copy_from_slice(b"SERIAL123");
        jpeg_in(0xe1, &[data])
    };
    check_files(&[
        (
            "date",
            segment(b"1999.05.24.15.32.10\0"),
            "\"MakerNotes:DateTimeOriginal\": \"1999:05:24 15:32:10\"",
        ),
        (
            "other date",
            segment(b"none\0"),
            "\"MakerNotes:DateTimeOriginal\": \"none\"",
        ),
        (
            "quality",
            segment(b""),
            "\"MakerNotes:CasioQuality\": \"Fine\"",
        ),
        (
            "short",
            jpeg_in(0xe1, &[b"QVCI\0 nothing else".to_vec()]),
            "MIMEType",
        ),
    ]);
}
