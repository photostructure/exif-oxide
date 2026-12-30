//! CanonVRD.pm against vendored ExifTool: whole files, read by both with both
//! commands.

use std::path::PathBuf;

use crate::canonvrd::SIGNATURE;
use crate::icc_profile_tests::{check_commands, jpeg_with, Scratch};
use crate::quicktime_tests::{atom, literal, photostructure};
use crate::request_tests::{command, unsupported, vendored};

const EDIT: u32 = 0xffff_00f4;
const IHL: u32 = 0xffff_00f5;
const XMP: u32 = 0xffff_00f6;

/// A big-endian int32u.
fn be(n: usize) -> [u8; 4] {
    u32::try_from(n).unwrap().to_be_bytes()
}

/// A VRD record: the header, this data, and the footer.
fn record(data: &[u8]) -> Vec<u8> {
    let len = be(data.len());
    let header = [SIGNATURE, b"\0\x01\0\0", &len].concat();
    let footer = [SIGNATURE, &len, &[0; 38], b"\xff\xd9"].concat();
    [&header, data, &footer].concat()
}

/// A block of a VRD record.
fn block(tag: u32, data: &[u8]) -> Vec<u8> {
    [&tag.to_be_bytes()[..], &be(data.len()), data].concat()
}

/// Data after its length: a record of the edit data, or the stamp tool's.
fn sized(data: &[u8]) -> Vec<u8> {
    [&be(data.len()), data].concat()
}

/// `len` bytes of big-endian int16u numbers up to `limit`, all different or
/// nearly so.
fn numbers(len: usize, limit: usize) -> Vec<u8> {
    let number = |i: usize| ((i * 7 + 1) % limit) as u16;
    let mut data: Vec<u8> = (0..len.div_ceil(2))
        .flat_map(|i| number(i).to_be_bytes())
        .collect();
    data.truncate(len);
    data
}

/// Change `data` at `at`.
fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
    data[at..at + bytes.len()].copy_from_slice(bytes);
}

/// The first section of the edit data.
fn ver1(version: u16, limit: usize) -> Vec<u8> {
    let mut data = numbers(0x272, limit);
    put(&mut data, 2, &version.to_be_bytes());
    data
}

/// The last section of the edit data, with no custom picture style and with
/// the DLO off.
fn ver2(len: usize, limit: usize) -> Vec<u8> {
    let mut data = numbers(len, limit);
    for index in [0x58, 0xdc] {
        if len >= 2 * index + 2 {
            put(&mut data, 2 * index, &[0, 0]);
        }
    }
    data
}

/// A VRD record with only edit data, of these three sections.
fn edited(ver1: &[u8], stamp: &[u8], ver2: &[u8]) -> Vec<u8> {
    let edit = [ver1, &sized(stamp), ver2].concat();
    record(&block(EDIT, &sized(&edit)))
}

/// A record of IHL data.
fn ihl(tag: u32, data: &[u8], size: usize, next: usize) -> Vec<u8> {
    let mut header = b"IHL Created Optional Item Data\0\0".to_vec();
    header.resize(36, 0);
    header.extend(tag.to_le_bytes());
    header.extend((size as u32).to_le_bytes());
    header.extend((next as u32).to_le_bytes());
    [&header, data].concat()
}

/// Read each (name, data, expected text) with both commands in one session, in
/// both orders, and require the text in ExifTool's output for that file.
fn check(extension: &str, cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let path = |name: &str| format!("{}.{extension}", name.replace(' ', "_"));
    let files: Vec<PathBuf> = cases
        .iter()
        .map(|(name, data, _)| dir.write(&path(name), data))
        .collect();
    let mut commands: Vec<_> = files.iter().map(|f| literal(f)).collect();
    commands.extend(files.iter().map(|f| photostructure(f)));
    let out = check_commands(&commands);
    let outputs: Vec<&str> = out.split("}]\n").collect();
    for ((name, _, expected), out) in cases.iter().zip(outputs) {
        assert!(out.contains(expected), "{name}: {out}");
    }
    commands.reverse();
    check_commands(&commands);
}

const VERSION: &str = "\"CanonVRD:VRDVersion\": \"3.4.0\"";
const CORRUPT: &str = "\"Possibly corrupt CanonVRD block\"";
const CORRUPT_EDIT: &str = "\"Possibly corrupt CanonVRD Edit record\"";
const FORMAT_ERROR: &str = "\"Format error in VRD file\"";

// The edit data of each version whose size CanonVRD.pm gives, with small
// numbers (which the tables have names for) and with large and negative ones.
#[test]
fn versions_match_perl() {
    let mut cases = Vec::new();
    for (version, len, expected) in [
        (100, 0, "\"CanonVRD:VRDVersion\": \"1.0.0\""),
        (200, 178, "\"CanonVRD:PictureStyle\""),
        (329, 220, "\"CanonVRD:ChrominanceNoiseReduction\""),
        (330, 220, "\"CanonVRD:ChrominanceNR_TIFF_JPEG\""),
        (340, 220, "\"CanonVRD:LuminanceNR_TIFF_JPEG\""),
        (350, 232, "\"CanonVRD:AutoLightingOptimizer\""),
        (380, 286, "\"CanonVRD:CheckMark2\""),
        (391, 392, "\"CanonVRD:UnsharpMask\""),
        (3110, 444, "\"CanonVRD:DLOSetting\""),
        (3112, 452, "\"CanonVRD:CameraRawColorTone\""),
        (3150, 480, "\"CanonVRD:CameraRawOutputShadowPoint\""),
    ] {
        for limit in [5, 40, 65_521] {
            let data = edited(&ver1(version, limit), b"", &ver2(len, limit));
            cases.push((format!("{version} to {limit}"), data, expected));
        }
    }
    let version = |v: u16| edited(&ver1(v, 5), b"", b"");
    for v in [0, 9, 10, 99, 65535] {
        cases.push((format!("{v}"), version(v), "\"CanonVRD:VRDVersion\""));
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, data, expected)| (&name[..], data.clone(), *expected))
        .collect();
    check("vrd", &cases);
}

