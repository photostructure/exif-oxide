//! Kodak.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes, Kodak IFD and APP3 segments hold the values corpus files don't,
//! read by both and compared.

use std::cell::Cell;

use serde_json::json;

use crate::exif::get_off_list;
use crate::exiftool;
use crate::flashpix_tests::jpeg_in;
use crate::segment_ports_tests::{both, hex};
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A Kodak JPEG whose ExifIFD points to a Kodak::IFD with these entries,
/// which are stored where the maker note is.
fn kodak_ifd(entries: &[Entry]) -> Vec<u8> {
    let start = Cell::new(0);
    let jpeg = || {
        let pointer = (0x8290, 4, u32s(&[start.get()]));
        jpeg_from("Kodak", "DCS760C", &[pointer], |at| {
            start.set(u32::try_from(at).unwrap());
            ifd(at, entries)
        })
    };
    jpeg(); // (to learn where the maker note starts)
    jpeg()
}

// ProcessKodakText: known and new tags, lines without a name, and text
// without any tag.
#[test]
fn textual_info_matches_perl() {
    let text = |text: &[u8]| kodak_ifd(&[(0x3f1, 2, text.to_vec())]);
    check_files(&[
        (
            "tags",
            text(b"Aperture: F5.6\nExposure Bias mode:\t1\r\nLCD  image 2: on\n\0"),
            "\"MakerNotes:ExposureBiasMode\": 1",
        ),
        (
            "names",
            text(b"ISO speed: 80\n ?: 1\nA b_c-d 1: 2\nx: y: z\n\0"),
            "\"MakerNotes:ISO_Speed\": 80",
        ),
        (
            "other lines",
            text(b"ISO Speed: 80\n\n  a line \t\n \nanother\0last: 1\0"),
            "\"MakerNotes:OtherInfo\": [\"a line\",\"another\"]",
        ),
        (
            "no tags",
            text(b"nothing here\nor here\0"),
            "Can't parse Kodak TextualInfo data",
        ),
        ("exposure mode", text(b"Exposure Mode: X\0"), "\"X\""),
    ]);
}

// Kodak::Processing's levels.
#[test]
fn white_balance_levels_match_perl() {
    let mut processing = vec![0; 72];
    processing[20..23].copy_from_slice(&[2048, 0, 3000]);
    check_files(&[(
        "processing",
        kodak_ifd(&[(0x3fd, 3, u16s(&processing))]),
        "\"MakerNotes:WB_RGBLevels\": \"1 0 0.682666666666667\"",
    )]);
}

// GetOffList, which gives SubIFD3's tags their counts: offsets of more digits
// than others, the same one twice, one before the end of the IFD, bad formats,
// small tags with and without FixCount, and counts and offsets over 16 bits.
#[test]
fn offset_lists_match_perl() {
    const TABLE: &str = "Image::ExifTool::Kodak::SubIFD3";
    let entries: [(u16, u16, u32, u32); 11] = [
        (0x2007, 4, 0, 9990),
        (0x2008, 4, 1, 10012),
        (0x2009, 3, 40, 9990),
        (0x200a, 3, 40, 200),
        (0x200b, 0, 40, 9000),
        (0x200c, 14, 40, 9001),
        (0x1000, 3, 2, 9002),
        (0x1001, 3, 3, 9003),
        (0x1003, 7, 0x1_0001, 9004),
        (0x1004, 7, 0x8_0008, 0x300_2345),
        (0x1005, 13, 0x3_0002, 0x7000_8000),
    ];
    let table = exiftool::get_tag_table(TABLE.as_bytes()).unwrap().unwrap();
    for (order, length) in [("II", 5), ("MM", 2)] {
        let mut data = vec![0; 4];
        for (tag, format, count, offset) in entries {
            for value in [tag, format] {
                data.extend(match order {
                    "II" => value.to_le_bytes(),
                    _ => value.to_be_bytes(),
                });
            }
            for value in [count, offset] {
                data.extend(match order {
                    "II" => value.to_le_bytes(),
                    _ => value.to_be_bytes(),
                });
            }
        }
        let request = json!({
            "sub": "Image::ExifTool::Exif::GetOffList",
            "context": "list",
            "byte_order": order,
            "args": [{"scalar_ref": {"bytes": hex(&data)}}, 2, 100, entries.len(), {"table": TABLE}],
        });
        let mut et = exiftool::new().unwrap();
        exiftool::set_byte_order(&mut et, order.as_bytes());
        let (list, perl, _) = both(request, || {
            get_off_list(&et, &data, 2, 100, entries.len() as i64, &table)
        });
        let list = list.unwrap();
        assert_eq!(perl["warnings"], json!([]));
        let strings: Vec<String> = list.iter().map(i64::to_string).collect();
        assert_eq!(perl["result"][0], json!({ "array": strings }));
        assert_eq!(list.len(), length, "{order}: {list:?}");
    }
}

/// A big-endian 16-bit value.
fn be16(value: u16) -> [u8; 2] {
    value.to_be_bytes()
}

