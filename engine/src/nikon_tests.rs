//! Nikon maker notes against vendored ExifTool. Each case is a whole JPEG
//! built here, read by both sides: every evaluation is compared with Perl's
//! trace (`check_file`), and the output byte for byte (`check_session`).

use std::path::PathBuf;

use crate::exif_tests::{jpeg_with_exif, tiff_with, Entry};
use crate::exiftool::require_module;
use crate::icc_profile_tests::{check_session, Scratch};
use crate::json::exiftool_main;
use crate::nikon::Decryption;
use crate::perl::{PerlError, Scalar};
use crate::reader::{hkeys, package_var};
use crate::replay::tests::repo;
use crate::trace_check::tests::check_file;

/// [`tiff_with`] or [`jpeg_with_exif`].
type Build = fn(&str, &[Entry], &[(u16, &[Entry])]) -> Vec<u8>;

/// A JPEG or TIFF, as `build` makes it, from `model` with maker note `note`.
fn with_note(build: Build, model: &str, note: &[u8]) -> Vec<u8> {
    made_by(b"NIKON CORPORATION\0", build, model, note)
}

/// [`with_note`] with another Make.
fn made_by(make: &[u8], build: Build, model: &str, note: &[u8]) -> Vec<u8> {
    let model = [model.as_bytes(), b"\0"].concat();
    build(
        "MM",
        &[
            (0x10f, 2, make.len() as u32, make),
            (0x110, 2, model.len() as u32, &model),
        ],
        &[(0x8769, &[(0x927c, 7, note.len() as u32, note)])],
    )
}

/// A maker note with Nikon's type 2 header and a TIFF of `entries`.
fn type_2_note(order: &str, entries: &[Entry]) -> Vec<u8> {
    [b"Nikon\0\x02\x10\0\0", &tiff_with(order, entries, &[])[..]].concat()
}

/// A JPEG from `model` with a type 2 maker note of `entries`.
fn nikon_jpeg(model: &str, order: &str, entries: &[Entry]) -> Vec<u8> {
    with_note(jpeg_with_exif, model, &type_2_note(order, entries))
}

/// Compare each file's evaluations, then all of them in one session.
fn check(files: &[PathBuf]) -> String {
    std::thread::scope(|s| {
        // (each thread runs its own Perl, and four tests may run at once)
        for some in files.chunks(files.len().div_ceil(2)) {
            s.spawn(|| some.iter().for_each(|file| check_file(file)));
        }
    });
    check_session(files, "-all")
}

/// The byte at an offset.
type Fill = fn(usize) -> u8;

/// `len` bytes: `start`, then `fill` of each offset.
fn block(start: &[u8], len: usize, fill: Fill) -> Vec<u8> {
    let mut data = start.to_vec();
    data.extend((start.len()..len).map(fill));
    data
}

// Every version of AFInfo2 (0xb7), with each focus point layout: points as a
// bit map in the AFPointsUsed family, as one number in PrimaryAFPoint, and as
// a position in FocusPositionHorizontal and FocusPositionVertical.
#[test]
fn af_points_read_like_perl() {
    let mut cases: Vec<(&str, &str, [u8; 4])> = Vec::new();
    for method in [0, 1] {
        for schema in [0, 1, 2, 3] {
            cases.push(("NIKON D810", "0100", [method, 8, schema, 11]));
        }
        for schema in [0, 1, 2, 7] {
            cases.push(("NIKON D500", "0101", [method, 8, schema, 0]));
        }
    }
    cases.push(("NIKON D5500", "0100", [0, 0, 7, 1]));
    for (layout, point) in [(4, 1), (5, 22), (5, 82), (6, 40), (6, 115), (6, 0)] {
        cases.push(("NIKON 1 J4", "0200", [0, 129, layout, point]));
    }
    for schema in [1, 8, 9] {
        cases.push(("NIKON D780", "0300", [0, 0, schema, 0]));
    }
    for model in ["NIKON Z 50", "NIKON Z 6", "NIKON Z 7"] {
        cases.push((model, "0300", [2, 0, 8, 1]));
    }
    for model in ["NIKON Z 9", "NIKON Z f", "NIKON Z50_2"] {
        cases.push((model, "0400", [2, 197, 0, 0]));
        cases.push((model, "0400", [2, 193, 0, 1]));
    }
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (i, (model, version, fields)) in cases.into_iter().enumerate() {
        let start = [version.as_bytes(), &fields].concat();
        let fills: [(&str, Fill); 3] = if version >= "0300" && fields[3] == 1 {
            // focus positions of 256, 512 and 2816 in both directions
            [
                ("origin", |at| (at % 2) as u8),
                ("top left", |at| (at % 2 * 2) as u8),
                ("near center", |at| (at % 2 * 11) as u8),
            ]
        } else {
            [
                ("none", |_| 0),
                ("some", |at| (at * 37 + 5) as u8),
                ("all", |_| 0xff),
            ]
        };
        for (name, fill) in fills {
            let data = block(&start, 0x60, fill);
            let jpeg = nikon_jpeg(model, "II", &[(0xb7, 7, data.len() as u32, &data)]);
            files.push(dir.write(&format!("{i}-{name}.jpg"), &jpeg));
        }
    }
    let out = check(&files);
    for expected in [
        "(none)",
        "L of Center",
        "D from Center",
        "\"n/a\"",
        "F8 (Center)",
    ] {
        assert!(out.contains(expected), "{expected}");
    }
}

