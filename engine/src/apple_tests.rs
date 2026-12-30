//! Apple.pm and PLIST.pm ports against vendored ExifTool: whole JPEG files
//! whose maker notes hold the values and binary property lists corpus files
//! don't, read by both and compared.

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::sony_tests::{check_files, jpeg_from, u16s, u32s};

/// (tag, format code, count, value) for an entry of Apple's IFD.
type Entry = (u16, u16, u32, Vec<u8>);

/// An iPhone JPEG with this big-endian maker note, whose offsets are from its
/// start.
fn iphone(entries: &[Entry]) -> Vec<u8> {
    let count = u16::try_from(entries.len()).unwrap();
    let mut dir = [&b"Apple iOS\0\0\x01MM"[..], &count.to_be_bytes()].concat();
    let data_start = dir.len() + 12 * entries.len() + 4;
    let mut data: Vec<u8> = Vec::new();
    for (tag, format, count, value) in entries {
        dir.extend(tag.to_be_bytes());
        dir.extend(format.to_be_bytes());
        dir.extend(count.to_be_bytes());
        if value.len() <= 4 {
            dir.extend(value);
            dir.resize(dir.len() + 4 - value.len(), 0);
        } else {
            dir.extend(
                u32::try_from(data_start + data.len())
                    .unwrap()
                    .to_be_bytes(),
            );
            data.extend(value);
        }
    }
    dir.extend([0; 4]);
    dir.extend(data);
    jpeg_from("Apple", "iPhone 15", &[], |_| dir.clone())
}

