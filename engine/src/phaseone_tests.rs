//! PhaseOne.pm ports against vendored ExifTool: TIFF, JPEG and DNG files
//! whose maker notes are Phase One directories built here, and ExifTool's own
//! IIQ file, read by both and compared.

use std::path::Path;

use crate::dng_tests::{adobe, record};
use crate::exif_tests::tiff_with;
use crate::icc_profile_tests::Scratch;
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::{assert_has, check, literal, photostructure};
use crate::request_tests::{check_every_way, command, vendored};
use crate::sony_tests::jpeg_from;

/// What an entry has after its tag and format.
enum Value {
    /// This value, with its size: in the entry if it fits, else at an offset.
    Of(Vec<u8>),
    /// This size and these last four bytes, as an integer.
    Raw(u32, u32),
}

/// Tag, format size and value. (A SensorCalibration entry has no format.)
type Entry = (u32, u32, Value);

const MAIN: u32 = 16;
const CALIBRATION: u32 = 12;

fn int32(order: &str, n: u32) -> [u8; 4] {
    match order {
        "II" => n.to_le_bytes(),
        _ => n.to_be_bytes(),
    }
}

fn ints(order: &str, values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|&n| int32(order, n)).collect()
}

fn floats(order: &str, values: &[f32]) -> Vec<u8> {
    let bits: Vec<u32> = values.iter().map(|v| v.to_bits()).collect();
    ints(order, &bits)
}

fn int16s(order: &str, values: &[i16]) -> Vec<u8> {
    let bytes = |n: &i16| match order {
        "II" => n.to_le_bytes(),
        _ => n.to_be_bytes(),
    };
    values.iter().flat_map(bytes).collect()
}

/// The first eight bytes of a directory.
fn magic(order: &str, entry_size: u32) -> &'static [u8; 8] {
    match (order, entry_size) {
        ("II", MAIN) => b"IIIITwaR",
        (_, MAIN) => b"MMMMRawT",
        ("II", _) => b"IIII\x01\0\0\0",
        _ => b"MMMM\0\0\0\x01",
    }
}

/// A directory with its values before its entries, as cameras write it.
fn directory(order: &str, entry_size: u32, entries: &[Entry]) -> Vec<u8> {
    let mut data = [&magic(order, entry_size)[..], &[0; 4]].concat();
    let mut dir = ints(order, &[entries.len() as u32, 0]);
    for (tag, format, value) in entries {
        dir.extend(int32(order, *tag));
        if entry_size == MAIN {
            dir.extend(int32(order, *format));
        }
        match value {
            Value::Raw(size, last) => dir.extend(ints(order, &[*size, *last])),
            Value::Of(value) => {
                dir.extend(int32(order, value.len() as u32));
                if value.len() <= 4 {
                    let mut value = value.clone();
                    value.resize(4, 0);
                    dir.extend(value);
                } else {
                    dir.extend(int32(order, data.len() as u32));
                    data.extend(value);
                    data.resize(data.len().next_multiple_of(4), 0);
                }
            }
        }
    }
    let start = int32(order, data.len() as u32);
    data[8..12].copy_from_slice(&start);
    data.extend(dir);
    data
}

/// The entry after which a reader that goes on has read the whole directory.
fn last_entry(order: &str) -> Entry {
    (0x0113, 4, Value::Of(ints(order, &[4242])))
}

const LAST: &str = "\"MakerNotes:ImageNumber\": 4242";

/// Main entries, then [`last_entry`].
fn main_dir(order: &str, entries: Vec<Entry>) -> Vec<u8> {
    let mut entries = entries;
    entries.push(last_entry(order));
    directory(order, MAIN, &entries)
}

/// A TIFF of a digital back, with these maker notes.
fn tiff(order: &str, note: &[u8]) -> Vec<u8> {
    let count = note.len() as u32;
    let exif = [(0x927c, 7, count, note), (0xa002, 4, 1, &[1, 2, 2, 1])];
    let ifd0 = [
        (0x10f, 2, 10, &b"Phase One\0"[..]),
        (0x110, 2, 5, b"P 0x\0"),
    ];
    tiff_with(order, &ifd0, &[(0x8769, &exif)])
}