// The composite LensID from unencrypted LensData: a lens in the table, one
// that shares its ID with others, one whose LensFStops or LensIDNumber the
// table doesn't have, and one it doesn't have at all.
#[test]
fn lens_ids_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (i, (id, lens_type)) in [
        ([0x01, 0x58, 0x50, 0x50, 0x14, 0x14, 0x02], 0x00),
        ([0x26, 0x40, 0x7b, 0xa0, 0x34, 0x40, 0x1c], 0x02),
        ([0x01, 0x40, 0x50, 0x50, 0x14, 0x14, 0x02], 0x00),
        ([0xee, 0x58, 0x50, 0x50, 0x14, 0x14, 0x02], 0x00),
        ([0xee, 0xee, 0xee, 0xee, 0xee, 0xee, 0xee], 0x06),
    ]
    .into_iter()
    .enumerate()
    {
        let mut lens = block(b"0101", 0x13, |at| at as u8);
        lens[0x0b..0x12].copy_from_slice(&id);
        let jpeg = nikon_jpeg(
            "NIKON D70",
            "MM",
            &[
                (0x83, 1, 1, &[lens_type]),
                (0x98, 7, lens.len() as u32, &lens),
            ],
        );
        files.push(dir.write(&format!("{i}.jpg"), &jpeg));
    }
    let out = check(&files);
    assert_eq!(out.matches("\"Composite:LensID\"").count(), files.len());
}