fn i32s(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// A binary property list of these objects, whose first is the top, with
/// integers of these sizes for offsets and references.
fn plist_sized(objects: &[Vec<u8>], int_size: usize, ref_size: u8) -> Vec<u8> {
    let mut out = b"bplist00".to_vec();
    let mut table: Vec<u8> = Vec::new();
    for object in objects {
        table.extend(&out.len().to_be_bytes()[8 - int_size..]);
        out.extend(object);
    }
    let table_offset = out.len() as u64;
    out.extend(table);
    out.extend([0; 6]);
    out.extend([int_size as u8, ref_size]);
    for n in [objects.len() as u64, 0, table_offset] {
        out.extend(n.to_be_bytes());
    }
    out
}

pub(crate) fn plist(objects: &[Vec<u8>]) -> Vec<u8> {
    plist_sized(objects, 2, 1)
}

/// A string object.
pub(crate) fn text(s: &str) -> Vec<u8> {
    let len = s.len();
    let mut object = match u8::try_from(len) {
        Ok(n) if n < 15 => vec![0x50 | n],
        _ => vec![0x5f, 0x11, (len >> 8) as u8, len as u8],
    };
    object.extend(s.bytes());
    object
}

/// A property list of a dictionary of these keys and values.
pub(crate) fn dict(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let n = entries.len() as u8;
    assert!(n < 15);
    let mut objects = vec![[&[0xd0 | n][..], &(1..=2 * n).collect::<Vec<u8>>()].concat()];
    objects.extend(entries.iter().map(|(key, _)| text(key)));
    objects.extend(entries.iter().map(|(_, value)| value.to_vec()));
    plist(&objects)
}

/// An iPhone JPEG whose tag `tag` is this property list.
fn with_plist(tag: u16, data: Vec<u8>) -> Vec<u8> {
    let version = (1, 9, 1, i32s(&[14]));
    iphone(&[version, (tag, 7, data.len() as u32, data)])
}

const VERSION: &str = "\"MakerNotes:MakerNoteVersion\": 14";

// Apple::Main tags whose conversions are hand ports or lookups.
#[test]
fn main_tags_match_perl() {
    let one = |tag, format, count, value| iphone(&[(tag, format, count, value)]);
    check_files(&[
        (
            "focus range",
            one(0x0c, 10, 2, i32s(&[203, 256, 38, 256])),
            "\"MakerNotes:FocusDistanceRange\": \"0.15 - 0.79 m\"",
        ),
        (
            "AF performance",
            one(0x23, 9, 2, i32s(&[41, 0x1000_0080])),
            "\"MakerNotes:AFPerformance\": \"41 1 128\"",
        ),
        (
            "acceleration",
            one(8, 10, 3, i32s(&[-1, 3, 5, -7, 0, 1])),
            "\"MakerNotes:AccelerationVector\": \"-0.3333333333 -0.7142857143 0\"",
        ),
        (
            "camera",
            one(0x2e, 9, 1, i32s(&[6])),
            "\"MakerNotes:CameraType\": \"Front\"",
        ),
        (
            "capture type",
            one(0x14, 9, 1, i32s(&[5])),
            "\"MakerNotes:ImageCaptureType\": \"Unknown (5)\"",
        ),
        (
            "video index",
            one(0x17, 16, 1, vec![0, 0, 0, 0, 0, 0x20, 0, 5]),
            "\"MakerNotes:LivePhotoVideoIndex\": 2097157",
        ),
        (
            // (its rationals have no value, but nothing is printed of them)
            "unknown tags",
            iphone(&[
                (0x19, 9, 1, i32s(&[3])),
                (0x1a, 2, 6, b"q825s\0".to_vec()),
                (0x3e, 7, 40, plist(&[vec![0x08]])),
            ]),
            "\"EXIF:Model\": \"iPhone 15\"",
        ),
    ]);
}

/// The RunTime dictionary with this value (8 bytes) and scale (4 bytes).
fn run_time(flags: u8, value: u64, scale: u32) -> Vec<u8> {
    let value = [&[0x13][..], &value.to_be_bytes()].concat();
    let scale = [&[0x12][..], &scale.to_be_bytes()].concat();
    with_plist(
        3,
        dict(&[
            ("flags", &[0x10, flags]),
            ("value", &value),
            ("timescale", &scale),
            ("epoch", &[0x10, 0]),
        ]),
    )
}

// ProcessBinaryPLIST as a directory: the CMTime tags and their Composite tag,
// and entries the table lacks, which it adds.
#[test]
fn run_time_matches_perl() {
    let real = [&[0x23][..], &1234.5f64.to_be_bytes()].concat();
    let date = [&[0x33][..], &700_000_000.25f64.to_be_bytes()].concat();
    check_files(&[
        (
            "seconds",
            run_time(1, 12_345_678_901, 1_000_000_000),
            "\"Composite:RunTimeSincePowerUp\": \"12.35 s\"",
        ),
        (
            "days",
            run_time(3, 1_053_739_065_000_000, 1_000_000_000),
            "\"Composite:RunTimeSincePowerUp\": \"12 days 4:42:19\"",
        ),
        (
            "a value past 2 to the 63",
            run_time(31, u64::MAX, 1),
            "\"MakerNotes:RunTimeValue\": \"18446744073709551615\"",
        ),
        (
            "no scale",
            run_time(0, 5, 0),
            "\"MakerNotes:RunTimeScale\": 0",
        ),
        (
            "other entries",
            with_plist(
                3,
                dict(&[
                    ("some words-here", &real),
                    ("x", &text("one")),
                    ("9th", &[0x09]),
                    ("when", &date),
                    ("$", &text("two")),
                    ("name", &[0x44, 1, 2, 3, 4]),
                ]),
            ),
            "\"MakerNotes:SomeWords-Here\": 1234.5",
        ),
        (
            // (the second file finds the tags the first one added)
            "other entries again",
            with_plist(3, dict(&[("x", &text("one")), ("X", &text("two"))])),
            "\"MakerNotes:TagX\": \"two\"",
        ),
        (
            "a repeated entry",
            with_plist(
                3,
                dict(&[
                    ("more", &text("one")),
                    ("more", &text("two")),
                    ("epoch", &[0x10, 1]),
                    ("more", &text("three")),
                ]),
            ),
            "\"MakerNotes:More\": ",
        ),
        (
            "no dictionary",
            with_plist(3, plist(&[vec![0x10, 5]])),
            VERSION,
        ),
    ]);
}

/// A dictionary object with references to its keys, then its values.
fn dict_of(keys: &[u8], values: &[u8]) -> Vec<u8> {
    [&[0xd0 | keys.len() as u8][..], keys, values].concat()
}

// Nested dictionaries as tags of the RunTime table: their IDs join the keys,
// and the dictionaries themselves are no tags.
#[test]
fn nested_dictionaries_match_perl() {
    let nested = plist(&[
        dict_of(&[1, 2], &[3, 4]),
        text("outer"),
        text("list"),
        dict_of(&[5, 1], &[6, 7]),
        [&[0xa3][..], &[6, 3, 8]].concat(),
        text("inner"),
        vec![0x10, 7],
        text("two"),
        vec![0x08],
    ]);
    // each dictionary holds the next, under keys of 400 letters
    let long: Vec<Vec<u8>> = vec![
        dict_of(&[4], &[1]),
        dict_of(&[4], &[2]),
        dict_of(&[4], &[3]),
        dict_of(&[5], &[6]),
        text(&"k".repeat(400)),
        text("last"),
        vec![0x08],
    ];
    check_files(&[
        (
            "nested",
            with_plist(3, nested),
            "\"MakerNotes:OuterInner\": 7",
        ),
        (
            "too deep",
            with_plist(3, plist(&long)),
            "\"ExifTool:Warning\": \"Possible deep recursion while parsing PLIST\"",
        ),
        (
            "too deep as a value",
            with_plist(0x40, plist(&long)),
            VERSION,
        ),
    ]);
}

// ConvertPLIST: every type of object as the value of a tag.
#[test]
fn converted_values_match_perl() {
    let real = [&[0x23][..], &(-0.1f64).to_be_bytes()].concat();
    let guid: Vec<u8> = [0x8f].into_iter().chain(1..=16).collect();
    let int64 = [&[0x13][..], &(u64::MAX - 4).to_be_bytes()].concat();
    // (an object, and its value; "" where it has none)
    let objects: &[(&[u8], &str)] = &[
        (&[0], "\"<null>\""),
        (&[0x0f], "\"<fill>\""),
        (&[0x01], ""),
        (&[0x10, 200], "200"),
        (&[0x11, 1, 2], "258"),
        (&[0x12, 255, 0, 0, 1], "4278190081"),
        (&int64, "\"18446744073709551611\""),
        (&[&[0x14][..], &[0; 16]].concat(), ""),
        (&[0x12, 1, 2], ""),
        (&[0x22, 0x3f, 0x99, 0x99, 0x9a], "1.20000004768372"),
        (&real, "-0.1"),
        (&[0x21, 0x3c, 0], ""),
        // (a date)
        (&[0x32, 0x4e, 0, 0, 0], "\"20"),
        // UIDs of 1, 3, 5 and 16 bytes
        (&[0x80, 9], "9"),
        (&[0x82, 1, 2, 3], "66051"),
        (&[0x84, 1, 2, 3, 4, 5], "\"0x0102030405\""),
        (&guid, "\"04030201-0605-0807-090A-0B0C0D0E0F10\""),
        // data, with its size in another object or too large to read
        (&[0x42, 1, 2], "\"(Binary data 2 bytes,"),
        (&[0x4f, 0x10, 3, 1, 2, 3], "\"(Binary data 3 bytes,"),
        (&[0x4f, 0x12, 0, 0x98, 0x96, 0x80], "\"(Binary data "),
        // text, and sizes that are text and data
        (&text("a \"quoted\" string"), "\"a \\\"quoted\\\" string\""),
        (&[0x5f, 0x51, b'2', b'h', b'i'], "\"hi\""),
        (&[0x5f, 0x52, b'2', b'\n', b'h', b'i'], "\"hi\""),
        (&[0x5f, 0x51, b'x', b'h', b'i'], ""),
        (&[0x4f, 0x41, 1, 2, 3], ""),
        (&[0x50], "\"\""),
        (&[0x5f, 0x11, 1, 0, b'a'], ""),
        (b"\x64\0H\0i\xd8\x3d\xde\0", "\"Hi\u{1f600}\""),
        (&[0x64, 0], ""),
        // a type that doesn't exist, and an empty array
        (&[0x71, 1], ""),
        (&[0xa0], ""),
    ];
    let expected: Vec<(String, String)> = objects
        .iter()
        .enumerate()
        .map(|(i, (_, value))| {
            let expected = match *value {
                "" => VERSION.to_owned(),
                value => format!("\"MakerNotes:SemanticStyleRenderingVer\": {value}"),
            };
            (i.to_string(), expected)
        })
        .collect();
    let cases: Vec<_> = objects
        .iter()
        .zip(&expected)
        .map(|((object, _), (name, expected))| {
            let file = with_plist(0x41, plist(&[object.to_vec()]));
            (&name[..], file, &expected[..])
        })
        .collect();
    check_files(&cases);
}

// Arrays, sets and dictionaries as values, with keys that can't be structure
// fields, and with offsets and references of each size.
#[test]
fn converted_structures_match_perl() {
    let style = |data| with_plist(0x40, data);
    let first = "\"MakerNotes:SemanticStyle\": {\n";
    let entries: &[(&str, &[u8])] = &[
        ("_0", &[0x10, 1]),
        ("0", &[0x22, 0x3f, 0, 0, 0]),
        ("a b", &[0x08]),
        ("a-b", &text("text")),
        ("", &[0x09]),
        ("line\n", &[0x43, 1, 2, 3]),
        ("gone", &[0x01]),
    ];
    let list = plist(&[
        vec![0xa5, 1, 2, 3, 4, 5],
        vec![0x10, 1],
        vec![0xc2, 1, 1],
        dict_of(&[4], &[1]),
        text("two"),
        vec![0x01],
    ]);
    let sizes = [1, 2, 3, 4, 8];
    let sized = sizes.iter().flat_map(|&int_size| {
        sizes.iter().map(move |&ref_size| {
            let reference = |n: u8| [&vec![0; ref_size - 1][..], &[n]].concat();
            let top = [&[0xd1][..], &reference(1), &reference(2)].concat();
            let objects = [top, text("_1"), vec![0x10, 3]];
            (
                int_size,
                ref_size,
                plist_sized(&objects, int_size, ref_size as u8),
            )
        })
    });
    let mut cases = vec![
        ("fields", style(dict(entries)), first),
        ("empty", style(dict(&[])), "\"MakerNotes:SemanticStyle\": {"),
        ("a list", style(list), "\"MakerNotes:SemanticStyle\": ["),
        (
            "a value out of range",
            style(plist(&[dict_of(&[1, 1], &[2, 9]), text("_0"), vec![0x08]])),
            "\"MakerNotes:SemanticStyle\": 0",
        ),
        (
            "a nested value out of range",
            style(plist(&[dict_of(&[1], &[2]), text("_0"), vec![0xa1, 9]])),
            "\"_0\": 0",
        ),
        (
            "cut references",
            style(plist(&[vec![0xaf, 0x11, 0xff, 0xff, 1]])),
            VERSION,
        ),
    ];
    let names: Vec<String> = sizes
        .iter()
        .flat_map(|i| sizes.iter().map(move |r| format!("sizes {i} {r}")))
        .collect();
    for ((_, _, data), name) in sized.zip(&names) {
        cases.push((name, style(data), "\"_1\": 3"));
    }
    check_files(&cases);
}

// The same kinds of value without -struct, where ExifTool prints a dictionary
// as one string with a `|` before the characters that would end a value.
#[test]
fn serialized_structures_match_perl() {
    let nested = plist(&[
        dict_of(&[1, 2, 3], &[4, 5, 6]),
        text("b,}|]k"),
        text("a=\n"),
        text("_"),
        [&[0xa5][..], &[7, 8, 9, 10, 11]].concat(),
        text(" x,y}z]|"),
        dict_of(&[3, 1], &[7, 8]),
        text("[in]{,}"),
        text("{x"),
        vec![0x43, 1, 2, 3],
        vec![0x01],
        text(""),
    ]);
    let list = plist(&[vec![0xa2, 1, 2], text("a,b"), dict_of(&[1], &[1])]);
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (name, data) in [
        ("nested", nested),
        ("list", list),
        ("empty", dict(&[])),
        ("number", dict(&[("_0", &[0x10, 1])])),
    ] {
        let file = dir.write(&format!("{name}.jpg"), &with_plist(0x40, data));
        for args in ["-j -G -all", "-j -SemanticStyle", "-j -n -all"] {
            let mut command: Vec<String> = args.split(' ').map(String::from).collect();
            command.push(file.to_str().expect("path").to_owned());
            commands.push(command);
        }
    }
    let out = check_commands(&commands);
    assert!(out.contains("\"SemanticStyle\": \"{_0=1}\""), "{out}");
}

// Lists whose trailer or offset table isn't right.
#[test]
fn bad_property_lists_match_perl() {
    let good = plist(&[vec![0x10, 5]]);
    let end = good.len();
    let edit = |at: usize, bytes: &[u8]| {
        let mut bad = good.clone();
        bad[at..at + bytes.len()].copy_from_slice(bytes);
        with_plist(0x41, bad)
    };
    let number = |n: u64| n.to_be_bytes();
    check_files(&[
        (
            "good",
            with_plist(0x41, good.clone()),
            "\"MakerNotes:SemanticStyleRenderingVer\": 5",
        ),
        (
            "short",
            with_plist(0x41, good[end - 31..].to_vec()),
            VERSION,
        ),
        ("offset size", edit(end - 26, &[5]), VERSION),
        ("reference size", edit(end - 25, &[0]), VERSION),
        ("no objects", edit(end - 24, &number(0)), VERSION),
        ("many objects", edit(end - 24, &number(1 << 40)), VERSION),
        ("top object", edit(end - 16, &number(1)), VERSION),
        ("table offset", edit(end - 8, &number(1 << 40)), VERSION),
        ("object offset", edit(10, &[0xff, 0xff]), VERSION),
        (
            "int32u",
            iphone(&[(1, 9, 1, i32s(&[14])), (0x41, 4, 1, i32s(&[7]))]),
            VERSION,
        ),
    ]);
}

/// Arrays that each hold the next, then `last`.
fn arrays(n: u8, last: &[u8]) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = (1..=n).map(|i| vec![0xa1, i]).collect();
    objects.push(last.to_vec());
    plist(&objects)
}