/// Read each (name, maker notes) in a TIFF, whose byte order alternates, all in
/// one session for each request, and return ExifTool's output for both requests.
fn check_notes<S: AsRef<str>>(notes: &[(S, Vec<u8>)]) -> (String, String) {
    let named: Vec<(String, Vec<u8>)> = notes
        .iter()
        .zip(["II", "MM"].iter().cycle())
        .map(|((name, note), order)| {
            let name = name.as_ref().replace(' ', "_");
            (format!("{name}.iiq"), tiff(order, note))
        })
        .collect();
    let files: Vec<_> = named
        .iter()
        .map(|(n, data)| (n.as_str(), data.clone()))
        .collect();
    check(&files)
}

/// How many of `out`'s lines have this text.
fn count(out: &str, text: &str) -> usize {
    out.lines().filter(|line| line.contains(text)).count()
}

#[test]
fn vendored_sample_matches_perl() {
    let file = vendored("PhaseOne.iiq");
    let file = Path::new(&file);
    check_every_way(vec![literal(file), photostructure(file)]);
}

// Every tag of the main table, with the format size that cameras give it.
#[test]
fn every_main_tag_matches_perl() {
    let mut notes = Vec::new();
    for order in ["II", "MM"] {
        let int = |tag, n: u32| (tag, 4, Value::Of(ints(order, &[n])));
        let float = |tag, values: &[f32]| (tag, 4, Value::Of(floats(order, values)));
        let text = |tag, s: &str| (tag, 1, Value::Of([s.as_bytes(), b"\0"].concat()));
        let matrix = [1.28, -0.28, 0.0, -0.05, 1.18, -0.13, 0.0, -0.25, 1.25];
        let entries = vec![
            (0x010f, 1, Value::Of(b"some raw data".to_vec())),
            int(0x0100, 6),
            text(0x0102, "AB001234"),
            int(0x0105, 100),
            float(0x0106, &matrix),
            float(0x0107, &[1.5, 1.0, 1.25]),
            int(0x0108, 7372),
            int(0x0109, 5536),
            int(0x010a, 36),
            int(0x010b, 6),
            int(0x010c, 7320),
            int(0x010d, 5484),
            int(0x010e, 6),
            int(0x0112, 1_100_000_000),
            text(0x0203, "Some software 1.0"),
            text(0x0204, "A back"),
            float(0x0210, &[37.125]),
            float(0x0211, &[-3.5]),
            int(0x0212, 1_100_000_001),
            (0x021c, 4, Value::Of(ints(order, &[1, 2, 3]))),
            int(0x021d, 1024),
            int(0x0222, 3696),
            (0x0223, 2, Value::Of(int16s(order, &[1, 2, 3, 4]))),
            (0x0225, 2, Value::Of(int16s(order, &[1, 2, 3, 4]))),
            float(0x0226, &matrix),
            float(0x022b, &[1.5]),
            (0x0258, 2, Value::Of(int16s(order, &[5]))),
            (0x025a, 2, Value::Of(int16s(order, &[6]))),
            text(0x0262, "a sequence"),
            int(0x0263, 6),
            int(0x0264, 2),
            int(0x0265, 9),
            float(0x0267, &[0.25]),
            text(0x0301, "Firmware 1.2.3"),
            float(0x0400, &[7.0]),
            float(0x0401, &[4.97]),
            float(0x0402, &[-0.3333]),
            float(0x0403, &[80.0]),
            text(0x0410, "A camera"),
            text(0x0412, "A lens 80/2.8"),
            float(0x0414, &[2.97]),
            float(0x0415, &[9.0]),
            text(0x0455, "A viewfinder"),
        ];
        notes.push((order, main_dir(order, entries)));
    }
    let (out, _) = check_notes(&notes);
    for expected in [
        LAST,
        "\"MakerNotes:RawData\": \"(Binary data 13 bytes",
        "\"MakerNotes:CameraOrientation\": \"Rotate 270 CW\"",
        "\"MakerNotes:SerialNumber\": \"AB001234\"",
        "\"MakerNotes:ColorMatrix1\": \"1.280 -0.280 0.000 -0.050",
        "\"MakerNotes:WB_RGBLevels\": \"1.5 1 1.25\"",
        "\"MakerNotes:RawFormat\": \"IIQ Sv2\"",
        "\"MakerNotes:DateTimeOriginal\": \"2004:11:09 11:33:20\"",
        "\"MakerNotes:SensorTemperature\": \"37.12 C\"",
        "\"MakerNotes:SequenceKind\": \"Focus Stacking\"",
        "\"MakerNotes:ShutterSpeedValue\": \"1/128\"",
        "\"MakerNotes:ExposureCompensation\": -0.333",
        "\"MakerNotes:LensModel\": \"A lens 80/2.8\"",
        "\"MakerNotes:Viewfinder\": \"A viewfinder\"",
    ] {
        assert_eq!(count(&out, expected), 2, "{expected} in {out}");
    }
    assert!(!out.contains("UnknownDate"), "{out}");
}