// The tags of Nikon::Main that hold their own value, in both byte orders.
#[test]
fn main_tags_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (order, int16, power_up) in [
        ("II", u16::to_le_bytes as fn(u16) -> [u8; 2], 0xe807_u16),
        ("MM", u16::to_be_bytes, 0x07e8),
    ] {
        let words = |values: &[u16]| values.iter().flat_map(|&v| int16(v)).collect::<Vec<u8>>();
        let power_up = [&power_up.to_be_bytes()[..], &[2, 29, 12, 34, 56, 0]].concat();
        for (name, version, iso, crop) in [
            ("set", &b"0210"[..], [0, 200], &[1, 2, 3, 4, 5, 6, 7][..]),
            ("hi", b"\x02\x01\0\0", [1, 6400], &[99, 2, 3, 4, 5, 6, 7]),
            ("unset", b"0100", [0, 0], &[12]),
        ] {
            let (iso, crop) = (words(&iso), words(crop));
            let mode = words(&[0x31]);
            let entries: [Entry; 16] = [
                (0x01, 7, 4, version),
                (0x02, 3, 2, &iso),
                (0x04, 2, 8, b"RAW    \0"),
                (0x05, 2, 13, b"AUTO        \0"),
                (0x07, 2, 7, b"AF-S  \0"),
                (0x08, 2, 13, b"RED-EYE SLOW\0"),
                (0x0d, 7, 4, b"\xff\x01\x06\0"),
                (0x0e, 7, 4, b"\x05\x01\x0c\0"),
                (0x13, 3, 2, &iso),
                (0x1b, 3, (crop.len() / 2) as u32, &crop),
                (0x1d, 2, 8, b"NIKON 1\0"),
                (0x8b, 7, 4, b"\x40\x01\x0c\0"),
                (0x89, 3, 1, &mode),
                (0xa7, 4, 1, &[0xff; 4]),
                (0xac, 2, 11, b"VR-ON  \x01\0\0\0"),
                (0xb6, 7, 8, &power_up),
            ];
            let jpeg = nikon_jpeg("NIKON D70", order, &entries);
            files.push(dir.write(&format!("{order}-{name}.jpg"), &jpeg));
        }
    }
    let out = check(&files);
    for expected in [
        "\"MakerNotes:PowerUpTime\": \"2024:02:29 12:34:56\"",
        "\"MakerNotes:SerialNumber\": \"NIKON 1\"",
        "\"MakerNotes:Quality\": \"RAW\"",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

// Blocks whose tables have statement-level conversions: WorldTime, FileInfo
// in either byte order, FlashInfo with an unknown flash, LocationInfo in both
// text encodings, and the ShotInfo of a version Nikon doesn't encrypt.
#[test]
fn unencrypted_blocks_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    let mut place = [&b"0100\x02USA\x05"[..], &[0; 70]].concat();
    place[9..13].copy_from_slice(b"\0N\0Y");
    let mut utf8 = place.clone();
    utf8[4] = 1;
    utf8[9..13].copy_from_slice(b"Oslo");
    let blocks: [(u16, Vec<u8>); 9] = [
        (0x24, b"\xfd\xc6\x01\x02".to_vec()),
        (0x24, b"\x4a\x01\0\0".to_vec()),
        (0x39, place),
        (0x39, utf8),
        (0x91, block(b"0100", 40, |at| at as u8)),
        (0xa8, block(b"0100\x01\0\x09\x09", 24, |at| at as u8)),
        (0xa8, block(b"0103\x01\0\x05\x02", 40, |at| at as u8)),
        (0xb8, b"0100\0\0\x64\0\x01\0".to_vec()),
        (0xb8, b"0100\0\0\0\x64\0\x01".to_vec()),
    ];
    for (i, (tag, data)) in blocks.iter().enumerate() {
        for order in ["II", "MM"] {
            let jpeg = nikon_jpeg("NIKON D90", order, &[(*tag, 7, data.len() as u32, data)]);
            files.push(dir.write(&format!("{i}-{order}.jpg"), &jpeg));
        }
    }
    let out = check(&files);
    for expected in [
        "(Unknown model)",
        "\"NY",
        "\"Oslo",
        "\"MakerNotes:FileNumber\"",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

// Sub-IFD pointers of 64 bits, which ExifTool reads in the maker notes of any
// file whose Make is Apple: one whose sums with file positions stay exact
// reads like Perl, and one near the end of the range is Unsupported.
#[test]
fn far_sub_ifd_pointers_are_exact_or_unsupported() {
    let dir = Scratch::new();
    let mut near = Vec::new();
    for pointer in [100, 1 << 32, 1 << 40, 1 << 52, i64::MAX - 40, i64::MAX] {
        for tag in [0x11, 0xe10] {
            for (kind, build) in [("jpg", jpeg_with_exif as Build), ("tif", tiff_with)] {
                let note = type_2_note("MM", &[(tag, 16, 1, &pointer.to_be_bytes())]);
                let data = made_by(b"Apple\0", build, "iPhone", &note);
                let file = dir.write(&format!("{pointer}-{tag:x}.{kind}"), &data);
                if pointer <= 1 << 52 {
                    near.push(file);
                    continue;
                }
                let path = file.to_str().expect("UTF-8");
                let args = ["-j", "-struct", "-G", "-all", path].map(str::as_bytes);
                let error = exiftool_main(&args).expect_err(path);
                assert!(matches!(error, PerlError::Unsupported(_)), "{error}");
            }
        }
    }
    let out = check(&near);
    assert!(out.contains("Bad PreviewIFD"), "{out}");
}

/// Nikon Capture data: `entries` of a tag ID, the size to write and the value.
/// HistogramXML's value has 4 bytes more than its size, as Nikon writes it.
fn capture_data(entries: &[(u32, usize, &[u8])]) -> Vec<u8> {
    let mut data = vec![0; 22];
    for &(tag, size, value) in entries {
        data.extend(tag.to_le_bytes());
        data.extend([0; 14]);
        data.extend((size as u32 + 4).to_le_bytes());
        data.extend(value);
        if tag == 0x083a_1a25 {
            data.extend([0; 4]);
        }
    }
    data
}

// NikonCapture.pm: every tag of its main table, with short values and with
// blocks for the subdirectories, then data that ends early.
#[test]
fn nikon_capture_data_reads_like_perl() {
    let dir = Scratch::new();
    require_module("Image::ExifTool::NikonCapture").expect("the module");
    let main = package_var("%Image::ExifTool::NikonCapture::Main").expect("a table");
    let mut tags: Vec<u32> = hkeys(&main)
        .iter()
        .filter_map(|k| std::str::from_utf8(k).ok()?.parse().ok())
        .collect();
    tags.sort_unstable();
    assert!(tags.len() > 30, "{tags:?}");
    let value = block(
        b"",
        200,
        |at| if at % 8 == 6 { 0x40 } else { (at % 5) as u8 },
    );
    let mut cases: Vec<(String, Vec<u8>)> = Vec::new();
    for size in [1, 2, 4, 8, 200] {
        let entries: Vec<_> = tags.iter().map(|&t| (t, size, &value[..size])).collect();
        for (i, some) in entries.chunks(20).enumerate() {
            cases.push((format!("{size}-{i}"), capture_data(some)));
        }
    }
    let quick_fix = 0x4163_91c6;
    cases.extend([
        ("cut".into(), capture_data(&[(quick_fix, 9, &[1])])),
        ("empty".into(), capture_data(&[(quick_fix, 0, &[])])),
        ("header".into(), vec![0; 30]),
        ("short".into(), vec![0; 10]),
    ]);
    let mut files = Vec::new();
    for (name, data) in &cases {
        let jpeg = nikon_jpeg("NIKON D70", "MM", &[(0xe01, 7, data.len() as u32, data)]);
        files.push(dir.write(&format!("{name}.jpg"), &jpeg));
    }
    let out = check(&files);
    for expected in ["QuickFix", "CropLeft", "UnsharpCount"] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

// ProcessNikonCaptureOffsets: its three tags and an unknown one, no offsets,
// and more than the data holds, in both byte orders.
#[test]
fn nikon_capture_offsets_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    for order in ["II", "MM"] {
        let int16 = |v: u16| match order {
            "II" => v.to_le_bytes(),
            _ => v.to_be_bytes(),
        };
        let int32 = |v: u32| match order {
            "II" => v.to_le_bytes(),
            _ => v.to_be_bytes(),
        };
        for count in [0, 4, 5] {
            let mut data = [&b"0100"[..], &int16(count)].concat();
            for tag in 1..=4 {
                data.extend([int32(tag), int32(tag * 1000), int32(0)].concat());
            }
            let jpeg = nikon_jpeg("NIKON D70", order, &[(0xe0e, 7, 54, &data)]);
            files.push(dir.write(&format!("{order}-{count}.jpg"), &jpeg));
        }
    }
    let out = check(&files);
    assert_eq!(out.matches("SubIFD_Offset\": 3000").count(), 2, "{out}");
}

const SERIAL: &[u8] = b"2001234\0";
const COUNT: u32 = 0x0102_4567;

/// `plain` encrypted from `start` with [`SERIAL`] and [`COUNT`], which is
/// the same operation as decrypting it.
fn encrypted(plain: &[u8], start: i64) -> Vec<u8> {
    let count = Scalar::Int(COUNT.into());
    let mut data = plain.to_vec();
    Decryption::new(&Scalar::Int(2_001_234), &count)
        .expect("keys")
        .decrypt(&mut data, start, i64::MAX)
        .expect("a short block");
    data
}

/// A JPEG from `model` with little-endian maker notes holding `blocks` and
/// the keys to decrypt them.
fn keyed_jpeg(model: &str, blocks: &[(u16, &[u8])]) -> Vec<u8> {
    let count = COUNT.to_le_bytes();
    let mut entries: Vec<Entry> = vec![
        (0x07, 2, 5, b"AF-S\0"),
        (0x1d, 2, 8, SERIAL),
        (0x34, 3, 1, &[1, 0]),
        (0xa7, 4, 1, &count),
    ];
    entries.extend(blocks.iter().map(|&(tag, d)| (tag, 7, d.len() as u32, d)));
    entries.sort_by_key(|e| e.0);
    nikon_jpeg(model, "II", &entries)
}

// Decrypt far from where decryption started: the same bytes as Perl while its
// integers are exact, and Unsupported once they turn into floats.
#[test]
fn far_decryption_matches_perl() {
    let script = r#"
        use Image::ExifTool; use Image::ExifTool::Nikon;
        my $data = "\0" x 8;
        Image::ExifTool::Nikon::Decrypt(\$data, -$_, 0, 2001234, 0x01024567), print(
            unpack("H*", Image::ExifTool::Nikon::Decrypt(\$data, 0)), "\n") foreach @ARGV;
    "#;
    let distances = [1, 1000, 100_000_000, 250_000_000, 4_000_000_000i64];
    let perl = std::process::Command::new("perl")
        .arg("-I")
        .arg(repo().join("third-party/exiftool/lib"))
        .args(["-e", script])
        .args(distances.map(|n| n.to_string()))
        .output()
        .expect("perl");
    assert_eq!(String::from_utf8_lossy(&perl.stderr), "");
    let perl = String::from_utf8(perl.stdout).expect("hex digits");
    let keys = (Scalar::Int(2_001_234), Scalar::Int(COUNT.into()));
    for (n, perl) in distances.into_iter().zip(perl.lines()) {
        let mut data = vec![0; 8];
        let mut decryption = Decryption::new(&keys.0, &keys.1).expect("keys");
        decryption.decrypt(&mut data, -n, 0).expect("the start");
        let result = decryption.decrypt(&mut data, 0, 8);
        if n == 4_000_000_000 {
            assert!(result.is_err(), "{n}: {data:x?}, Perl {perl}");
            continue;
        }
        result.expect("exact integers");
        let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, perl, "{n}");
    }
}

// Every encrypted ShotInfo, ColorBalance and LensData version, filled with
// bytes that decrypt to arbitrary values, then the same blocks cut short.
#[test]
fn encrypted_blocks_read_like_perl() {
    let shot_info: [(&[u8], usize); 32] = [
        (b"0209", 2000),
        (b"0208", 2000),
        (b"0213", 2000),
        (b"0210", 5399),
        (b"0210", 5408),
        (b"0214", 5409),
        (b"0218", 5356),
        (b"0210", 5291),
        (b"0210", 5303),
        (b"0216", 5311),
        (b"0212", 5312),
        (b"0245", 2000),
        (b"0242", 2000),
        (b"0222", 2000),
        (b"0233", 2000),
        (b"0243", 2000),
        (b"0215", 6745),
        (b"0221", 8902),
        (b"0226", 11587),
        (b"0220", 4000),
        (b"0223", 12000),
        (b"0231", 12000),
        (b"0238", 2000),
        (b"0246", 2000),
        (b"0232", 2000),
        (b"0809", 2000),
        (b"0800", 2000),
        (b"0806", 2000),
        (b"0204", 1000),
        (b"0205", 1000),
        (b"0207", 1000),
        (b"0211", 1000),
    ];
    let color_balance: [&[u8]; 15] = [
        b"0100", b"0102", b"0103", b"0205", b"0209", b"0204", b"0211", b"0213", b"0215", b"0219",
        b"0220", b"0601", b"0180", b"0400", b"0299",
    ];
    let lens_data: [&[u8]; 9] = [
        b"0100", b"0101", b"0201", b"0204", b"0400", b"0402", b"0403", b"0800", b"0900",
    ];
    let fill: Fill = |at| (at * 73 + 11) as u8;
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (i, (version, len)) in shot_info.into_iter().enumerate() {
        let shot_info = block(version, len, fill);
        let color_balance = block(color_balance[i % 15], 700, fill);
        let lens_data = block(lens_data[i % 9], 0x100, fill);
        let blocks: [(u16, &[u8]); 3] = [
            (0x91, &shot_info),
            (0x97, &color_balance),
            (0x98, &lens_data),
        ];
        let jpeg = keyed_jpeg("NIKON D850", &blocks);
        files.push(dir.write(&format!("{i}.jpg"), &jpeg));
        let blocks = blocks.map(|(tag, data)| (tag, &data[..20]));
        let jpeg = keyed_jpeg("NIKON D850", &blocks);
        files.push(dir.write(&format!("{i}-short.jpg"), &jpeg));
    }
    let out = check(&files);
    for expected in ["\"MakerNotes:WB_", "\"MakerNotes:LensIDNumber\""] {
        assert!(out.contains(expected), "{expected}");
    }
}

/// ShotInfo with a table of offsets to `subs`: each names the place of its
/// offset in the table at `at` and the data it points to.
fn offset_shot_info(
    version: &[u8],
    firmware: &[u8],
    at: usize,
    subs: &[(usize, &[u8])],
) -> Vec<u8> {
    let mut plain = [version, firmware].concat();
    let end = subs.iter().map(|s| s.0 + 4).max().expect("a subdirectory");
    plain.resize(end, 0);
    plain[at..at + 4].copy_from_slice(&((end - at - 4) as u32 / 4).to_le_bytes());
    for &(place, data) in subs {
        let offset = plain.len() as u32;
        plain[place..place + 4].copy_from_slice(&offset.to_le_bytes());
        plain.extend(data);
    }
    encrypted(&plain, 4)
}

/// MenuInfo of a Z camera: the offset of its settings, then `len` of them.
fn menu_info(len: usize) -> Vec<u8> {
    let mut menu = vec![0; 0x20];
    menu[0x10] = 0x20;
    menu.extend((0..len).map(|at| (at % 7) as u8));
    menu
}

// ShotInfo whose table of offsets leads to its subdirectories, which each
// firmware version lays out differently: sequences on and off, the settings
// menus, the first focus area and the auto capture settings.
#[test]
fn shot_info_offsets_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    let mut add = |name: String, model: &str, data: &[u8]| {
        files.push(dir.write(&format!("{name}.jpg"), &keyed_jpeg(model, &[(0x91, data)])));
    };
    let some: Vec<u8> = (0..0x400).map(|at| (at * 37 + 5) as u8).collect();
    let menu = menu_info(3000);
    let mut sequence = vec![0; 0x60];
    for at in [0x20, 0x22, 0x24, 0x28, 0x2a, 0x2c] {
        sequence[at] = 2;
    }
    let still = vec![0; 0x60];
    for (firmware, model) in [
        (&b"01.00\0\0\0"[..], "NIKON Z 8"),
        (b"02.00\0\0\0", "NIKON Z 8"),
        (b"02.10\0\0\0", "NIKON Z 8"),
        (b"03.00\0\0\0", "NIKON Z 8"),
        (b"02.11\0\0\0", "NIKON Z 9"),
        (b"03.10\0\0\0", "NIKON Z 9"),
        (b"04.10\0\0\0", "NIKON Z 9"),
        (b"05.10\0\0\0", "NIKON Z 9"),
    ] {
        for (n, (seq, image_area, x, y)) in [
            (&sequence, 0, 20, 3),
            (&still, 1, 60, 0),
            (&sequence, 8, 50, 9),
            (&sequence, 4, 7, 8),
        ]
        .into_iter()
        .enumerate()
        {
            let mut focus: Vec<u8> = vec![2; 0x1000];
            focus[0x0be8..0x0bec].copy_from_slice(&[x, y, 3, 5]);
            let capture = [&[if n == 1 { 0 } else { 5 }, 7][..], &some[..0x100]].concat();
            let mut menu = menu.clone();
            menu[0x20..0x400].fill(image_area);
            let version = if model == "NIKON Z 8" {
                b"0806"
            } else {
                b"0805"
            };
            let data = offset_shot_info(
                version,
                firmware,
                0x24,
                &[
                    (0x30, seq),
                    (0x58, &focus),
                    (0x80, &capture),
                    (0x84, &some),
                    (0x8c, &menu),
                ],
            );
            let name = String::from_utf8_lossy(&firmware[..5]).into_owned();
            add(format!("{model}-{name}-{n}"), model, &data);
        }
    }
    for firmware in [b"01.20\0\0\0", b"01.30\0\0\0"] {
        for (n, balance) in [[0, 0], [255, 255], [128, 128], [140, 120], [116, 141]]
            .into_iter()
            .enumerate()
        {
            let mut portrait = some.clone();
            portrait[0xa0..0xa2].copy_from_slice(&balance);
            let subs = [
                (0x30, &sequence[..]),
                (0x38, &portrait),
                (0x98, &some),
                (0xa0, &menu),
            ];
            let data = offset_shot_info(b"0803", firmware, 0x24, &subs);
            let name = String::from_utf8_lossy(&firmware[..5]).into_owned();
            add(format!("Z7II-{name}-{n}"), "NIKON Z 7_2", &data);
        }
    }
    let version = b"01.00\0\0\0";
    // (the place after the last known one is an offset no tag describes)
    let d6: [(usize, &[u8]); 4] = [
        (0x30, &sequence),
        (0x9c, &some),
        (0xa4, &some),
        (0xa8, &some),
    ];
    add(
        "D6".into(),
        "NIKON D6",
        &offset_shot_info(b"0246", version, 0x24, &d6),
    );
    let tables: [(&str, &[u8; 4], &[usize]); 5] = [
        (
            "NIKON D500",
            b"0238",
            &[0x10, 0x14, 0x2c, 0x50, 0x58, 0xa0, 0xa8],
        ),
        ("NIKON D810", b"0233", &[0x10, 0x24, 0x38, 0x40, 0x84]),
        ("NIKON D850", b"0243", &[0x10, 0x4c, 0x58, 0xa0]),
        ("NIKON D7500", b"0242", &[0xa0]),
        ("NIKON Z6_3", b"0809", &[0x88, 0x90]),
    ];
    for (model, version_id, places) in tables {
        let at = if model == "NIKON Z6_3" { 0x24 } else { 0x0c };
        for (name, len) in [("whole", 0x400), ("short", 0x18)] {
            let subs: Vec<(usize, &[u8])> = places.iter().map(|&p| (p, &some[..len])).collect();
            let data = offset_shot_info(version_id, version, at, &subs);
            add(format!("{model}-{name}"), model, &data);
        }
    }
    // offsets that lie outside the data, and a table that does
    let mut plain = encrypted(&offset_shot_info(b"0246", version, 0x24, &d6), 4);
    plain[0x30..0x34].copy_from_slice(&[0xf0, 0xff, 0xff, 0xff]);
    plain[0x9c..0xa0].copy_from_slice(&[1, 0, 0, 0]);
    add("far".into(), "NIKON D6", &encrypted(&plain, 4));
    plain[0x24..0x28].copy_from_slice(&[0xff; 4]);
    add("many".into(), "NIKON D6", &encrypted(&plain, 4));
    let out = check(&files);
    for expected in [
        "\"On: Interval 2 of ",
        "\"On: Frame 2 of ",
        "\"MakerNotes:PortraitImpressionBalance\": \"Yellow: 3.0 Brightness: -2.0\"",
        "\"MakerNotes:AFAreaInitialXPosition\"",
        "\"MakerNotes:AutoCaptureCriteria\": \"Distance, Motion, Subject Detection\"",
        "\"ExifTool:Warning\": \"[minor] Data too short for ",
    ] {
        assert!(out.contains(expected), "{expected}");
    }
}

