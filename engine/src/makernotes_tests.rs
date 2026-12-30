//! MakerNotes.pm's FixBase and LocateIFD against vendored ExifTool, on
//! synthetic directories. Each case calls Perl's sub through the function
//! harness and the port on the same reader and directory information, and
//! compares the result, the directory information afterwards (the data
//! included, which LocateIFD may patch), and the warnings each side stored.
//! The last test reads whole files whose maker notes no maker claims.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::exiftool;
use crate::icc_profile_tests::{check_session, Scratch};
use crate::makernotes::{fix_base, locate_ifd};
use crate::perl::{PerlError, Scalar};
use crate::perl_oracle::{from_json, to_json};
use crate::reader::{hget, new_data_pt, DirInfo, ExifTool};
use crate::segment_ports_tests::{both, perl_tags, perl_text, rust_tags, rust_text};

/// The dirInfo entries these subs read or change, undef when absent.
fn dir_entries(dir: &DirInfo) -> Vec<(&'static str, Scalar)> {
    let int = |v: Option<i64>| v.map_or(Scalar::Undef, Scalar::Int);
    let data = dir.data_pt.as_ref().unwrap().borrow().clone();
    vec![
        ("DataPt", Scalar::new_scalar_ref(Scalar::Str(data))),
        ("DataPos", int(dir.data_pos)),
        ("DataLen", int(dir.data_len)),
        ("DirStart", int(dir.dir_start)),
        ("DirLen", int(dir.dir_len)),
        ("DirName", Scalar::Str(dir.dir_name.clone().unwrap())),
        ("Base", int(dir.base)),
        ("MinOffset", int(dir.min_offset)),
        ("FixedBy", int(dir.fixed_by)),
        ("FixBase", dir.fix_base.clone().unwrap_or_default()),
        ("EntryBased", dir.entry_based.clone().unwrap_or_default()),
        ("Relative", dir.relative.clone().unwrap_or_default()),
    ]
}

/// The reader and directory one case starts from.
struct Case {
    name: String,
    make: &'static str,
    model: &'static str,
    order: &'static str,
    dir: DirInfo,
}

/// Run a MakerNotes.pm sub and its port on a case and require the same
/// outcome. Returns the result and the stored tags.
fn check(
    sub: &str,
    port: impl Fn(&mut ExifTool, &mut DirInfo) -> Result<Scalar, PerlError>,
    case: Case,
) -> (Scalar, Vec<String>) {
    let mut dir = case.dir;
    let sent: Vec<Value> = dir_entries(&dir)
        .iter()
        .filter(|(_, v)| v.is_defined())
        .map(|(k, v)| json!([k, to_json(v)]))
        .collect();
    let sent = json!({ "hash": sent });
    let members = [
        ("Make", case.make),
        ("Model", case.model),
        ("FILE_TYPE", "JPEG"),
        ("TIFF_TYPE", "APP1"),
    ];
    let mut et = exiftool::new().unwrap();
    exiftool::set_byte_order(&mut et, case.order.as_bytes());
    let mut perl_members = json!({});
    for (name, value) in members {
        et.set_member(name.as_bytes(), Scalar::from(value));
        perl_members[name] = json!(value);
    }
    let request = json!({
        "sub": format!("Image::ExifTool::MakerNotes::{sub}"),
        "byte_order": case.order,
        "members": perl_members,
        "args": [{"object": "Image::ExifTool"}, &sent],
    });
    let (rust, perl, _) = both(request, || port(&mut et, &mut dir));
    let name = case.name;
    let rust = rust.unwrap_or_else(|e| panic!("{name}: {e:?}"));
    assert_eq!(perl["warnings"], json!([]), "{name}");
    assert_eq!(rust_text(&rust), perl_text(&perl["result"]), "{name}");
    let after = perl["args_after"]
        .as_array()
        .unwrap()
        .iter()
        .find(|change| change["index"] == 1)
        .map_or(&sent, |change| &change["after"]);
    let after = from_json(after);
    for (key, value) in dir_entries(&dir) {
        assert_eq!(
            rust_text(&value),
            rust_text(&hget(&after, key.as_bytes())),
            "{name}: {key}"
        );
    }
    let tags = rust_tags(&et);
    assert_eq!(tags, perl_tags(&perl), "{name}");
    (rust, tags)
}

/// An IFD entry: tag, format, count, and value or offset.
type Entry = (u16, u16, u32, u32);