// Each format size, known or not, on a tag with no format of its own (ISO)
// and on two with one, with a value in the entry and at an offset.
#[test]
fn format_sizes_match_perl() {
    let mut notes = Vec::new();
    for order in ["II", "MM"] {
        for format in [0, 1, 2, 3, 4, 5, 8, 0x100, 0x8000_0000, u32::MAX] {
            for (kind, value) in [
                ("one", ints(order, &[0x3132_3334])),
                ("many", ints(order, &[0x3132_3334, 7, 0xffff_fffe])),
                ("odd", b"12345".to_vec()),
                ("short", b"6".to_vec()),
            ] {
                let entry = |tag| (tag, format, Value::Of(value.clone()));
                let entries = vec![entry(0x0105), entry(0x0402), entry(0x0412)];
                let name = format!("{order} {format} {kind}");
                notes.push((name, main_dir(order, entries)));
            }
        }
    }
    let (out, _) = check_notes(&notes);
    assert_eq!(count(&out, LAST), notes.len(), "{out}");
    let warning =
        "\"ExifTool:Warning\": \"[minor] Unrecognized PhaseOne format size 4294967295 [x3]\"";
    assert_has(&out, &[warning]);
}

// An int32s whose bits have a floating point exponent from 121 to 139 is
// read as a float: the first of several values decides for all of them.
#[test]
fn integers_and_floats_match_perl() {
    let mut notes = Vec::new();
    for order in ["II", "MM"] {
        let mut entries = Vec::new();
        for exponent in [0, 119, 120, 121, 127, 139, 140, 141, 255] {
            for sign in [0, 0x8000_0000] {
                let bits = sign | exponent << 23 | 0x12345;
                entries.push(ints(order, &[bits]));
                entries.push(ints(order, &[bits, 1, 0x3f80_0000]));
            }
        }
        // (a second value never decides)
        entries.push(ints(order, &[1, 0x3f80_0000]));
        // (a last value that is cut short)
        entries.push([&ints(order, &[0x3f80_0000, 0x4000_0000])[..], b"abc"].concat());
        entries.push(ints(order, &[0x7fc0_0000, 0x7f80_0000, 0xff80_0000]));
        entries.push(ints(order, &[0x3f80_0000, 0x7fc0_0000, 0x7f80_0000]));
        entries.push(ints(order, &[0x7fff_ffff]));
        entries.push(ints(order, &[u32::MAX]));
        for (i, value) in entries.into_iter().enumerate() {
            let entries = vec![(0x0105, 4, Value::Of(value))];
            notes.push((format!("{order} {i}"), main_dir(order, entries)));
        }
    }
    let (out, _) = check_notes(&notes);
    assert_eq!(count(&out, LAST), notes.len(), "{out}");
    assert_has(
        &out,
        &["\"MakerNotes:ISO\": \"1.00888884067535 1.40129846432482e-45 1\""],
    );
}