// Encrypted data without a key, or with one that isn't a number.
#[test]
fn missing_keys_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    let shot_info = block(b"0209", 2000, |at| at as u8);
    let serial: Entry = (0x1d, 2, 8, SERIAL);
    let count: Entry = (0xa7, 4, 1, &[1, 2, 3, 0]);
    let cases: [(&str, &[Entry]); 6] = [
        ("neither", &[]),
        ("serial", &[serial]),
        ("count", &[count]),
        ("bad count", &[serial, (0xa7, 9, 1, &[0xff; 4])]),
        ("text serial", &[(0x1d, 2, 8, b"NO 1234\0"), count]),
        ("undef serial", &[(0x1d, 7, 3, b"1 2"), count]),
    ];
    for (name, keys) in cases {
        for model in ["NIKON D50", "NIKON D40X"] {
            let mut entries = vec![(0x91, 7, 2000, &shot_info[..])];
            entries.extend(keys);
            entries.sort_by_key(|e: &Entry| e.0);
            let jpeg = nikon_jpeg(model, "MM", &entries);
            files.push(dir.write(&format!("{name}-{model}.jpg"), &jpeg));
        }
    }
    let out = check(&files);
    // (PrescanExif gives a missing SerialNumber a default key)
    for expected in ["no ShutterCount key", "invalid ShutterCount key"] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