// Tone curves with every number of points, and conversions at their limits.
#[test]
fn values_match_perl() {
    let mut cases = Vec::new();
    for points in [0, 1, 2, 3, 9, 10, 11, 65535] {
        let mut data = ver1(340, 300);
        put(&mut data, 0x126, &u16::to_be_bytes(points));
        cases.push((format!("curve {points}"), edited(&data, b"", b"")));
    }
    for (name, at, value) in [
        ("brightness", 0x38, &(-9001_i32).to_be_bytes()[..]),
        ("not a number", 0x262, &f32::NAN.to_be_bytes()),
        ("infinite", 0x262, &f32::NEG_INFINITY.to_be_bytes()),
        ("float", 0x266, &1234.5678_f32.to_be_bytes()),
    ] {
        let mut data = ver1(340, 300);
        put(&mut data, at, value);
        cases.push((name.into(), edited(&data, b"", b"")));
    }
    // (0x69 and 0xde: ignored, and the other limits)
    for value in [0x7fff_u16, 0x8000, 0, 0x400, 0xffff] {
        let mut data = ver2(480, 300);
        for index in 0x5e..0x70 {
            put(&mut data, 2 * index, &value.to_be_bytes());
        }
        put(&mut data, 2 * 0xde, &value.to_be_bytes());
        let data = edited(&ver1(3112, 5), b"", &data);
        cases.push((format!("all {value}"), data));
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, data)| (&name[..], data.clone(), "\"CanonVRD:VRDVersion\""))
        .collect();
    check("vrd", &cases);
}

// The stamp tool's data, whose length is in front of it: none, less than its
// one tag needs, and more than there is, which leaves less than nothing for
// the section after it.
#[test]
fn stamp_tool_data_matches_perl() {
    let one = ver1(340, 5);
    let two = ver2(220, 5);
    let count = "\"CanonVRD:StampToolCount\": 3";
    let style = "\"CanonVRD:PictureStyle\"";
    let stamp = |len: usize, data: &[u8]| {
        let edit = [&one[..], &be(len), data].concat();
        record(&block(EDIT, &sized(&edit)))
    };
    check(
        "vrd",
        &[
            ("one", edited(&one, &be(3), &two), count),
            (
                "long",
                edited(&one, &[&be(3)[..], &[7; 90]].concat(), &two),
                count,
            ),
            ("short", edited(&one, &[0, 3], &two), style),
            ("no length", record(&block(EDIT, &sized(&one))), VERSION),
            (
                "half a length",
                record(&block(EDIT, &sized(&[&one[..], b"\0\0"].concat()))),
                VERSION,
            ),
            ("too long by 1", stamp(5, &be(3)), count),
            ("too long by 4", stamp(8, &be(3)), count),
            ("too long by 5", stamp(9, &be(3)), count),
            ("far too long", stamp(0xffff_ffff, &be(3)), count),
            ("without data", stamp(4, b""), VERSION),
        ],
    );
}

// The variable-length custom picture style and DLO data, which move the tags
// after them.
#[test]
fn variable_data_matches_perl() {
    let one = ver1(3112, 5);
    let with = |ver2: Vec<u8>| edited(&one, b"", &ver2);
    let style = |len: usize, more: usize| {
        let mut data = ver2(480, 40);
        put(&mut data, 2 * 0x58, &be(len)[2..]);
        let at = 2 * 0x59;
        data.splice(at..at, vec![9; more]);
        data
    };
    let dlo = |on: u16, len: usize, more: usize| {
        let mut data = ver2(480, 40);
        put(&mut data, 2 * 0xdc, &on.to_be_bytes());
        put(&mut data, 2 * 0xdf, &be(len));
        let at = 2 * 0xe1;
        data.splice(at..at, vec![b'5'; more]);
        data
    };
    let data = "\"CanonVRD:CustomPictureStyleData\": \"(Binary data 12 bytes";
    let applied = "\"CanonVRD:DLOSettingApplied\"";
    let point = "\"CanonVRD:CameraRawOutputShadowPoint\"";
    check(
        "vrd",
        &[
            ("style", with(style(10, 10)), data),
            ("odd style", with(style(11, 11)), "Style"),
            ("long style", with(style(60_000, 0)), "Style"),
            ("longest style", with(style(65_535, 10)), "Style"),
            ("dlo", with(dlo(1, 100, 122)), applied),
            ("empty dlo", with(dlo(1, 0, 22)), applied),
            ("long dlo", with(dlo(1, 0xffff_ffff, 10)), applied),
            ("dlo off", with(dlo(0, 65_536, 0)), point),
            ("negative dlo", with(dlo(0xffff, 3, 25)), applied),
            (
                "dlo cut off",
                with(dlo(1, 100, 0)[..2 * 0xdf + 4].to_vec()),
                "\"CanonVRD:DLODataLength\": 100",
            ),
            (
                "length cut off",
                with(dlo(1, 100, 0)[..2 * 0xdf + 2].to_vec()),
                "\"CanonVRD:DLOOn\": \"Yes\"",
            ),
        ],
    );
    // the DLO data starts inside its length, which isn't all there
    let dir = Scratch::new();
    let file = dir.write("a.vrd", &with(dlo(1, 100, 0)[..2 * 0xdf + 3].to_vec()));
    let cause = unsupported(&literal(&file));
    assert!(cause.contains("Perl warning at BinaryHook"), "{cause}");
}