// Counts of entries that ExifTool accepts, 2 to 300, and that it doesn't,
// and directories that start at the end of the notes or past it.
#[test]
fn directory_bounds_match_perl() {
    let iso = |order: &str, n| -> Entry { (0x0105, 4, Value::Of(ints(order, &[n]))) };
    let mut notes = Vec::new();
    for order in ["II", "MM"] {
        let many = |n: u32| {
            directory(
                order,
                MAIN,
                &(0..n).map(|i| iso(order, i)).collect::<Vec<_>>(),
            )
        };
        for n in [0, 1, 2, 300, 301] {
            notes.push((format!("{order} {n} entries"), many(n)));
        }
        // the first of five entries is at 20
        let with = |at: usize, n: u32| {
            let mut note = many(5);
            note[at..at + 4].copy_from_slice(&int32(order, n));
            note
        };
        let len = many(5).len() as u32;
        assert_eq!(len, 12 + 8 + 5 * MAIN);
        for n in [3, 6, 0x1000_0000, 0x1000_0005, u32::MAX] {
            notes.push((format!("{order} count {n}"), with(12, n)));
        }
        for start in [
            0,
            4,
            8,
            13,
            28,
            len - 9,
            len - 8,
            len - 7,
            len,
            u32::MAX - 8,
            u32::MAX,
        ] {
            notes.push((format!("{order} start {start}"), with(8, start)));
        }
        for cut in [1, 2, 80, 88, 89] {
            let note = many(5)[..len as usize - cut].to_vec();
            notes.push((format!("{order} cut {cut}"), note));
        }
        for size in [8, 11, 12, 13, 20] {
            notes.push((format!("{order} first {size}"), many(5)[..size].to_vec()));
        }
        // bytes after the directory, and entries of the other table's size
        notes.push((format!("{order} more"), [many(5), vec![0xff; 99]].concat()));
        let mut other = directory(
            order,
            CALIBRATION,
            &[iso(order, 1), iso(order, 2), iso(order, 3)],
        );
        other[..8].copy_from_slice(magic(order, MAIN));
        notes.push((format!("{order} entry size"), other.clone()));
        other.resize(200, 0);
        notes.push((format!("{order} entry size padded"), other));
    }
    let (out, _) = check_notes(&notes);
    assert_has(&out, &["\"MakerNotes:ISO\": 299", "\"MakerNotes:ISO\": 4"]);
    assert!(!out.contains("\"MakerNotes:ISO\": 300"), "{out}");
}

// Sizes of zero, up to the largest an entry can have, and values that end at
// the end of the notes or past it, near 2**32 too.
#[test]
fn value_bounds_match_perl() {
    let mut notes = Vec::new();
    for order in ["II", "MM"] {
        // (the entries end at 12 + 8 + 2 * 16 = 52, and 8 bytes follow)
        let one = |tag, format, size, last| {
            let entries = vec![(tag, format, Value::Raw(size, last))];
            [main_dir(order, entries), b"\x01\x02\x03\x04abcd".to_vec()].concat()
        };
        for tag in [0x0105, 0x0402, 0x0412, 0x0110, 0x9999] {
            for (size, last) in [
                (0, 0),
                (0, 0x3f80_0000),
                (0, u32::MAX),
                (1, 0x3132_3334),
                (2, 0x3132_3334),
                (3, 0x3132_3334),
                (4, 0x3132_3334),
                (5, 0),
                (8, 52),
                (8, 53),
                (9, 51),
                (60, 0),
                (61, 0),
                (8, 0x7fff_ffff),
                (8, u32::MAX),
                (u32::MAX - 60, 60),
                (0x7fff_ffff, 0),
                (0x7fff_ffff, u32::MAX),
                (0x8000_0000, 0),
                (u32::MAX, u32::MAX),
            ] {
                let name = format!("{order} {tag:x} {size:x} {last:x}");
                notes.push((name, one(tag, 4, size, last)));
            }
        }
    }
    let (out, _) = check_notes(&notes);
    assert_has(
        &out,
        &[
            "\"ExifTool:Warning\": \"Invalid size for PhaseOne IFD entry 0\"",
            "\"ExifTool:Warning\": \"Invalid offset 0x0035 for PhaseOne IFD entry 0\"",
            "\"ExifTool:Warning\": \"Invalid offset 0xffffffff for PhaseOne IFD entry 0\"",
            "\"MakerNotes:ISO\": \"\"",
        ],
    );
}