// NikonSettings: every tag ID with a few values, then a directory with fewer
// entries than its count, one with more, one with an unknown format and one
// too short for its header.
#[test]
fn settings_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    let settings = |count: u32, entries: &[(u16, u8, u32)]| {
        let mut data = [*b"0100", [2, 0, 0, 0], *b"0100", [5, 0, 0, 0], *b"0110"].concat();
        data.extend(count.to_le_bytes());
        for &(tag, format, value) in entries {
            data.extend(tag.to_le_bytes());
            data.extend([0, format]);
            data.extend(value.to_le_bytes());
        }
        data
    };
    let mut cases = vec![
        ("missing", settings(5, &[(1, 4, 1), (2, 4, 2)])),
        ("unused", settings(1, &[(1, 4, 1), (2, 4, 2)])),
        ("format", settings(3, &[(1, 4, 1), (0x2a, 3, 2), (2, 4, 2)])),
        ("header", settings(1, &[])[..23].to_vec()),
    ];
    for (name, value) in [("0", 0), ("1", 1), ("2", 2), ("9", 9), ("max", u32::MAX)] {
        let all: Vec<_> = (0..0x200).map(|tag| (tag, 4, value)).collect();
        cases.push((name, settings(0x200, &all)));
    }
    for (name, data) in &cases {
        for model in ["NIKON D6", "NIKON Z 7", "NIKON Z 50", "NIKON D850"] {
            let jpeg = keyed_jpeg(model, &[(0x4e, data)]);
            files.push(dir.write(&format!("{name}-{model}.jpg"), &jpeg));
        }
    }
    let out = check(&files);
    for expected in [
        "[minor] Missing 3 NikonSettings entries",
        "[minor] Unused space in NikonSettings directory",
        "Unknown format $fmt for NikonSettings tag 0x002a",
    ] {
        assert!(out.contains(expected), "{expected}");
    }
}