// Records of the edit data: only the first one is read.
#[test]
fn edit_records_match_perl() {
    let one = sized(&ver1(340, 5));
    let edit = |parts: &[&[u8]]| record(&block(EDIT, &parts.concat()));
    let long = [&be(0x400)[..], &ver1(340, 5)].concat();
    check(
        "vrd",
        &[
            ("empty", edit(&[b""]), "\"VRD\""),
            ("null", edit(&[&be(0)]), "\"VRD\""),
            ("two nulls", edit(&[&be(0), &be(0)]), "\"VRD\""),
            ("null first", edit(&[&be(0), &one]), "\"VRD\""),
            ("null last", edit(&[&one, &be(0)]), VERSION),
            ("other after", edit(&[&one, &sized(b"other")]), VERSION),
            (
                "again",
                edit(&[&one, &sized(&ver1(100, 40)), &be(0)]),
                VERSION,
            ),
            ("short", edit(&[&sized(b"\0\0\x01\x54")]), VERSION),
            (
                "curve cut off",
                edit(&[&sized(&ver1(340, 5)[..0x126 + 41])]),
                VERSION,
            ),
            ("three bytes", edit(&[b"\0\0\0"]), CORRUPT_EDIT),
            ("bytes after", edit(&[&one, b"\0\0"]), CORRUPT_EDIT),
            ("too long", edit(&[&long]), CORRUPT_EDIT),
            ("longest", edit(&[&[0xff; 4], &one]), CORRUPT_EDIT),
            (
                "second too long",
                edit(&[&one, &be(1)]),
                "\"CanonVRD:VRDVersion\"",
            ),
        ],
    );
}

const PACKET: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'>\
    <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
    <rdf:Description xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Rating='4'/>\
    </rdf:RDF></x:xmpmeta>";
const RATING: &str = "\"XMP:Rating\": 4";

// The blocks of a record: none, empty ones, repeated ones, ones that no table
// has, and lengths that go past the end.
#[test]
fn blocks_match_perl() {
    let edit = block(EDIT, &sized(&ver1(340, 5)));
    let xmp = block(XMP, PACKET);
    let empty = |tag| block(tag, b"");
    let blocks = |parts: &[&[u8]]| record(&parts.concat());
    let long = |len: u32| [&XMP.to_be_bytes()[..], &len.to_be_bytes(), PACKET].concat();
    let exact = u32::try_from(PACKET.len()).unwrap();
    check(
        "vrd",
        &[
            ("none", blocks(&[]), "\"VRD\""),
            ("xmp", blocks(&[&xmp]), RATING),
            ("both", blocks(&[&edit, &xmp]), RATING),
            ("both reversed", blocks(&[&xmp, &edit]), VERSION),
            (
                "empty ones",
                blocks(&[&empty(EDIT), &empty(IHL), &empty(XMP), &empty(EDIT), &edit]),
                VERSION,
            ),
            ("edit twice", blocks(&[&edit, &edit]), VERSION),
            ("xmp twice", blocks(&[&xmp, &xmp]), RATING),
            ("not xmp", blocks(&[&block(XMP, b"text"), &edit]), VERSION),
            (
                "unknown",
                blocks(&[&block(0, b"a"), &block(0xffff_00f8, b"bc"), &xmp]),
                RATING,
            ),
            (
                "after an unknown",
                blocks(&[&block(0xffff_ffff, b""), &edit]),
                VERSION,
            ),
            ("bytes after", blocks(&[&xmp, b"\0\0\0"]), CORRUPT),
            ("seven bytes after", blocks(&[&xmp, &[0; 7]]), CORRUPT),
            ("nulls after", blocks(&[&xmp, &[0; 8]]), RATING),
            ("one too long", blocks(&[&long(exact + 1)]), CORRUPT),
            (
                "one too short",
                blocks(&[&long(exact - 1)]),
                "\"XMP format error",
            ),
            ("longest", blocks(&[&edit, &long(0xffff_ffff)]), CORRUPT),
            ("length zero", blocks(&[&long(0)]), CORRUPT),
        ],
    );
    // Perl compares an undefined block type
    let dir = Scratch::new();
    for len in 1..8 {
        let file = dir.write(&format!("{len}.vrd"), &record(&vec![0xff; len]));
        let cause = "CanonVRD data too short for a block (a Perl warning)";
        assert_eq!(unsupported(&literal(&file)), cause);
    }
}