/// An IFD with a null next-IFD pointer.
fn ifd(order: &str, entries: &[Entry]) -> Vec<u8> {
    let int16 = |n: u16| match order {
        "II" => n.to_le_bytes(),
        _ => n.to_be_bytes(),
    };
    let int32 = |n: u32| match order {
        "II" => n.to_le_bytes(),
        _ => n.to_be_bytes(),
    };
    let mut out = int16(entries.len() as u16).to_vec();
    for &(tag, format, count, value) in entries {
        out.extend(int16(tag));
        out.extend(int16(format));
        out.extend(int32(count));
        out.extend(int32(value));
    }
    out.extend([0; 4]);
    out
}

fn fix_base_result(et: &mut ExifTool, dir: &mut DirInfo) -> Result<Scalar, PerlError> {
    fix_base(et, dir).map(Scalar::Int)
}

// Three values, first `diff` bytes after the end of the IFD, in seven
// arrangements, for a make from each kind of GetMakerNoteOffset answer.
#[test]
fn fix_base_matches_perl() {
    const START: usize = 10;
    const DATA_POS: i64 = 100;
    let mut fixes = BTreeSet::new();
    let mut warnings = BTreeSet::new();
    for (i, (make, model)) in [
        ("PENTAX", ""),
        ("SONY", "DSC-P8"),
        ("CASIO", ""),
        ("KYOCERA", ""),
        ("OLYMPUS", "C2500L"),
        ("Konica Minolta", ""),
        ("TOSHIBA", ""),
        ("Acme", ""),
    ]
    .into_iter()
    .enumerate()
    {
        for (j, diff) in [-12i64, 0, 2, 4, 16, 28, 40].into_iter().enumerate() {
            let order = if (i + j) % 2 == 0 { "MM" } else { "II" };
            // the first value, after an IFD of 2 + 3 * 12 bytes
            let first = (DATA_POS + START as i64 + 38 + diff) as u32;
            // where it is from the first IFD entry
            let entry = (36 + diff) as u32;
            // (size, offset) of each value
            for (layout, values) in [
                ("adjacent", [(8, first), (8, first + 8), (8, first + 16)]),
                ("overlap", [(8, first), (8, first + 4), (8, first + 30)]),
                ("entries", [(20, entry), (20, entry + 8), (20, entry + 16)]),
                ("garbage", [(8, 5), (8, first), (8, first + 8)]),
                ("zero", [(8, 0), (8, first), (8, first + 8)]),
                ("before", [(8, 70), (8, first), (8, first + 8)]),
                ("printim", [(8, first), (8, first + 8), (8, first + 16)]),
            ] {
                let entries = [
                    (1, 7, values[0].0, values[0].1),
                    (2, 7, values[1].0, values[1].1),
                    (0xe00, 7, values[2].0, values[2].1),
                ];
                let mut data = vec![0xee; START];
                data.extend(ifd(order, &entries));
                data.resize(200, 0);
                if layout == "printim" {
                    let at = (first + 16) as usize - DATA_POS as usize;
                    data[at..at + 8].copy_from_slice(b"PrintIM\0");
                }
                for fix_base in [None, Some(1), Some(2)] {
                    for entry_based in [None, Some(1)] {
                        let case = Case {
                            name: format!("{make} {diff} {layout} {fix_base:?} {entry_based:?}"),
                            make,
                            model,
                            order,
                            dir: DirInfo {
                                data_pt: Some(new_data_pt(data.clone())),
                                data_pos: Some(DATA_POS),
                                data_len: Some(200),
                                dir_start: Some(START as i64),
                                dir_len: Some(200 - START as i64),
                                dir_name: Some(b"MakerNotes".to_vec()),
                                base: Some(12),
                                fix_base: fix_base.map(Scalar::Int),
                                entry_based: entry_based.map(Scalar::Int),
                                ..DirInfo::default()
                            },
                        };
                        let (fix, tags) = check("FixBase", fix_base_result, case);
                        fixes.insert(fix.to_iv());
                        warnings.extend(tags);
                    }
                }
            }
        }
    }
    // the cases shift the base both ways, and reach each warning
    assert!(fixes.contains(&-24) && fixes.contains(&16), "{fixes:?}");
    for text in [
        "Overlapping MakerNotes values",
        "MakerNotes offsets do NOT look entry-based",
        "Possibly incorrect maker notes offsets (fix by -24?)",
    ] {
        assert!(
            warnings.iter().any(|w| w.contains(text)),
            "{text}: {warnings:?}"
        );
    }
}