// Perl warns of deep recursion at the 100th nested call, so a list nested that
// deeply, or one that holds itself, is Unsupported; so are numbers past 2**53
// used as offsets or sizes, and keys that are Perl references.
#[test]
fn endless_and_huge_lists_are_unsupported() {
    check_files(&[(
        "98 arrays",
        with_plist(0x41, arrays(98, &[0x10, 5])),
        "\"MakerNotes:SemanticStyleRenderingVer\": [",
    )]);
    let huge = [&[0x5f, 0x13][..], &u64::MAX.to_be_bytes()].concat();
    let mut table = plist(&[vec![0x08]]);
    let end = table.len();
    table[end - 8..].fill(0xff);
    let dir = Scratch::new();
    for (name, data, cause) in [
        ("99 arrays", arrays(99, &[0x10, 5]), "deep recursion"),
        ("array", plist(&[vec![0xa1, 0]]), "deep recursion"),
        ("key", plist(&[vec![0xd1, 0, 0]]), "deep recursion"),
        ("sizes", plist(&[vec![0x4f; 200]]), "deep recursion"),
        (
            "array key",
            plist(&[vec![0xd1, 1, 1], vec![0xa0]]),
            "a Perl reference",
        ),
        ("size", plist(&[huge]), "within 2**53"),
        ("table", table, "within 2**53"),
    ] {
        for tag in [3, 0x41] {
            let file = dir.write(&format!("{name}_{tag}.jpg"), &with_plist(tag, data.clone()));
            let found = unsupported_cause(&file);
            assert!(found.contains(cause), "{name}: {found}");
        }
    }
}