// IHL data: every tag of its table, one that isn't in it, empty and padded
// records, and headers and sizes that are wrong.
#[test]
fn ihl_data_matches_perl() {
    let whole = |tag, data: &[u8]| ihl(tag, data, data.len(), data.len());
    let blocks = |parts: &[&[u8]]| record(&block(IHL, &parts.concat()));
    let codec = whole(5, b"1.2.3\0\0rest");
    let codec_name = "\"CanonVRD:RawCodecVersion\": \"1.2.3\"";
    let preview = "\"CanonVRD:PreviewImage\": \"(Binary data 7 bytes";
    let bad = "\"Bad size for VRD IHL tag 0x0004\"";
    let corrupted = "\"Possibly corrupted VRD IHL data\"";
    check(
        "vrd",
        &[
            (
                "all",
                blocks(&[
                    &whole(1, b"II*\0\x08\0\0\0\0\0\0\0\0\0"),
                    &whole(2, b"two"),
                    &whole(3, b"\xff\xd8\xff\xdbt"),
                    &whole(4, b"\xff\xd8\xff\xdbabc"),
                    &codec,
                    &whole(6, b"params"),
                    &whole(0x1_2345, b"?"),
                ]),
                codec_name,
            ),
            (
                "images",
                blocks(&[&whole(4, b"preview"), &whole(3, b"thumb")]),
                preview,
            ),
            (
                "empty",
                blocks(&[&whole(5, b""), &whole(4, b"")]),
                "\"VRD\"",
            ),
            (
                "padded",
                blocks(&[&ihl(4, b"preview\0\0", 7, 9), &codec]),
                codec_name,
            ),
            (
                "twice",
                blocks(&[&whole(5, b"9.9"), &codec]),
                "\"CanonVRD:RawCodecVersion\"",
            ),
            ("no null", blocks(&[&whole(5, b"4.5\n")]), "4.5"),
            ("bytes after", blocks(&[&codec, &[0; 47]]), codec_name),
            ("no header", blocks(&[&codec, &[0; 48]]), corrupted),
            ("size too large", blocks(&[&ihl(4, b"abc", 4, 3)]), bad),
            ("next too large", blocks(&[&ihl(4, b"abc", 3, 4)]), bad),
            (
                "largest",
                blocks(&[&ihl(0xffff_ffff, b"", 0xffff_ffff, 0xffff_ffff)]),
                "\"Bad size for VRD IHL tag 0xffffffff\"",
            ),
        ],
    );
}

// Headers and footers that are wrong, and lengths in the footer (the one that
// ExifTool reads) that aren't the record's.
#[test]
fn headers_and_footers_match_perl() {
    let good = record(&block(XMP, PACKET));
    let len = good.len();
    let edit = |at: usize, bytes: &[u8]| {
        let mut data = good.clone();
        put(&mut data, at, bytes);
        data
    };
    let length = |len: usize| edit(good.len() - 0x2c, &be(len));
    let size = len - 0x5c;
    let bad = "\"Bad CanonVRD trailer\"";
    check(
        "vrd",
        &[
            ("good", good.clone(), RATING),
            ("length in the header", edit(0x18, &be(1)), RATING),
            ("no footer", good[..len - 0x40].to_vec(), FORMAT_ERROR),
            ("bad footer", edit(len - 0x40, b"c"), FORMAT_ERROR),
            ("byte after", [&good[..], b"\0"].concat(), FORMAT_ERROR),
            ("too long", length(size + 1), bad),
            ("too short", length(size - 1), bad),
            ("no length", length(0), bad),
            ("2 GB", length(0x8000_0000 - 0x5c), bad),
            ("just less", length(0x8000_0000 - 0x5d), bad),
            ("4 GB", length(0xffff_ffff), bad),
            ("only a header", good[..0x1c].to_vec(), FORMAT_ERROR),
            ("less than one", good[..0x1b].to_vec(), "format error"),
            ("not a record", edit(3, b"n"), "format error"),
            ("two", [&good[..], &good].concat(), RATING),
        ],
    );
}

#[test]
fn sample_vrd_file_matches_perl() {
    let file = PathBuf::from(vendored("CanonVRD.vrd"));
    let name = file.to_str().unwrap();
    let commands = vec![
        literal(&file),
        photostructure(&file),
        command("-j -b -CanonVRD -VRDVersion FILE", name),
        command("-j -G1 -CanonVRD:all -n FILE", name),
    ];
    let out = check_commands(&commands);
    assert!(out.contains("\"CanonVRD\": \"base64:"), "{out}");
    check_commands(&commands.into_iter().rev().collect::<Vec<_>>());
    unsupported(&command("-j -v -all FILE", name));
}

const EDIT4: u32 = 0xffff_00f7;

/// An entry of DR4 data: its tag, format, flags and value.
type Entry<'a> = (u32, u32, [u32; 3], &'a [u8]);

/// Numbers of one size in `order`, from big-endian ones.
fn ordered(order: &[u8], size: usize, data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    if order == b"II" {
        data.chunks_mut(size).for_each(<[u8]>::reverse);
    }
    data
}

/// DR4 data in this byte order, whose directory says that it has `count`
/// entries, with the `extra` bytes after the values. (The values are given
/// in that order.)
fn dr4_with(order: &[u8], entries: &[Entry], count: usize, extra: &[u8]) -> Vec<u8> {
    let mut words = vec![0x8000_0331, 3, 4, 5, count as u32, 0];
    let mut values = Vec::new();
    let start = 36 + 28 * entries.len();
    for (tag, format, flags, value) in entries {
        words.extend([*tag, *format]);
        words.extend(flags);
        words.extend([(start + values.len()) as u32, value.len() as u32]);
        values.extend(*value);
    }
    let words: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    let magic = b"\x04\0\x04\0\x06\0\0\0";
    let words = ordered(order, 4, &words);
    [order, order, magic, &words, &values, extra].concat()
}

/// A DR4 file.
fn dr4(entries: &[Entry]) -> Vec<u8> {
    dr4_with(b"II", entries, entries.len(), &[0; 4])
}

