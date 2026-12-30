//! HP.pm ports against vendored ExifTool: whole JPEG files whose maker notes
//! and APP6 segments hold the values corpus files don't, read by both and
//! compared.

use serde_json::{json, Value};

use crate::flashpix_tests::jpeg_in;
use crate::perl::Scalar;
use crate::reader::{new_data_pt, DirInfo};
use crate::segment_ports_tests::{both, hex, perl_tags, rust_tags};
use crate::sony_tests::{check_files, ifd, jpeg_from, u32s};
use crate::{exiftool, hp};

/// An HP JPEG with this maker note.
fn hp_jpeg(note: &[u8]) -> Vec<u8> {
    jpeg_from("Hewlett-Packard", "HP PhotoSmart", &[], |_| note.to_vec())
}

// ProcessHP: names in any case and order, values that end at a control
// character, a preview before, between and after them, and one that isn't an
// image (ValidateImage).
#[test]
fn text_notes_match_perl() {
    let preview = b"\xff\xd8\xff\xdb\0\x01\n\xff\xd9";
    let note = |parts: &[&[u8]]| hp_jpeg(&[b"610\0", &parts.concat()[..]].concat());
    let serial = "\"MakerNotes:SerialNumber\": \"AB 12\"";
    let image = "\"MakerNotes:PreviewImage\": \"(Binary data 9 bytes,";
    check_files(&[
        (
            "names",
            note(&[b"lens shading:\t\n 3\0", b"SERIAL NUMBER:AB 12\r\n"]),
            serial,
        ),
        (
            "first of two",
            note(&[b"Serial Number:AB 12\0Serial Number:CD\0"]),
            serial,
        ),
        (
            "no value",
            note(&[b"Serial Number:\0Lens Shading: \n1\0"]),
            "\"MakerNotes:LensShading\": 1",
        ),
        ("preview", note(&[&[7; 40], preview]), image),
        (
            "value before the preview",
            note(&[b"Serial Number:AB 12\0", preview]),
            serial,
        ),
        (
            "value after the preview",
            note(&[preview, b"Serial Number:AB 12\0"]),
            image,
        ),
        (
            // (the preview ends at the last EOI)
            "two previews",
            note(&[preview, preview]),
            "\"MakerNotes:PreviewImage\": \"(Binary data 18 bytes,",
        ),
        (
            "preview without its end",
            note(&[b"\xff\xd8\xff\xdb Serial Number:AB 12\0"]),
            serial,
        ),
        ("nothing", note(&[&[0; 20]]), "\"EXIF:Make\""),
    ]);
}

/// A note of `len` bytes with these values at their offsets.
fn binary_note(start: &[u8], len: usize, values: &[(usize, &[u8])]) -> Vec<u8> {
    let mut note = start.to_vec();
    note.resize(len, 0);
    for (at, value) in values {
        note[*at..at + value.len()].copy_from_slice(value);
    }
    hp_jpeg(&note)
}

// HP::Type4 and Type6, whose SerialNumber drops its prefix or is ignored
// without one, and HP::Main, an IFD that may hold a PrintIM block.
#[test]
fn binary_notes_match_perl() {
    let values: &[(usize, &[u8])] = &[
        (0x0c, &[35, 0]),
        (0x10, &[0x68, 0x10, 0, 0]),
        (0x14, b"2007:05:03 12:13:14\0"),
        (0x34, &[100, 0]),
    ];
    let with = |start: &[u8], at: usize, serial: &[u8]| {
        binary_note(start, 0x80, &[values, &[(at, serial)]].concat())
    };
    let serial = "\"MakerNotes:SerialNumber\": \"CN123\"";
    let print_im = [&b"PrintIM\x000300\0\0\x01\0\x02\0"[..], &u32s(&[1])].concat();
    let main = |start: &'static [u8]| {
        jpeg_from("Vivitar", "ViviCam 3705", &[], |at| {
            let entries = [(0xe00, 7, print_im.clone())];
            [start, &ifd(at + start.len(), &entries)].concat()
        })
    };
    check_files(&[
        (
            "type 4",
            with(b"IIII\x04\0", 0x5c, b"SERIAL NUMBER:CN123\0"),
            serial,
        ),
        (
            "type 5",
            with(b"IIII\x05\0", 0x5c, b"SERIAL NUMBER:CN123\0"),
            "\"MakerNotes:MaxAperture\": 3.5",
        ),
        (
            "type 6",
            with(b"IIII\x06\0", 0x58, b"SERIAL NUMBER:CN123\0"),
            serial,
        ),
        (
            "other serial number",
            with(b"IIII\x06\0", 0x58, b"CN123\0"),
            "\"MakerNotes:FNumber\": 3.5",
        ),
        (
            "short",
            binary_note(b"IIII\x06\0", 0x60, values),
            "\"MakerNotes:ISO\": 100",
        ),
        (
            "HP main",
            main(b"Hewlett-Packard\0"),
            "\"PrintIM:PrintIMVersion\": \"0300\"",
        ),
        (
            "Vivitar main",
            main(b"Vivitar\0"),
            "\"PrintIM:PrintIMVersion\": \"0300\"",
        ),
    ]);
}