// Values outside the file, and 64-bit integers by the hundred million.
#[test]
fn far_values_match_perl() {
    let far = |tag, format, count, pointer: u32| {
        let value = pointer.to_be_bytes().to_vec();
        iphone(&[(1, 9, 1, i32s(&[14])), (tag, format, count, value)])
    };
    check_files(&[
        ("RunTime", far(3, 7, 104, i32::MAX as u32), VERSION),
        ("list", far(0x40, 7, 200, u32::MAX), VERSION),
        ("many int64u", far(0x17, 16, 1 << 29, 64), VERSION),
        ("most int64u", far(0x17, 16, u32::MAX, u32::MAX), VERSION),
    ]);
}

// The notes of a phone that writes them little-endian, and of one whose first
// entry isn't Apple's.
#[test]
fn note_headers_match_perl() {
    let little = jpeg_from("Apple", "iPhone 4", &[], |_| {
        [
            &b"Apple iOS\0\0\x01II"[..],
            &u16s(&[1, 1, 9]),
            &u32s(&[1, 14, 0]),
        ]
        .concat()
    });
    check_files(&[
        ("little-endian", little, VERSION),
        ("no entries", iphone(&[]), "\"EXIF:Model\""),
        (
            "bad format",
            iphone(&[(1, 99, 1, i32s(&[14]))]),
            "\"ExifTool:Warning\": \"[minor] Bad format (99) for MakerNotes entry 0\"",
        ),
    ]);
}