// The conversions, on values that they know, on others, and on several.
#[test]
fn conversions_match_perl() {
    let mut notes = Vec::new();
    let order = "II";
    let int = |n: u32| ints(order, &[n]);
    let float = |v: f32| floats(order, &[v]);
    let odd = [
        0.0,
        -0.0,
        0.5,
        -1.0,
        99.99,
        100.0,
        -100.0,
        -99.0,
        1e10,
        -1e30,
        f32::MAX,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ];
    for tag in [
        0x0106, 0x0107, 0x0210, 0x0226, 0x0267, 0x0400, 0x0401, 0x0402, 0x0403, 0x0414, 0x0415,
    ] {
        let values = odd.map(float);
        let several = [
            floats(order, &[1.5, 2.5]),
            floats(order, &[0.1; 12]),
            vec![],
        ];
        for (i, value) in values.into_iter().chain(several).enumerate() {
            notes.push((format!("{tag:x} float {i}"), tag, value));
        }
    }
    for n in [0, 1, 3, 4, 7, 0x100, u32::MAX, 0x3f80_0000, 0x7fff_ffff] {
        notes.push((format!("100 int {n}"), 0x0100, int(n)));
    }
    notes.push(("100 several".into(), 0x0100, ints(order, &[1, 2])));
    notes.push(("100 none".into(), 0x0100, vec![]));
    for n in (0..=9).chain([u32::MAX]) {
        notes.push((format!("10e int {n}"), 0x010e, int(n)));
        notes.push((format!("263 int {n}"), 0x0263, int(n)));
    }
    for n in [0, 1, 0x7fff_ffff, 0x8000_0000, u32::MAX] {
        notes.push((format!("112 int {n}"), 0x0112, int(n)));
    }
    notes.push(("112 several".into(), 0x0112, ints(order, &[1, 2])));
    notes.push(("112 none".into(), 0x0112, vec![]));
    for (name, text) in [
        ("null first", &b"\0abcdef"[..]),
        ("null", b"abc\0def"),
        ("no null", b"abcdef"),
        ("latin", b"caf\xe9 \xff"),
        ("spaces", b"  abc  \0"),
        ("number", b"0042\0"),
        ("lines", b"a\r\nb\x01\x02"),
    ] {
        notes.push((format!("412 {name}"), 0x0412, text.to_vec()));
    }
    let notes: Vec<_> = notes
        .into_iter()
        .map(|(name, tag, value)| (name, main_dir(order, vec![(tag, 4, Value::Of(value))])))
        .collect();
    let (out, _) = check_notes(&notes);
    assert_eq!(count(&out, LAST), notes.len(), "{out}");
}

/// A SensorCalibration directory with every tag of its table.
fn calibration(order: &str) -> Vec<u8> {
    let entry = |tag, value: &[u8]| (tag, 0, Value::Of(value.to_vec()));
    let coefficients = [0.5, -1.25e-7, 3e8, 0.0];
    let formatted = [order.as_bytes(), &[0, 4], &floats(order, &[1.5, 2.5])].concat();
    directory(
        order,
        CALIBRATION,
        &[
            entry(0x0400, b"some defects"),
            entry(0x0401, b"a flat field"),
            entry(0x0404, b"IGNORE\0"),
            entry(0x0407, b"CD005678\0"),
            entry(0x0408, &floats(order, &[1.0, 2.0])),
            entry(0x040b, b"another flat field"),
            entry(0x0410, b"one more"),
            entry(0x0413, &[0; 8]),
            entry(0x0414, &formatted),
            entry(0x0419, &floats(order, &coefficients)),
            entry(0x041a, &floats(order, &coefficients[1..])),
            entry(0x041e, &formatted),
            entry(0x0999, b"unknown"),
        ],
    )
}

