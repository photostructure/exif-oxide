//! KyoceraRaw.pm ports against vendored ExifTool: headers built here, and
//! ExifTool's own file, read by both and compared.

use std::path::Path;

use crate::icc_profile_tests::Scratch;
use crate::quicktime_tests::{assert_has, be32, check, literal, photostructure};
use crate::request_tests::{check_every_way, vendored};
use crate::sony_tests::{ifd, u16s, Entry};

/// The size of the header that ProcessRAW reads.
const SIZE: usize = 156;

/// A Contax header with these bytes at these offsets, over one with every tag.
fn header(fields: &[(usize, &[u8])]) -> Vec<u8> {
    let mut data = vec![0; SIZE];
    let mut put = |at: usize, bytes: &[u8]| data[at..at + bytes.len()].copy_from_slice(bytes);
    let reversed = |text: &str| -> Vec<u8> { text.bytes().rev().collect() };
    put(0x01, &reversed("Ver. 9.87"));
    put(0x0c, &reversed("A CAMERA"));
    put(0x19, b"ARECOYK");
    put(0x21, &reversed("2003:04:05 06:07:08"));
    put(0x34, &be32(&[13]));
    put(0x38, &be32(&[56]));
    put(0x3c, &be32(&[80, 64, 60, 90]));
    put(0x58, &be32(&[112]));
    put(0x68, &be32(&[76]));
    put(0x70, &be32(&[35]));
    put(0x7c, b"A lens 35/2");
    for (at, bytes) in fields {
        put(at.to_owned(), bytes);
    }
    data
}

/// Each file alone and in one session in both orders, with both requests.
fn check_all(files: &[(&str, Vec<u8>)]) {
    let dir = Scratch::new();
    let paths: Vec<_> = files.iter().map(|(n, data)| dir.write(n, data)).collect();
    let requests = [literal as fn(&Path) -> _, photostructure];
    for request in requests {
        check_every_way(paths.iter().map(|p| request(p)).collect());
    }
}

#[test]
fn vendored_sample_matches_perl() {
    let file = vendored("KyoceraRaw.raw");
    let file = Path::new(&file);
    check_every_way(vec![literal(file), photostructure(file)]);
}

#[test]
fn every_tag_matches_perl() {
    let (out, _) = check(&[("a.raw", header(&[]))]);
    assert_has(
        &out,
        &[
            "\"File:FileType\": \"RAW\"",
            "\"MakerNotes:FirmwareVersion\": \"Ver. 9.87\"",
            "\"MakerNotes:Model\": \"A CAMERA\"",
            "\"MakerNotes:Make\": \"KYOCERA\"",
            "\"MakerNotes:DateTimeOriginal\": \"2003:04:05 06:07:08\"",
            "\"MakerNotes:ISO\": 100",
            "\"MakerNotes:ExposureTime\": \"1/125\"",
            "\"MakerNotes:WB_RGGBLevels\": \"80 64 60 90\"",
            "\"MakerNotes:FNumber\": 1.3e+02",
            "\"MakerNotes:MaxAperture\": 27",
            "\"MakerNotes:FocalLength\": \"35 mm\"",
            "\"MakerNotes:Lens\": \"A lens 35/2\"",
        ],
    );
}

// ISO values in the table and around it, and numbers that are zero, large
// enough that 2**x is infinite, or 2**32 - 1.
#[test]
fn numbers_match_perl() {
    let isos: Vec<(String, Vec<u8>)> = (6..=20)
        .chain([0, u32::MAX])
        .map(|iso| {
            let file = header(&[(0x34, &be32(&[iso]))]);
            (format!("iso{iso}.raw"), file)
        })
        .collect();
    let numbers = [0, 1, 8, 111, 112, 160, 8000, 16384, 0x8000_0000, u32::MAX].map(|n| {
        let n = be32(&[n]);
        let fields = [0x38, 0x3c, 0x40, 0x44, 0x48, 0x58, 0x68, 0x70];
        let file = header(&fields.map(|at| (at, &n[..])));
        (format!("n{}.raw", file[0x70..0x74].escape_ascii()), file)
    });
    let numbers = numbers.map(|(name, file)| (name.replace('\\', "_"), file));
    let files: Vec<(&str, Vec<u8>)> = isos
        .iter()
        .chain(&numbers)
        .map(|(name, file)| (name.as_str(), file.clone()))
        .collect();
    let (out, _) = check(&files);
    assert_has(&out, &["\"MakerNotes:ISO\": \"Unknown (20)\"", "Inf"]);
}