// ProcessKodakPatch: notes whose IFD has a 4-byte entry count of either byte
// order, or 2 null bytes after a 2-byte one.
#[test]
fn patched_ifds_match_perl() {
    let entry = |tag: u16, value: u16| [be16(tag), be16(3), [0, 0], be16(1), be16(value), [0, 0]];
    let big = |count: [u8; 4], tag: u16, value: u16| {
        let entry = entry(tag, value).concat();
        [&b"MM\0\x2a\0\0\0\x08"[..], &count, &entry, &[0; 4]].concat()
    };
    let little = || {
        let entries = ifd(
            10,
            &[(0x203, 3, u16s(&[9])), (0x207, 2, b"PIXPRO S-1\0".to_vec())],
        );
        // the IFD with its count as 4 bytes
        [&b"II\x2a\0\x08\0\0\0"[..], &[2, 0, 0, 0], &entries[2..]].concat()
    };
    let effect = "\"MakerNotes:PictureEffect\": \"Kodachrome\"";
    check_files(&[
        (
            "11",
            jpeg_from("JK Imaging, Ltd.", "PixPro S-1", &[], |_| little()),
            effect,
        ),
        (
            "12",
            jpeg_from("JK Imaging, Ltd.", "Kodak PixPro AZ901", &[], |_| {
                big([0, 0, 0, 1], 0x203, 9)
            }),
            effect,
        ),
        (
            "8b",
            jpeg_from("Kodak", "PIXPRO AZ251", &[], |_| {
                // SubIFD0, after the main IFD
                let sub = [&[0, 1][..], &entry(0xfa02, 3).concat(), &[0; 4]].concat();
                [big([0, 1, 0, 0], 0xfc00, 28), sub].concat()
            }),
            "\"MakerNotes:SceneMode\": \"Portrait\"",
        ),
    ]);
}

// ProcessKodakIFD: SubIFDs stored as undef data with a byte order mark, one
// without the mark, and a zero pointer.
#[test]
fn sub_ifds_match_perl() {
    let sub = |mark: &[u8]| {
        // (offsets are from the start of the SubIFD's data)
        [
            mark,
            &ifd(2, &[(0x6002, 4, u32s(&[5])), (0xfa02, 3, u16s(&[4]))]),
        ]
        .concat()
    };
    let note = |entries: &[Entry]| {
        jpeg_from(
            "EASTMAN KODAK COMPANY",
            "KODAK EASYSHARE M580",
            &[],
            |start| ifd(start, entries),
        )
    };
    let filler: &[Entry] = &[(0xf000, 3, u16s(&[1])), (0xf001, 3, u16s(&[1]))];
    let with = |entry: Entry| note(&[filler, &[entry]].concat());
    check_files(&[
        (
            "undef",
            with((0xfc00, 7, sub(b"II"))),
            "\"MakerNotes:SceneMode\": \"Landscape\"",
        ),
        (
            "no byte order",
            with((0xfc00, 7, sub(b"XX"))),
            "Invalid Kodak SubIFD0 directory",
        ),
        (
            "undef 2",
            with((0xfc02, 7, sub(b"II"))),
            "\"MakerNotes:SceneModeUsed\": \"Portrait\"",
        ),
        (
            "zero pointer",
            with((0xfc02, 4, u32s(&[0]))),
            "\"EXIF:Make\"",
        ),
    ]);
}

// The APP3 "Meta" segment, with its effects and borders IFDs.
#[test]
fn meta_segments_match_perl() {
    let segment = |id: &[u8], entries: &dyn Fn(usize) -> Vec<Entry>, tail: &[u8]| {
        let ifd0 = |tail_at: usize| ifd(8, &entries(tail_at));
        let tail_at = 8 + ifd0(0).len();
        let tiff = [b"II*\0\x08\0\0\0", &ifd0(tail_at)[..], tail].concat();
        jpeg_in(0xe3, &[[id, b"\0\0", &tiff[..]].concat()])
    };
    let text = |s: &str| [b"ASCII\0\0\0", s.as_bytes(), b"\0"].concat();
    let owner = |_| vec![(0xc353, 7, text("Someone")), (0xc36c, 3, u16s(&[230]))];
    let mut effects = |at: usize| vec![(0xc36e, 4, u32s(&[at as u32]))];
    let name = ifd(0, &[(0, 3, u16s(&[1])), (2, 3, u16s(&[4]))]);
    check_files(&[
        (
            "Meta",
            segment(b"Meta", &owner, b""),
            "\"Meta:CameraOwner\": \"Someone\"",
        ),
        (
            "META",
            segment(b"META", &owner, b""),
            "\"Meta:CameraOwner\": \"Someone\"",
        ),
        (
            "Exif",
            segment(b"Exif", &owner, b""),
            "\"Meta:CameraOwner\": \"Someone\"",
        ),
        (
            "effects",
            segment(b"Meta", &mut effects, &name),
            "\"Meta:DigitalEffectsType\": 4",
        ),
        (
            "not a TIFF",
            jpeg_in(0xe3, &[b"Meta\0\0nothing here".to_vec()]),
            "\"File:MIMEType\"",
        ),
    ]);
}