// Maker notes without a TIFF header: the oldest layout, with its own header,
// and a bare IFD in either byte order.
#[test]
fn older_maker_notes_read_like_perl() {
    let dir = Scratch::new();
    let ifd = |order: &str, entries: &[Entry]| tiff_with(order, entries, &[])[8..].to_vec();
    let type_1: [Entry; 3] = [
        (0x03, 3, 1, &[2, 0]),
        (0x04, 3, 1, &[1, 0]),
        (0x07, 3, 1, &[0, 0]),
    ];
    let type_1 = [b"Nikon\0\x01\0", &ifd("II", &type_1)[..]].concat();
    let bare: [Entry; 3] = [
        (0x01, 7, 4, b"0100"),
        (0x04, 2, 4, b"RAW\0"),
        (0x05, 2, 4, b"SUN\0"),
    ];
    let mut files = Vec::new();
    for (name, model, note) in [
        ("type 1", "E950", type_1),
        ("bare II", "NIKON D1X", ifd("II", &bare)),
        ("bare MM", "NIKON D1", ifd("MM", &bare)),
    ] {
        let jpeg = with_note(jpeg_with_exif, model, &note);
        files.push(dir.write(&format!("{name}.jpg"), &jpeg));
    }
    let out = check(&files);
    assert!(out.contains("\"MakerNotes:ColorMode\""), "{out}");
    assert_eq!(out.matches("\"MakerNotes:Quality\": \"RAW\"").count(), 2);
}

// DoProcessTIFF: a file named NRW is a NEF if it has a NEFLinearizationTable.
#[test]
fn a_nef_misidentified_as_nrw_reads_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (name, tag) in [("nef", 0x96), ("nrw", 0x95)] {
        let note = type_2_note("MM", &[(tag, 7, 6, b"\x44\x20ABCD")]);
        let tiff = with_note(tiff_with, "NIKON D70", &note);
        files.push(dir.write(&format!("{name}.nrw"), &tiff));
    }
    let out = check(&files);
    for expected in ["\"File:FileType\": \"NEF\"", "\"File:FileType\": \"NRW\""] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}