/// A TDHD tag: ID, type, size and data.
fn tdhd(tag: &[u8; 4], type_: u32, data: &[u8]) -> Vec<u8> {
    [tag, &u32s(&[type_, data.len() as u32])[..], data].concat()
}

fn tdhd_tags() -> Vec<u8> {
    let info = [
        tdhd(b"FWRV", 1, b"1.1.00\0"),
        tdhd(b"CMSN", 1, b"SCN71Z\0\0"),
        tdhd(b"SHDM", 1, &[1, 0, 0, 0]),
    ];
    [
        tdhd(b"DINF", 0x10001, &info.concat()),
        tdhd(b"A.-B", 1, &[1]),
        tdhd(b"TWO_", 1, &[1, 2]),
        tdhd(b"FOUR", 1, &[0xff; 4]),
        tdhd(b"LONG", 1, &[65; 81]),
        tdhd(b"TEXT", 1, b"text"),
        tdhd(b"TXTS", 1, b"texts"),
        tdhd(b"TDHD", 2, &tdhd(b"FWRV", 1, b"2.0")),
        tdhd(b"NONE", 1, b""),
    ]
    .concat()
}

// ProcessTDHD as the APP6 segment of a JPEG: subdirectories by type and by
// name, a last tag that Perl's `<` leaves out, and a size past the end.
#[test]
fn tdhd_segments_match_perl() {
    let segment = |tags: &[u8]| jpeg_in(0xe6, &[tdhd(b"TDHD", 1, tags)]);
    let firmware = "\"MakerNotes:FirmwareVersion\": \"1.1.00\"";
    let one = tdhd(b"FWRV", 1, b"1.1.00\0");
    let mut long = one.clone();
    long.extend(b"CMSN\x01\0\0\0\xff\xff\xff\xffabc");
    check_files(&[
        ("tags", segment(&tdhd_tags()), "\"SCN71Z\""),
        ("one", segment(&one), firmware),
        (
            "empty last tag",
            segment(&[&one[..], &tdhd(b"CMSN", 1, b"")].concat()),
            firmware,
        ),
        ("size past the end", segment(&long), firmware),
        (
            "subdirectory by name",
            segment(&tdhd(b"LSLV", 0, &tdhd(b"CMSN", 1, b"12"))),
            "\"MakerNotes:SerialNumber\": 12",
        ),
        ("no tags", segment(&[0]), "\"File:MIMEType\""),
    ]);
}

// ProcessTDHD through the function harness (the CLI doesn't take -u): with
// the Unknown option it adds the tags the table lacks, with formats guessed
// from their sizes.
#[test]
fn tdhd_unknown_option_matches_perl() {
    let table = exiftool::get_tag_table(b"Image::ExifTool::HP::TDHD")
        .unwrap()
        .unwrap();
    let data = tdhd_tags();
    for (unknown, tags) in [(0, 3), (1, 10), (0, 3)] {
        let mut et = exiftool::new().unwrap();
        exiftool::options_set(&mut et, "Unknown", Scalar::Int(unknown)).unwrap();
        let mut dir_info = DirInfo {
            data_pt: Some(new_data_pt(data.clone())),
            data_pos: Some(0),
            dir_start: Some(0),
            dir_len: Some(data.len() as i64),
            ..DirInfo::default()
        };
        let request = json!({
            "sub": "Image::ExifTool::HP::ProcessTDHD",
            "options": {"Unknown": unknown},
            "members": {"BASE": 0},
            "args": [
                {"object": "Image::ExifTool"},
                {"hash": [
                    ["DataPt", {"scalar_ref": {"bytes": hex(&data)}}],
                    ["DataPos", 0],
                    ["DirStart", 0],
                    ["DirLen", data.len()],
                ]},
                {"table": "Image::ExifTool::HP::TDHD"},
            ],
        });
        let (rust, perl, unused) =
            both(request, || hp::process_tdhd(&mut et, &mut dir_info, &table));
        assert_eq!(rust.unwrap(), 1);
        assert_eq!(perl["warnings"], json!([]));
        assert_eq!(unused, Vec::<Value>::new());
        let found = rust_tags(&et);
        assert_eq!(found, perl_tags(&perl), "Unknown {unknown}");
        assert_eq!(found.len(), tags, "{found:?}");
    }
}