// A SensorCalibration directory in either order inside notes of either
// order, and ones that ExifTool refuses. It goes on with the main entries.
#[test]
fn sensor_calibration_matches_perl() {
    let mut notes = Vec::new();
    for order in ["II", "MM"] {
        let with =
            |format, value: Vec<u8>| main_dir(order, vec![(0x0110, format, Value::Of(value))]);
        let mut push = |name: &str, note| notes.push((format!("{order} {name}"), note));
        for inner in ["II", "MM"] {
            let whole = calibration(inner);
            push(&format!("whole {inner}"), with(4, whole.clone()));
            push(&format!("format 1 {inner}"), with(1, whole.clone()));
            push(&format!("format 3 {inner}"), with(3, whole.clone()));
            for cut in [1, 12, whole.len() - 8, whole.len() - 11, whole.len() - 12] {
                let value = whole[..whole.len() - cut].to_vec();
                push(&format!("cut {inner} {cut}"), with(4, value));
            }
            // a main directory's header, version 2, and no directory at all
            for (name, magic) in [
                ("main", magic(inner, MAIN)),
                ("version", b"IIII\x02\0\0\0"),
                ("mixed", b"MMMM\x01\0\0\0"),
                ("zero", &[0; 8]),
            ] {
                let mut value = whole.clone();
                value[..8].copy_from_slice(magic);
                push(&format!("{name} {inner}"), with(4, value));
            }
            let raw = |size, last| {
                let entries = [
                    (0x0407, 0, Value::Raw(size, last)),
                    (0x0419, 0, Value::Of(floats(inner, &[1.5]))),
                ];
                with(4, directory(inner, CALIBRATION, &entries))
            };
            for (size, last) in [
                (0, 0),
                (3, 0x3132_3334),
                (4, 0x3132_3334),
                (20, 0),
                (20, 40),
                (0x7fff_ffff, 1),
                (0x8000_0000, 1),
                (u32::MAX, u32::MAX),
            ] {
                push(&format!("raw {inner} {size:x} {last:x}"), raw(size, last));
            }
            // two directories, apart and at the same offset
            let twice = |last: Option<u32>| {
                let again = match last {
                    Some(at) => Value::Raw(whole.len() as u32, at),
                    None => Value::Of(whole.clone()),
                };
                let first = (0x0110, 4, Value::Of(whole.clone()));
                main_dir(order, vec![first, (0x0110, 4, again)])
            };
            push(&format!("twice {inner}"), twice(None));
            push(&format!("same {inner}"), twice(Some(12)));
            // main entries inside of it, and its own in the main directory
            let main = [(0x0105, 4, Value::Of(ints(inner, &[5]))), last_entry(inner)];
            push(
                &format!("main in it {inner}"),
                with(4, directory(inner, CALIBRATION, &main)),
            );
        }
        push("empty", with(4, vec![]));
        push("in the entry", with(4, b"IIII".to_vec()));
        push("short", with(4, b"IIII\x01\0\0\0\0\0\0".to_vec()));
        push("header", with(4, b"IIII\x01\0\0\0\0\0\0\0".to_vec()));
    }
    let (out, _) = check_notes(&notes);
    assert_eq!(count(&out, LAST), notes.len(), "{out}");
    assert_has(
        &out,
        &[
            "\"MakerNotes:SerialNumber\": \"CD005678\"",
            "\"MakerNotes:SensorDefects\": \"(Binary data 12 bytes",
            "\"MakerNotes:LinearizationCoefficients1\": \"0.5 -1.25e-07 3e+08 0\"",
            "Unrecognized SensorCalibration directory version",
            "Invalid size for SensorCalibration IFD entry 0",
            "Invalid offset 0x0028 for SensorCalibration IFD entry 0",
            "SensorCalibration pointer references previous SensorCalibration directory",
        ],
    );
}

// An empty SensorCalibration entry has a DirLen of zero, for which
// ProcessPhaseOne takes all the notes from the entry's last four bytes on.
#[test]
fn an_empty_calibration_entry_reads_what_follows_it() {
    for order in ["II", "MM"] {
        // the directory's first four bytes are in the entry, and it goes on in
        // the entries after that one
        let inner = calibration(order);
        let mut note = [&magic(order, MAIN)[..], &int32(order, 12)].concat();
        note.extend(ints(order, &[2, 0]));
        note.extend(ints(order, &[0x0110, 4, 0]));
        note.extend(&inner);
        let (out, _) = check_notes(&[("empty", note)]);
        let serial = "\"MakerNotes:SerialNumber\": \"CD005678\"";
        assert_eq!(count(&out, serial), 1, "{out}");
    }
}

// Notes that only look like Phase One's, or only just are.
#[test]
fn other_notes_match_perl() {
    let mut notes = Vec::new();
    for order in ["II", "MM"] {
        let iso: Entry = (0x0105, 4, Value::Of(ints(order, &[100])));
        let whole = main_dir(order, vec![iso]);
        for (i, magic) in [
            b"IIII\0waR",
            b"IIII\nwaR",
            b"IIII\xffwaR",
            b"IIIITwar",
            b"IIIIRawT",
            b"IIIMTwaR",
            b"MMMMRaw\0",
            b"MMMMRaw\n",
            b"MMMMTwaR",
            b"MMMMraw ",
            b" IIIITwa",
        ]
        .iter()
        .enumerate()
        {
            let mut note = whole.clone();
            note[..8].copy_from_slice(*magic);
            notes.push((format!("{order} {i}"), note));
        }
    }
    notes.push(("only the text".into(), b"IIIITwaR".to_vec()));
    notes.push(("less".into(), b"MMMMRaw".to_vec()));
    let (out, _) = check_notes(&notes);
    // (the first three of II and two of MM)
    assert_eq!(count(&out, LAST), 5, "{out}");
}