fn le(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn doubles(values: &[f64]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

const OFF: [u32; 3] = [0, 0, 0];
const ON: [u32; 3] = [1, 1, 1];

/// The IDs of CanonVRD::DR4 that hold values, and ones that it lacks.
const TAGS: &[u32] = &[
    0x10002,
    0x10003,
    0x10018,
    0x10020,
    0x10021,
    0x10100,
    0x10101,
    0x10200,
    0x20001,
    0x20101,
    0x20102,
    0x20105,
    0x20106,
    0x20125,
    0x20200,
    0x20301,
    0x20302,
    0x20303,
    0x20304,
    0x20305,
    0x20306,
    0x20307,
    0x20308,
    0x20309,
    0x2030a,
    0x2030b,
    0x2030c,
    0x20310,
    0x20311,
    0x20410,
    0x20411,
    0x20500,
    0x20600,
    0x20601,
    0x20670,
    0x20701,
    0x20702,
    0x20703,
    0x20704,
    0x20705,
    0x20706,
    0x20707,
    0x20708,
    0x20709,
    0x2070b,
    0x20900,
    0x20901,
    0x20910,
    0x20b10,
    0x20b12,
    0x20b20,
    0x20b21,
    0x20b30,
    0x30101,
    0x30102,
    0xf0500,
    0xf0512,
    0,
    0xffff_ffff,
];

// Every tag in every format, with values that the tables have names for and
// with others.
#[test]
fn dr4_values_match_perl() {
    let mut cases = Vec::new();
    let small = [0, 1, 2, 5, 9, 0x81, 0xff].map(|n| le(&[n]));
    let small = small.iter().map(|v| (1, v.clone()));
    let numbers = [
        (1, le(&[0xffff_ffff])),
        (2, b"14 name\0\0".to_vec()),
        (2, b"".to_vec()),
        (8, le(&[3, 4, 5])),
        (9, le(&[0xffff_ffff])),
        (9, le(&[1])[..3].to_vec()),
        (13, doubles(&[-0.25])),
        (13, doubles(&[2.0])),
        (13, doubles(&[1e-101])),
        (13, doubles(&[-1e-99])),
        (13, doubles(&[f64::NAN])),
        (13, doubles(&[f64::INFINITY])),
        (13, doubles(&[1.0 / 3.0, 7.0])),
        (13, doubles(&[1.0])[..7].to_vec()),
        (13, doubles(&[])),
        (24, le(&[1, 0xffff_fffe, 3, 4])),
        (33, le(&[14, 1, 2, 3])),
        (38, doubles(&[14.0, 0.5, -1e300, 1e-200])),
        (255, b"\0\x01\xff".to_vec()),
        (254, b"\0\x01\xff".to_vec()),
        (0, b"".to_vec()),
        (0xffff_ffff, b"ab".to_vec()),
    ];
    for (i, (format, value)) in small.chain(numbers).enumerate() {
        let entries: Vec<Entry> = TAGS
            .iter()
            .map(|&tag| (tag, format, if i % 2 == 0 { ON } else { OFF }, &value[..]))
            .collect();
        cases.push((format!("{i} {format}"), dr4(&entries)));
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, data)| (&name[..], data.clone(), "\"CanonVRD:DR4CameraModel\""))
        .collect();
    check("dr4", &cases);
}

// The directories inside DR4 data: whole, cut off and empty.
#[test]
fn dr4_directories_match_perl() {
    let curve: Vec<u32> = (0..160).map(|n| if n % 38 == 7 { 3 } else { n }).collect();
    let curve = le(&curve);
    let gamma = |v: f64| doubles(&[v; 18]);
    let crop = [
        &le(&[1, 600, 400, 0xffff_ffff, 5, 60, 40, 90])[..],
        &doubles(&[1.25]),
        &le(&[7, 8]),
    ]
    .concat();
    let entries = |gamma: &[u8], cut: usize| {
        let part = |data: &[u8]| data[..data.len().min(cut)].to_vec();
        let (stamp, dust) = (le(&[1, 2, 3, 4]), le(&[0, 0, 1]));
        let parts = [&curve[..], gamma, &crop, &stamp, &dust].map(part);
        let ids = [0x20400, 0x20a00, 0xf0100, 0xf0510, 0xf0511];
        let entries: Vec<Entry> = std::iter::zip(ids, &parts)
            .map(|(id, data)| (id, 255, ON, &data[..]))
            .collect();
        dr4(&entries)
    };
    let mut cases = Vec::new();
    for v in [
        0.0,
        -0.0,
        -3.5,
        5e-324,
        2.34375,
        2.3437500001,
        1200.0,
        16383.0,
        16383.75,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        cases.push((format!("gamma {v:e}"), entries(&gamma(v), 1000)));
    }
    for cut in [0, 1, 4, 9, 12, 31, 40, 42, 100] {
        cases.push((format!("cut at {cut}"), entries(&gamma(9.0), cut)));
    }
    // (with a format that isn't binary, and one that ExifTool doesn't know)
    for format in [2, 1, 13, 7] {
        let data = doubles(&[1.0]);
        let ids = [0x20400, 0x20a00, 0xf0100, 0xf0510, 0xf0511];
        let entries = ids.map(|id| (id, format, OFF, &data[..]));
        cases.push((format!("format {format}"), dr4(&entries)));
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, data)| (&name[..], data.clone(), "\"CanonVRD:ToneCurveOriginal\""))
        .collect();
    check("dr4", &cases);
}

