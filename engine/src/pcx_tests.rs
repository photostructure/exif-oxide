//! PC Paintbrush files against vendored ExifTool. The files are made here.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::ppm_tests::{check, check_own};
use crate::quicktime_tests::{literal, photostructure};

/// The 128-byte header of a 640 by 480 image, with `changes` (offset, bytes).
fn pcx(changes: &[(usize, &[u8])]) -> Vec<u8> {
    let mut out = vec![0; 128];
    let own: [(usize, &[u8]); 6] = [
        (0, &[10, 5, 1, 8]),
        (8, &639u16.to_le_bytes()),
        (10, &479u16.to_le_bytes()),
        (12, &[72, 0, 72, 0]),
        (65, &[3, 0x80, 2, 1]),
        (70, &[0x20, 3, 0x58, 2]),
    ];
    for (at, bytes) in own.iter().chain(changes) {
        out[*at..at + bytes.len()].copy_from_slice(bytes);
    }
    out
}

const FORMAT_ERROR: &str = "\"File format error\"";

#[test]
fn exiftools_pcx_image_matches_perl() {
    check_own("PCX.pcx");
}

#[test]
fn pcx_headers_match_perl() {
    let mut cases = vec![
        ("plain.pcx".to_owned(), pcx(&[]), "\"File:ImageWidth\": 640"),
        (
            "margins.pcx".to_owned(),
            pcx(&[(4, &[40, 0, 80, 0])]),
            "\"File:ImageHeight\": 400",
        ),
        // (margins past the far edges)
        (
            "negative.pcx".to_owned(),
            pcx(&[(4, &[255; 4])]),
            "\"File:ImageWidth\": -64895",
        ),
        (
            "widest.pcx".to_owned(),
            pcx(&[(8, &[255; 4])]),
            "\"File:ImageWidth\": 65536",
        ),
        (
            "no_screen.pcx".to_owned(),
            pcx(&[(70, &[0; 4])]),
            "\"File:BytesPerLine\": 640",
        ),
        (
            "screen_width.pcx".to_owned(),
            pcx(&[(72, &[0; 2])]),
            "\"File:ScreenWidth\": 800",
        ),
        (
            "resolution.pcx".to_owned(),
            pcx(&[(12, &[44, 1, 200, 2])]),
            "\"File:YResolution\": 200",
        ),
        (
            "image.jpg".to_owned(),
            pcx(&[]),
            "\"File:FileType\": \"PCX\"",
        ),
        ("image".to_owned(), pcx(&[]), "\"File:FileType\": \"PCX\""),
        (
            "eighty.pcx".to_owned(),
            pcx(&[])[..80].to_vec(),
            "\"File:ScreenHeight\": 600",
        ),
        (
            "short.pcx".to_owned(),
            pcx(&[])[..79].to_vec(),
            FORMAT_ERROR,
        ),
        ("mark.pcx".to_owned(), pcx(&[(0, &[11])]), FORMAT_ERROR),
        // (any bytes in between, a newline too)
        (
            "newlines.pcx".to_owned(),
            pcx(&[(16, &[10; 48])]),
            "\"File:ColorPlanes\": 3",
        ),
    ];
    for version in 0..=6 {
        let expected = if version == 6 {
            FORMAT_ERROR
        } else {
            "\"File:Software\""
        };
        cases.push((
            format!("version{version}.pcx"),
            pcx(&[(1, &[version])]),
            expected,
        ));
    }
    for encoding in [0, 2] {
        cases.push((
            format!("encoding{encoding}.pcx"),
            pcx(&[(2, &[encoding])]),
            FORMAT_ERROR,
        ));
    }
    for bits in [0, 1, 2, 3, 4, 16] {
        let read = matches!(bits, 1 | 2 | 4);
        let expected = if read {
            "\"File:BitsPerPixel\""
        } else {
            FORMAT_ERROR
        };
        cases.push((format!("bits{bits}.pcx"), pcx(&[(3, &[bits])]), expected));
    }
    for mode in 0..=3 {
        let expected = if mode == 3 {
            FORMAT_ERROR
        } else {
            "\"File:ColorMode\""
        };
        cases.push((format!("mode{mode}.pcx"), pcx(&[(68, &[mode])]), expected));
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, data, expected)| (&name[..], data.clone(), *expected))
        .collect();
    check(&cases);
}

// ImageWidth and ImageHeight use the margins of the tags before them, which
// are read even when only the sizes are asked for.
#[test]
fn requested_sizes_match_perl() {
    let dir = Scratch::new();
    let file: PathBuf = dir.write("a.pcx", &pcx(&[(4, &[40, 0, 80, 0])]));
    let sizes = ["-j", "-G", "-ImageWidth", "-ImageHeight", "-ScreenHeight#"];
    let mut command: Vec<String> = sizes.map(String::from).into();
    command.push(file.to_str().expect("path").to_owned());
    check_commands(&[command, literal(&file), photostructure(&file)]);
}