/// Notes whose RawData has this size, `n` bytes in all.
fn notes_of_size(raw: usize, n: usize) -> Vec<u8> {
    let data = (0..raw).map(|i| (i % 251) as u8).collect();
    let mut note = main_dir("II", vec![(0x010f, 1, Value::Of(data))]);
    assert!(note.len() <= n);
    note.resize(n, 0);
    note
}

// Notes of more than 1,000,000 bytes make the file an IIQ whatever its name,
// and ImageSize come from the Exif size.
#[test]
fn large_notes_make_an_iiq_file() {
    let file = |raw, n| tiff("II", &notes_of_size(raw, n));
    let files = [
        ("at.tif", file(900_000, 1_000_000)),
        ("over.tif", file(900_000, 1_000_001)),
        ("over.iiq", file(100_001, 1_000_001)),
        ("over.dng", file(100_000, 1_000_001)),
        ("over", file(1_000_000, 1_100_000)),
        // (more than ProcessExif's BINARY_DATA_LIMIT)
        ("huge.tif", file(11_000_000, 11_000_100)),
    ];
    let (out, hashes) = check(&files);
    assert_eq!(count(&out, "\"File:FileType\": \"IIQ\""), 5, "{out}");
    assert_eq!(count(&out, "\"File:FileType\": \"TIFF\""), 1, "{out}");
    assert_eq!(count(&out, LAST), files.len(), "{out}");
    let hash = "\"File:ImageDataHash\"";
    assert_eq!(count(&hashes, hash), files.len(), "{hashes}");
    let dir = Scratch::new();
    let paths = files.map(|(name, data)| dir.write(name, &data));
    check_every_way(paths.iter().map(|p| literal(p)).collect());
    check_every_way(paths.iter().map(|p| photostructure(p)).collect());
}

// RawData in the hash: none, in the entry, at the ends of the 65536-byte
// blocks that Perl adds, two of them, and with the strips of the TIFF.
#[test]
fn image_data_hashes_match_perl() {
    let raw = |data: &[u8]| (0x010f, 1, Value::Of(data.to_vec()));
    let mut files = Vec::new();
    for size in [0, 1, 4, 5, 65535, 65536, 65537, 131_072, 200_000] {
        let note = main_dir("II", vec![raw(&vec![size as u8; size])]);
        files.push((format!("{size}.iiq"), tiff("MM", &note)));
    }
    let two = main_dir("MM", vec![raw(b"the first"), raw(b"the second")]);
    files.push(("two.iiq".into(), tiff("II", &two)));
    // (an entry that ends the directory after RawData is hashed)
    let cut = main_dir(
        "II",
        vec![raw(b"some data"), (0x105, 4, Value::Raw(8, 1 << 20))],
    );
    files.push(("cut.iiq".into(), tiff("II", &cut)));
    let note = main_dir("II", vec![raw(b"some data")]);
    let exif = [(0x927c, 7, note.len() as u32, &note[..])];
    let ifd0 = [
        (0x100, 3, 1, &[2, 0][..]),
        (0x101, 3, 1, &[2, 0]),
        (0x111, 4, 1, &[0, 0, 0, 0]),
        (0x117, 4, 1, &[8, 0, 0, 0]),
    ];
    let strips = tiff_with("II", &ifd0, &[(0x8769, &exif)]);
    files.push(("strips.iiq".into(), strips.clone()));
    files.push(("strips.tif".into(), strips));
    let jpeg = jpeg_from("Leaf", "A back", &[], |_| note.clone());
    files.push(("a.jpg".into(), jpeg));
    let files: Vec<_> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.clone()))
        .collect();
    let (_, out) = check(&files);
    // (all but the first, which has no image data)
    let hash = "\"File:ImageDataHash\"";
    assert_eq!(count(&out, hash), files.len() - 1, "{out}");
}