// Whole numbers around the largest ones that Perl prints as integers after it
// compares them: a value alone, and one of the gamma curve, which only -n shows
// as it is.
#[test]
fn large_dr4_doubles_match_perl() {
    let dir = Scratch::new();
    let mut commands = Vec::new();
    let two53 = 9_007_199_254_740_992.0;
    let large = [
        999_999_999_999_999.0,
        1e15,
        1e15 + 0.5,
        2.5e15,
        two53 - 1.0,
        two53,
        1e16,
    ];
    let values = large.iter().flat_map(|&v| [v, -v]).chain([0.0, -0.0]);
    for (i, v) in values.enumerate() {
        let (one, two, gamma) = (doubles(&[v]), doubles(&[v, v]), doubles(&[v; 18]));
        let entries = [
            (0x20410, 13, OFF, &one[..]),
            (0x20411, 38, OFF, &one),
            (0x20702, 13, OFF, &one),
            (0x30101, 13, OFF, &one),
            (0x30102, 38, OFF, &two),
            (0x20a00, 255, OFF, &gamma),
        ];
        let file = dir.write(&format!("{i}.dr4"), &dr4(&entries));
        commands.push(literal(&file));
        commands.push(photostructure(&file));
        let name = file.to_str().unwrap();
        commands.push(command("-j -struct -G -n -all FILE", name));
    }
    let out = check_commands(&commands);
    for tag in ["ToneCurveBrightness", "GammaWhitePoint"] {
        let text = format!("\"CanonVRD:{tag}\": \"-1000000000000000\"");
        assert!(out.contains(&text), "{text}: {out}");
    }
}

// The header and the directory: both byte orders, repeated entries, counts,
// offsets and lengths that are wrong, and files that aren't DR4 files.
#[test]
fn dr4_structure_matches_perl() {
    let seven = le(&[7]);
    let rotation = [(0x10002, 1, OFF, &seven[..])];
    let angle = (0x10003, 1, OFF, &seven[..]);
    let good = dr4(&rotation);
    let edit = |at: usize, bytes: &[u8]| {
        let mut data = good.clone();
        put(&mut data, at, bytes);
        data
    };
    let count = |n: usize| dr4_with(b"II", &rotation, n, &[0; 4]);
    let big = [0, 0, 0, 7];
    let found = "\"CanonVRD:Rotation\": 7";
    let invalid = "\"Invalid DR4 directory\"";
    let model = "\"CanonVRD:DR4CameraModel\"";
    let size = good.len();
    check(
        "dr4",
        &[
            ("good", good.clone(), found),
            ("empty", dr4(&[]), model),
            ("version 5", edit(4, b"\x05"), found),
            ("version bar", edit(4, b"|"), found),
            ("version 6", edit(4, b"\x06"), "\"Bad IFD0 directory\""),
            ("twice", dr4(&[rotation[0], rotation[0]]), found),
            (
                "three tags",
                dr4(&[rotation[0], angle, (0x20400, 255, ON, &seven)]),
                found,
            ),
            ("count of 0", count(0), model),
            ("count of 2", count(2), invalid),
            ("largest count", count(0xffff_ffff), invalid),
            ("no more bytes", dr4_with(b"II", &rotation, 1, b""), model),
            ("one more byte", dr4_with(b"II", &rotation, 1, b"\0"), found),
            ("largest offset", edit(36 + 20, &[0xff; 4]), model),
            ("largest length", edit(36 + 24, &[0xff; 4]), model),
            ("offset 0", edit(36 + 20, &[0; 4]), "\"CanonVRD:Rotation\""),
            ("length 0", edit(36 + 24, &[0; 4]), model),
            ("no directory", good[..36].to_vec(), invalid),
            ("only a header", good[..32].to_vec(), invalid),
            ("less", good[..31].to_vec(), invalid),
            ("only magic", good[..8].to_vec(), invalid),
            ("not even that", good[..7].to_vec(), "\"SourceFile\""),
            ("cut off", good[..size - 5].to_vec(), model),
        ],
    );
    // in a VRD file, where the byte order can be anything
    let within = |data: &[u8]| record(&block(EDIT4, &[&sized(data)[..], &[0; 4]].concat()));
    let motorola = dr4_with(b"MM", &[(0x10002, 1, OFF, &big)], 1, &[0; 4]);
    let mut neither = good.clone();
    put(&mut neither, 0, b"IM");
    let edit1 = block(EDIT, &sized(&ver1(340, 5)));
    let edit4 = block(EDIT4, &sized(&good));
    check(
        "vrd",
        &[
            ("II", within(&good), found),
            ("MM", within(&motorola), found),
            ("neither", within(&neither), invalid),
            ("short", within(&good[..31]), invalid),
            ("nothing", within(b""), "\"VRD\""),
            ("no end", record(&edit4), found),
            ("both", record(&[&edit1[..], &edit4].concat()), found),
            (
                "both reversed",
                record(&[&edit4[..], &edit1].concat()),
                VERSION,
            ),
            ("again", record(&[&edit4[..], &edit4].concat()), found),
        ],
    );
}

#[test]
fn sample_dr4_file_matches_perl() {
    let sample = PathBuf::from(vendored("CanonVRD.dr4"));
    let dir = Scratch::new();
    let data = std::fs::read(&sample).unwrap();
    // (Perl's WrapDR4)
    let data = record(&block(EDIT4, &[&sized(&data)[..], &[0; 4]].concat()));
    let wrapped = dir.write("wrapped.vrd", &data);
    let mut commands = Vec::new();
    for file in [&sample, &wrapped] {
        let name = file.to_str().unwrap();
        commands.push(literal(file));
        commands.push(photostructure(file));
        commands.push(command("-j -b -CanonDR4 -CanonVRD FILE", name));
        commands.push(command("-j -G1 -CanonDR4:all -n FILE", name));
    }
    let out = check_commands(&commands);
    assert_eq!(out.matches("\"CanonDR4\": \"base64:").count(), 2, "{out}");
    assert!(!out.contains("\"CanonVRD\": "), "{out}");
    check_commands(&commands.into_iter().rev().collect::<Vec<_>>());
}