// A PrintIM pointer of 0 is false in `if ($tagPtr{0xe00})`, so it can't show
// that the offsets are right, even with PrintIM data where it would point.
#[test]
fn fix_base_ignores_a_null_print_im_pointer() {
    let mut data = b"\xee\xee\xee\xeePrintIM\0".to_vec();
    data.extend(ifd("II", &[(0xe00, 7, 8, 0), (1, 7, 8, 66), (2, 7, 8, 74)]));
    data.resize(200, 0);
    let case = Case {
        name: "null PrintIM pointer".into(),
        make: "Acme",
        model: "",
        order: "II",
        dir: DirInfo {
            data_pt: Some(new_data_pt(data)),
            data_pos: Some(-4),
            data_len: Some(200),
            dir_start: Some(12),
            dir_len: Some(188),
            dir_name: Some(b"MakerNotes".to_vec()),
            base: Some(12),
            fix_base: Some(Scalar::Int(1)),
            ..DirInfo::default()
        },
    };
    let (fix, _) = check("FixBase", fix_base_result, case);
    assert_eq!(fix.to_iv(), -16);
}

#[test]
fn locate_ifd_matches_perl() {
    // short entries that hold their values
    let ok: [Entry; 3] = [(1, 3, 1, 5), (2, 4, 1, 6), (3, 2, 4, 7)];
    let and = |last: Entry| [&ok[..], &[last]].concat();
    let short: Entry = (1, 3, 1, 0);
    let null: Entry = (0, 0, 0, 0);
    // 12 entries, the last 4 with an invalid format
    let twelve = [vec![short; 8], vec![(9, 99, 1, 0); 4]].concat();
    // 21 entries counted as 23
    let nx200 = [vec![short; 21], vec![null; 2]].concat();
    for (order, other) in [("II", "MM"), ("MM", "II")] {
        let plain = ifd(order, &ok);
        let len = plain.len();
        let int32 = |n: u32| match order {
            "II" => n.to_le_bytes(),
            _ => n.to_be_bytes(),
        };
        let magic: &[u8] = if order == "II" { b"II*\0" } else { b"MM\0*" };
        let tiff = [magic, &int32(8), &plain].concat();
        let one = |count, value| [ifd(order, &[(1, 7, count, value)]), vec![0; 8]].concat();
        // the case, Make, Model, byte order before, data, and the offset of
        // the IFD found where it doesn't depend on the byte order
        #[rustfmt::skip]
        let cases = [
            ("start", "", "", order, plain.clone(), Some(Some(0))),
            ("other byte order", "", "", other, plain.clone(), Some(Some(0))),
            ("at 6", "", "", order, [b"NOTE12", &plain[..]].concat(), Some(Some(6))),
            ("at 32", "", "", order, [&b"NOTE".repeat(8)[..], &plain].concat(), Some(Some(32))),
            ("at 34", "", "", order, [&b"NOTE".repeat(8)[..], b"12", &plain].concat(), Some(None)),
            ("after nulls", "", "", order, [vec![0; 8], plain.clone()].concat(), Some(Some(8))),
            ("TIFF header", "", "", other, tiff.clone(), Some(Some(8))),
            ("TIFF header at 8", "", "", other, [b"NOTENOTE", &tiff[..]].concat(), Some(Some(16))),
            ("TIFF pointer past the end", "", "", other,
                [magic, &int32(500), &plain].concat(), Some(Some(8))),
            ("no next IFD", "", "", order, plain[..len - 4].to_vec(), Some(Some(0))),
            ("half a next IFD", "", "", order, plain[..len - 2].to_vec(), Some(Some(0))),
            ("three bytes for it", "", "", order, plain[..len - 1].to_vec(), Some(None)),
            ("too short", "", "", order, plain[..12].to_vec(), Some(None)),
            ("null entry", "", "", order,
                ifd(order, &[ok[0], null, ok[1]]), Some(Some(0))),
            ("null first entry", "", "", order,
                ifd(order, &[null, ok[0], ok[1], ok[2]]), None),
            ("format 0", "", "", order, ifd(order, &and((0, 0, 1, 0))), None),
            ("format 0 on a 40D", "Canon", "Canon EOS 40D", order,
                ifd(order, &and((0, 0, 1, 0))), Some(Some(0))),
            ("bad format", "", "", order, ifd(order, &twelve), None),
            ("bad format from SONY", "SONY", "", order, ifd(order, &twelve), Some(Some(0))),
            ("format 16", "", "", order, ifd(order, &and((4, 16, 1, 0))), None),
            ("format 16 from Apple", "Apple", "", order,
                ifd(order, &and((4, 16, 1, 0))), Some(Some(0))),
            ("huge count", "", "", order, ifd(order, &and((4, 3, 0x1000000, 0))), None),
            ("one entry", "", "", order, one(8, 14), Some(Some(0))),
            ("one entry too big", "", "", order, one(90, 14), Some(None)),
            ("one entry too far", "", "", order, one(8, 0x10001), Some(None)),
            ("NX200", "SAMSUNG", "NX200", order, ifd(order, &nx200), Some(Some(0))),
            ("NX200 in the other byte order", "SAMSUNG", "NX200", other,
                ifd(order, &nx200), Some(Some(0))),
            ("23 entries from another make", "Acme", "", order,
                ifd(order, &nx200), Some(Some(0))),
        ];
        for (name, make, model, before, note, expected) in cases {
            let data = [b"\xee\xee\xee", &note[..]].concat();
            let data_pt = new_data_pt(data.clone());
            let case = Case {
                name: format!("{order} {name}"),
                make,
                model,
                order: before,
                dir: DirInfo {
                    data_pt: Some(data_pt.clone()),
                    data_pos: Some(100),
                    data_len: Some(data.len() as i64),
                    dir_start: Some(3),
                    dir_len: Some(note.len() as i64),
                    dir_name: Some(b"MakerNotes".to_vec()),
                    base: Some(12),
                    ..DirInfo::default()
                },
            };
            let port = |et: &mut ExifTool, dir: &mut DirInfo| {
                Ok(locate_ifd(et, dir)?.map_or(Scalar::Undef, Scalar::Int))
            };
            let (found, tags) = check("LocateIFD", port, case);
            if let Some(expected) = expected {
                let found = found.is_defined().then(|| found.to_iv());
                assert_eq!(found, expected, "{order} {name}");
            }
            let patched = name.starts_with("NX200");
            assert_eq!(*data_pt.borrow() != data, patched, "{order} {name}");
            assert_eq!(
                tags.iter().any(|t| t.contains("entry count")),
                patched,
                "{order} {name}: {tags:?}"
            );
        }
    }
}