// Values of more than 100000 items aren't read without -b, whatever their
// tag: a tag with a conversion, a SubDirectory and one that is flagged Binary.
#[test]
fn long_values_match_perl() {
    let order = "II";
    let entry = |tag, format, size: usize| (tag, format, Value::Of(vec![1; size]));
    let mut inner = calibration(order);
    inner.resize(400_004, 0);
    let entries = || {
        vec![
            entry(0x0100, 4, 400_004),
            entry(0x0105, 4, 400_003),
            entry(0x0110, 1, 100_001),
            (0x0110, 4, Value::Of(inner.clone())),
            entry(0x0223, 2, 200_002),
            entry(0x0412, 1, 100_000),
            entry(0x0412, 1, 100_001),
            entry(0x0402, 4, 400_004),
        ]
    };
    let file = tiff("II", &main_dir(order, entries()));
    let (out, _) = check(&[("a.iiq", file.clone())]);
    assert_has(
        &out,
        &[
            "\"MakerNotes:CameraOrientation\": \"(Binary data 400004 bytes",
            "\"MakerNotes:LensModel\": \"(Binary data 100001 bytes",
            "CD005678",
            LAST,
        ],
    );
    let dir = Scratch::new();
    let file = dir.write("b.iiq", &file);
    let file = file.to_str().expect("UTF-8");
    let requests = [
        "-j -b -LensModel -SerialNumber -BlackLevelData FILE",
        "-b -RawData FILE",
    ];
    check_every_way(requests.map(|r| command(r, file)).into());
}

// The notes in a JPEG, in the private data of a DNG, and in IFD0, in one
// session with a file of another maker, in both orders.
#[test]
fn notes_in_other_files_match_perl() {
    let note = |order: &str| {
        let iso = (0x0105, 4, Value::Of(ints(order, &[50])));
        let inner = (0x0110, 4, Value::Of(calibration(order)));
        main_dir(order, vec![iso, inner])
    };
    let jpeg = |order| jpeg_from("Leaf", "Aptus 0", &[], |_| note(order));
    let dng = |order, offset: &[u8]| {
        let data = [offset, &note(order)].concat();
        adobe("Phase One", "P 0x", &[record(b"MakN", &data)])
    };
    let ifd0 = |order| {
        let note = note(order);
        tiff_with(order, &[(0x927c, 7, note.len() as u32, &note)], &[])
    };
    let files = [
        ("a.jpg", jpeg("II")),
        ("b.jpg", jpeg("MM")),
        ("a.dng", dng("II", b"II\0\0\x10\0")),
        ("b.dng", dng("MM", b"MM\0\0\x10\0")),
        ("a.tif", ifd0("II")),
        ("b.tif", ifd0("MM")),
        ("c.iiq", tiff("II", &note("MM"))),
    ];
    let (out, _) = check(&files);
    // (ExifTool looks for an IFD in a DNG's, and reads nothing)
    assert_eq!(count(&out, LAST), 5, "{out}");
    assert_eq!(count(&out, "CD005678"), 5, "{out}");
    assert_eq!(count(&out, "Maker notes could not be parsed"), 2, "{out}");
    let dir = Scratch::new();
    let mut paths: Vec<_> = files.map(|(name, data)| dir.write(name, &data)).into();
    paths.extend(["PhaseOne.iiq", "Canon.jpg", "KyoceraRaw.raw"].map(|n| vendored(n).into()));
    for request in [literal as fn(&Path) -> _, photostructure] {
        check_every_way(paths.iter().map(|p| request(p)).collect());
    }
}

// Leaf.pm isn't ported. Exif.pm's tags for it, in IFD0, are the only way into
// it from a TIFF with Phase One's notes, or with none.
#[test]
fn leaf_data_is_unsupported() {
    let note = main_dir("II", vec![]);
    let exif = [(0x927c, 7, note.len() as u32, &note[..])];
    let data = [&b"PKTS\0\0\0\x01"[..], &[0; 44]].concat();
    let sub_ifd = 8u32.to_le_bytes();
    let dir = Scratch::new();
    for (name, entry) in [
        ("data", (0x8606, 7, 52, &data[..])),
        ("ifd", (0x888a, 4, 1, &sub_ifd)),
    ] {
        let file = tiff_with("II", &[entry], &[(0x8769, &exif)]);
        let cause = unsupported_cause(&dir.write(&format!("{name}.iiq"), &file));
        assert_eq!(cause, "module Image::ExifTool::Leaf", "{name}");
    }
}

// The other options PhotoStructure or a user can give: raw values, tags by
// name, and binary data. The unknown tags of -u stay with ExifTool.
#[test]
fn other_requests_match_perl() {
    let file = vendored("PhaseOne.iiq");
    let requests = [
        "-j -G -n -all FILE",
        "-j -G1 -struct FILE",
        "-j -b -RawData -SensorDefects FILE",
        "-b -BlackLevelData FILE",
        "-j -MakerNotes:all FILE",
        "-SerialNumber -ColorMatrix1# -ColorMatrix2 FILE",
    ];
    check_every_way(requests.map(|r| command(r, &file)).into());
}