/// A sample of ExifTool's own.
fn sample(name: &str) -> Vec<u8> {
    std::fs::read(vendored(name)).unwrap()
}

/// A JPEG, or the start of one, before these trailers.
fn jpeg(trailers: &[&[u8]]) -> Vec<u8> {
    [&jpeg_with(&[])[..], &trailers.concat()].concat()
}

/// VRD records of edits by DPP 3, with an XMP block, and by DPP 4.
fn records() -> [Vec<u8>; 2] {
    let edit = block(EDIT, &sized(&ver1(340, 5)));
    let xmp = block(XMP, PACKET);
    let value = le(&[7]);
    let dr4 = dr4(&[(0x10002, 1, ON, &value)]);
    let edit4 = block(EDIT4, &[&sized(&dr4)[..], &[0; 4]].concat());
    [record(&[edit, xmp].concat()), record(&edit4)]
}

const ROTATION: &str = "\"CanonVRD:Rotation\": 7";
const CANON: &str = "\"EXIF:Make\": \"Canon\"";

// A trailer after each kind of image whose reader looks for one.
#[test]
fn trailers_of_images_match_perl() {
    let [vrd, dr4] = records();
    let sample_vrd = sample("CanonVRD.vrd");
    for (extension, name) in [
        ("jpg", "Canon.jpg"),
        ("cr2", "CanonRaw.cr2"),
        ("tif", "GeoTiff.tif"),
        ("dng", "DNG.dng"),
        ("rw2", "Panasonic.rw2"),
    ] {
        let image = sample(name);
        let with = |trailer: &[u8]| [&image[..], trailer].concat();
        check(
            extension,
            &[
                ("vrd", with(&vrd), RATING),
                ("dr4", with(&dr4), ROTATION),
                ("sample", with(&sample_vrd), "\"CanonVRD:PictureStyle\""),
            ],
        );
    }
    // a CRW file's raw directory ends at the end of the file, so only one that
    // ExifTool wrote has a trailer after it
    let crw = sample("CanonRaw.crw");
    let start = crw.windows(20).position(|w| w == SIGNATURE).unwrap();
    let len = crw.len();
    let mut bad = crw.clone();
    put(&mut bad, start, b"c");
    check(
        "crw",
        &[
            ("sample", crw.clone(), "\"XMP:Description\""),
            ("bad header", bad, "\"Bad CanonVRD trailer\""),
            ("none", crw[..start].to_vec(), "\"MakerNotes:Model\""),
            ("cut off", crw[..len - 1].to_vec(), "\"CRW\""),
        ],
    );
}

// Two trailers in both orders, and the same one twice.
#[test]
fn two_trailers_match_perl() {
    let [vrd, dr4] = records();
    let edits = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl";
    let rotation = [&[0; 40][..], b"\0\x02\0\0\0\x32\xa1\xb2\xc3\xd4"].concat();
    let color = "\"PhotoMechanic:ColorClass\"";
    let station = "\"FotoStation:Rotation\"";
    // (the AFCP trailer is searched for when it isn't where it says)
    let afcp = sample("AFCP.jpg");
    let end = afcp.windows(4).position(|w| w == b"AXS!").unwrap();
    let (image, afcp) = afcp.split_at(end);
    check(
        "jpg",
        &[
            ("vrd dr4", jpeg(&[&vrd, &dr4]), VERSION),
            ("dr4 vrd", jpeg(&[&dr4, &vrd]), ROTATION),
            ("twice", jpeg(&[&vrd, &vrd]), VERSION),
            ("edits vrd", jpeg(&[edits, &vrd]), color),
            ("vrd edits", jpeg(&[&vrd, edits]), RATING),
            ("station vrd", jpeg(&[&rotation, &vrd]), station),
            ("vrd station", jpeg(&[&vrd, &rotation]), RATING),
            ("afcp vrd", [image, afcp, &vrd].concat(), RATING),
            ("vrd afcp", [image, &vrd, afcp].concat(), RATING),
            ("three", jpeg(&[&vrd, edits, &dr4]), RATING),
        ],
    );
    let tiff = sample("GeoTiff.tif");
    let tiff = |trailers: &[&[u8]]| [&tiff[..], &trailers.concat()].concat();
    check(
        "tif",
        &[
            ("vrd dr4", tiff(&[&vrd, &dr4]), VERSION),
            ("dr4 vrd", tiff(&[&dr4, &vrd]), ROTATION),
            ("edits vrd", tiff(&[edits, &vrd]), color),
            ("vrd edits", tiff(&[&vrd, edits]), RATING),
        ],
    );
}