// The text ends at its first null before it is reversed, and may be empty,
// fill its field, or hold bytes that aren't UTF-8. The Make is always there.
#[test]
fn text_matches_perl() {
    let text = |bytes: &[u8]| {
        let fill = |n: usize| -> Vec<u8> { bytes.iter().copied().cycle().take(n).collect() };
        let (firmware, model, date, lens) = (fill(10), fill(12), fill(20), fill(32));
        header(&[
            (0x01, &firmware),
            (0x0c, &model),
            (0x21, &date),
            (0x7c, &lens),
        ])
    };
    let (out, _) = check(&[
        ("empty.raw", text(b"\0")),
        ("full.raw", text(b"abc")),
        ("null.raw", text(b"ab\0cd")),
        ("null_first.raw", text(b"\0abcd")),
        ("spaces.raw", text(b" ")),
        ("latin.raw", text(b"\xe9a")),
        ("utf8.raw", text("\u{e9}".as_bytes())),
        ("utf8_reversed.raw", text(b"\xa9\xc3")),
        ("newline.raw", text(b"a\n\"\\")),
        ("digits.raw", text(b"0123")),
    ]);
    assert_has(&out, &["\"MakerNotes:Model\": \"ba\""]);
}

// Too short for ProcessRAW, the shortest file it accepts, and one that goes
// on; then a Make that is almost right.
#[test]
fn sizes_and_makes_match_perl() {
    let mut longer = header(&[]);
    longer.extend([0xff; 4000]);
    check_all(&[
        ("short.raw", header(&[])[..SIZE - 1].to_vec()),
        ("exact.raw", header(&[])),
        ("longer.raw", longer),
        ("tiff.raw", header(&[(0, b"II*\0\x08\0\0\0")])),
        ("make.raw", header(&[(0x19, b"ARECOYk")])),
        ("shifted.raw", header(&[(0x18, b"ARECOYK\0")])),
    ]);
}

// The extension decides whether ProcessRAW is tried first, or after other
// types, or whether the file is one of another type.
#[test]
fn extensions_match_perl() {
    check_all(&[
        ("a.raw", header(&[])),
        ("a.RAW", header(&[])),
        ("a", header(&[])),
        ("a.jpg", header(&[])),
        ("a.tif", header(&[])),
        ("a.rw2", header(&[])),
    ]);
}

// Panasonic's and Leica's .raw files, before and after a Contax one.
#[test]
fn other_raw_files_read_as_before() {
    let tiff = |magic: &[u8], make: &str, model: &str| {
        let text = |s: &str| [s.as_bytes(), b"\0"].concat();
        let entries: [Entry; 4] = [
            (2, 3, u16s(&[3000])),
            (0x17, 3, u16s(&[100])),
            (0x10f, 2, text(make)),
            (0x110, 2, text(model)),
        ];
        [magic, b"\x08\0\0\0", &ifd(8, &entries)].concat()
    };
    let panasonic = tiff(b"IIU\0", "Panasonic", "DMC-LC1");
    let leica = tiff(b"IIU\0", "LEICA", "DIGILUX 2");
    let plain = tiff(b"II*\0", "Panasonic", "DMC-LC1");
    let (out, _) = check(&[
        ("panasonic.raw", panasonic.clone()),
        ("contax.raw", header(&[])),
        ("leica.raw", leica.clone()),
    ]);
    assert_has(&out, &["DMC-LC1", "A CAMERA", "DIGILUX 2"]);
    check_all(&[
        ("contax.raw", header(&[])),
        ("panasonic.raw", panasonic),
        ("leica.raw", leica),
        ("plain.raw", plain),
    ]);
}