/// A JPEG that is only an Exif segment, big-endian, with a Make and a
/// MakerNote at offset 64.
fn jpeg_with_maker_note(note: &[u8]) -> Vec<u8> {
    let tiff = [
        b"MM\0*\0\0\0\x08",
        &ifd("MM", &[(0x10f, 2, 8, 38), (0x8769, 4, 1, 46)])[..],
        b"Acme\0\0\0\0",
        &ifd("MM", &[(0x927c, 7, note.len() as u32, 64)]),
        note,
    ]
    .concat();
    let len = (2 + 6 + tiff.len() as u16).to_be_bytes();
    [
        b"\xff\xd8\xff\xe1",
        &len[..],
        b"Exif\0\0",
        &tiff,
        b"\xff\xda\0\x02\xff\xd9",
    ]
    .concat()
}

// Maker notes no maker's Condition matches: text, other data, a preview, an
// IFD with good, relative, overlapping and bad value offsets, and neither.
#[test]
fn unknown_maker_notes_read_like_perl() {
    let with_ifd = |first, second| {
        let entries = [(1, 7, 8, first), (2, 7, 8, second)];
        [b"\x01Acme\0", &ifd("II", &entries)[..], &[b'x'; 16]].concat()
    };
    let order = "\"File:MakerNoteByteOrder\": \"Little-endian (Intel, II)\"";
    let dir = Scratch::new();
    for (name, note, expected) in [
        (
            "text",
            b"hello world\r\n\0\0".to_vec(),
            "\"EXIF:MakerNoteUnknownText\": \"hello world\\r\\n\"",
        ),
        (
            "binary",
            b"LSI1\0\x01".to_vec(),
            "\"EXIF:MakerNoteUnknownBinary\": \"(Binary data 6 bytes",
        ),
        (
            "preview",
            [b"\xff\xd8\xff\xdb", &[1; 40][..]].concat(),
            "\"File:PreviewImage\": \"(Binary data 44 bytes",
        ),
        (
            "unrecognized",
            b"Acme\x01\x02\x03\x04".repeat(5),
            "Unrecognized MakerNotes",
        ),
        ("ifd", with_ifd(100, 108), order),
        ("relative", with_ifd(36, 44), order),
        (
            "overlap",
            with_ifd(100, 104),
            "Overlapping MakerNotes values",
        ),
        (
            "bad",
            with_ifd(100, 5000),
            "Bad offset for MakerNotes tag 0x0002",
        ),
    ] {
        let file = dir.write(&format!("{name}.jpg"), &jpeg_with_maker_note(&note));
        let out = check_session(&[file], "-all");
        assert!(out.contains(expected), "{name}: {out}");
    }
    let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../test-images");
    for file in ["lg/lg-d851.jpg", "oneplus/a3003.jpg"] {
        let out = check_session(&[corpus.join(file)], "-all");
        assert!(out.contains("Unrecognized MakerNotes"), "{file}: {out}");
    }
}