// Bytes before, between and after trailers, and trailers that aren't valid:
// reading stops there, and only a wrong header gives a warning.
#[test]
fn trailers_with_errors_match_perl() {
    let [vrd, dr4] = records();
    let len = vrd.len();
    let edit = |at: usize, bytes: &[u8]| {
        let mut data = vrd.clone();
        put(&mut data, at, bytes);
        data
    };
    let length = |n: usize| edit(len - 0x2c, &be(n));
    let bad = "\"Bad CanonVRD trailer\"";
    let image_len = jpeg(&[]).len();
    let long = [&XMP.to_be_bytes()[..], &[0xff; 4], PACKET].concat();
    check(
        "jpg",
        &[
            ("padding", jpeg(&[&[0; 100], &vrd]), RATING),
            ("one byte", jpeg(&[b"\0", &vrd]), RATING),
            ("other bytes", jpeg(&[b"\xff\xd8junk", &dr4]), ROTATION),
            ("padding between", jpeg(&[&vrd, &[0; 100], &dr4]), ROTATION),
            ("padding after", jpeg(&[&vrd, b"\0"]), CANON),
            ("bad header", jpeg(&[&edit(5, b"-")]), bad),
            ("bad footer", jpeg(&[&edit(len - 0x40, b"-")]), CANON),
            ("header length", jpeg(&[&edit(0x18, &be(0))]), RATING),
            ("no length", jpeg(&[&length(0)]), bad),
            ("whole file", jpeg(&[&length(len - 0x5c + image_len)]), bad),
            ("more", jpeg(&[&length(len - 0x5c + image_len + 1)]), bad),
            ("largest", jpeg(&[&length(0xffff_ffff)]), bad),
            ("bad then good", jpeg(&[&vrd, &edit(5, b"-")]), bad),
            ("good then bad", jpeg(&[&edit(5, b"-"), &vrd]), RATING),
            ("no blocks", jpeg(&[&record(b"")]), CANON),
            ("no blocks before", jpeg(&[&dr4, &record(b"")]), ROTATION),
            ("long block", jpeg(&[&record(&long)]), CORRUPT),
            // (the longer one starts where the other does)
            ("same start", jpeg(&[&record(&vrd)]), CORRUPT),
            (
                "only trailers",
                [&vrd[..], &dr4].concat(),
                "\"File:FileType\": \"VRD\"",
            ),
        ],
    );
    let dir = Scratch::new();
    let file = dir.write("fast.jpg", &jpeg(&[&vrd]));
    let fast = command("-j -struct -G -fast -all FILE", file.to_str().unwrap());
    let out = check_commands(&[fast, literal(&file)]);
    assert_eq!(out.matches(RATING).count(), 1, "{out}");
    let file = dir.write("short.jpg", &jpeg(&[&record(b"\0\0\0")]));
    let cause = "CanonVRD data too short for a block (a Perl warning)";
    assert_eq!(unsupported(&literal(&file)), cause);
}

// The samples' records, copied to other images by ExifTool.
#[test]
fn copied_records_match_perl() {
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (from, tag) in [("CanonVRD.vrd", "CanonVRD"), ("CanonVRD.dr4", "CanonDR4")] {
        for (name, extension) in [
            ("Writer.jpg", "jpg"),
            ("CanonRaw.crw", "crw"),
            ("CanonRaw.cr2", "cr2"),
            ("CanonRaw.cr3", "cr3"),
            ("GeoTiff.tif", "tif"),
        ] {
            let file = dir.write(&format!("{tag}.{extension}"), &sample(name));
            let args = format!(
                "-q -overwrite_original -tagsfromfile {} -{tag} FILE",
                vendored(from)
            );
            let exiftool = vendored("../../exiftool");
            let status = std::process::Command::new("perl")
                .arg(exiftool)
                .args(command(&args, file.to_str().unwrap()))
                .status();
            assert!(status.expect("perl").success(), "{file:?}");
            commands.push(literal(&file));
            commands.push(photostructure(&file));
            let name = file.to_str().unwrap();
            commands.push(command("-j -G1 -b -CanonVRD -CanonDR4 FILE", name));
        }
    }
    let out = check_commands(&commands);
    // (PhotoStructure's command ignores a JPEG's trailer)
    for tag in ["DR4CameraModel", "VRDVersion"] {
        let count = out.matches(&format!("\"CanonVRD:{tag}\"")).count();
        assert_eq!(count, 9, "{tag}: {out}");
    }
    check_commands(&commands.into_iter().rev().collect::<Vec<_>>());
}

// A CR3's record, which is read from memory: it is taken to start where the
// atom does, even with bytes before it.
#[test]
fn cr3_records_match_perl() {
    let [vrd, dr4] = records();
    let id = b"\x21\x0f\x16\x87\x91\x49\x11\xe4\x81\x11\x00\x24\x21\x31\xfc\xe4";
    let image = sample("CanonRaw.cr3");
    let cr3 = |parts: &[&[u8]]| {
        let data = atom(b"CNOP", &parts.concat());
        let uuid = atom(b"uuid", &[&id[..], &data].concat());
        [&image[..], &uuid].concat()
    };
    check(
        "cr3",
        &[
            ("dr4", cr3(&[&dr4]), ROTATION),
            ("vrd", cr3(&[&vrd]), RATING),
            ("before", cr3(&[&[0; 9], &dr4]), "\"CR3\""),
            ("long before", cr3(&[&vrd, &dr4]), "\"CR3\""),
            ("after", cr3(&[&dr4, b"\0"]), "\"CR3\""),
            ("empty", cr3(&[]), "\"CR3\""),
        ],
    );
    let dir = Scratch::new();
    let file = dir.write("a.cr3", &cr3(&[&vrd]));
    let name = file.to_str().unwrap();
    check_commands(&[command("-j -b -CanonVRD FILE", name)]);
    // CR3 files are read with ExtractEmbedded
    let exif = record(&block(IHL, &ihl(1, b"II*\0", 4, 4)));
    let file = dir.write("ihl.cr3", &cr3(&[&exif]));
    let cause = "process proc Image::ExifTool::CanonVRD::ProcessIHLExif";
    assert_eq!(unsupported(&literal(&file)), cause);
}
