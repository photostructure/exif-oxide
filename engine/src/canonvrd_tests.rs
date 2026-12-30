//! CanonVRD.pm against vendored ExifTool: whole files, read by both with both
//! commands.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::quicktime_tests::{literal, photostructure};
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
    let start = b"CANON OPTIONAL DATA\0";
    let len = be(data.len());
    let header = [&start[..], b"\0\x01\0\0", &len].concat();
    let footer = [&start[..], &len, &[0; 38], b"\xff\xd9"].concat();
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
