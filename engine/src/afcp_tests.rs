//! ProcessAFCP against vendored ExifTool: whole files with AFCP trailers at
//! the place they say, and at others that it has to search for.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::{literal, photostructure};
use crate::request_tests::vendored;
use crate::sony_tests::{check_files, jpeg_from};

type Entry<'a> = (&'a [u8; 4], &'a [u8]);

const IPTC: &[u8] = b"\x1c\x02\0\0\x02\0\x02\x1c\x02\x05\0\x04name\x1c\x02\x19\0\x03key";
const NAIL: &[u8] = b"0123456789ab\xff\xd8\xff\xdbimage";
const ENTRIES: &[Entry] = &[
    (b"IPTC", IPTC),
    (b"TEXT", b"some text"),
    (b"Nail", NAIL),
    (b"PrVw", b"0123456789abcdefghnot a jpeg"),
    (b"%SCC", b"unknown"),
];

/// `file` with an AFCP trailer of these entries, big-endian ("AXS!") or
/// little-endian ("AXS*"), whose positions are all wrong by `wrong`.
fn afcp(file: &[u8], big: bool, wrong: i64, entries: &[Entry]) -> Vec<u8> {
    let hdr = if big { b"AXS!" } else { b"AXS*" };
    let int16 = |n: usize| match big {
        true => (n as u16).to_be_bytes(),
        false => (n as u16).to_le_bytes(),
    };
    let int32 = |n: i64| match big {
        true => (n as u32).to_be_bytes(),
        false => (n as u32).to_le_bytes(),
    };
    let start = file.len() as i64 + wrong;
    let mut out = file.to_vec();
    out.extend([&hdr[..], b"\0\x01", &int16(entries.len()), b"\0\0\0\0"].concat());
    let mut at = start + 12 + 12 * entries.len() as i64;
    for (tag, value) in entries {
        out.extend([&tag[..], &int32(value.len() as i64), &int32(at)].concat());
        at += value.len() as i64;
    }
    entries.iter().for_each(|(_, value)| out.extend(*value));
    out.extend([&hdr[..], &int32(start), b"\0\0\0\0"].concat());
    out
}

/// A PhotoMechanic trailer with a ColorClass of 3.
const EDITS: &[u8] = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl";

const CANON: &str = "\"EXIF:Make\": \"Canon\"";
const TEXT: &str = "\"AFCP:Text\": \"some text\"";
const COLOR: &str = "\"PhotoMechanic:ColorClass\"";

// Trailers that start where they say, in both byte orders; every tag, sizes
// of zero, images with and without a JPEG header; alone and before another.
#[test]
fn trailers_match_perl() {
    let jpeg = jpeg_with(&[]);
    let with = |entries: &[Entry]| afcp(&jpeg, true, 0, entries);
    let edits = |file: Vec<u8>| [file, EDITS.to_vec()].concat();
    check_files(&[
        ("big", with(ENTRIES), TEXT),
        ("little", afcp(&jpeg, false, 0, ENTRIES), TEXT),
        ("iptc", with(ENTRIES), "\"IPTC:ObjectName\": \"name\""),
        (
            "thumbnail",
            with(&[(b"Nail", NAIL)]),
            "\"AFCP:ThumbnailImage\": \"(Binary data 9 bytes",
        ),
        (
            "not a jpeg",
            with(&[(b"PrVw", b"\xff\xd8\xff3456789abcdefghnot a jpeg")]),
            "\"AFCP:PreviewImage\": \"(Binary data 10 bytes",
        ),
        (
            "minolta byte",
            with(&[(b"PrVw", b"0123456789abcdefghx\xd8\xff\xdb")]),
            "\"AFCP:PreviewImage\": \"(Binary data 4 bytes",
        ),
        ("header only", with(&[(b"Nail", &NAIL[..18])]), CANON),
        (
            "18 bytes",
            with(&[(b"Nail", b"0123456789abcdefgh")]),
            "\"AFCP:ThumbnailImage\"",
        ),
        ("no entries", with(&[]), CANON),
        (
            "empty values",
            with(&[(b"IPTC", b""), (b"TEXT", b"")]),
            CANON,
        ),
        (
            "twice",
            with(&[
                (b"TEXT", b"a"),
                (b"TEXT", b"b"),
                (b"IPTC", IPTC),
                (b"IPTC", IPTC),
            ]),
            "\"AFCP:Text\"",
        ),
        ("before another", edits(with(ENTRIES)), TEXT),
        (
            "after another",
            afcp(&edits(jpeg.clone()), true, 0, ENTRIES),
            COLOR,
        ),
        (
            "junk before",
            afcp(&[&jpeg[..], b"junk"].concat(), true, 0, ENTRIES),
            TEXT,
        ),
        (
            "two trailers",
            afcp(&with(&[(b"TEXT", b"first")]), false, 0, ENTRIES),
            "\"AFCP:Text\": \"first\"",
        ),
    ]);
    // (an image too short for its header: Perl warns)
    let dir = Scratch::new();
    for value in [&b""[..], b"0123456789", &[b'x'; 17]] {
        let file = dir.write("short.jpg", &with(&[(b"Nail", value)]));
        assert!(unsupported_cause(&file).contains("shorter than its header"));
    }
    // (a tag that is a key of the table itself: Perl warns)
    let file = dir.write("key.jpg", &with(&[(b"VARS", b"a")]));
    assert!(unsupported_cause(&file).contains("tag ID conflicts"));
}

// Trailers whose positions are wrong: ExifTool searches for them from the end
// of the image, 64 kB at a time, after reading the trailers behind them.
#[test]
fn moved_trailers_match_perl() {
    let jpeg = jpeg_with(&[]);
    let after =
        |junk: &[u8], big: bool, wrong: i64| afcp(&[&jpeg[..], junk].concat(), big, wrong, ENTRIES);
    let adjusted = "\"ExifTool:Warning\": \"[minor] Adjusted AFCP offsets by ";
    let mut cases = vec![
        ("up", after(b"", true, 100), "offsets by -100\""),
        ("down", after(b"", true, -100), "offsets by 100\""),
        ("little", after(b"", false, 7), "offsets by -7\""),
        ("far", after(b"", true, 0xf000_0000), adjusted),
        // ("AXS*" is a pattern, which finds the place before the header)
        ("little after junk", after(b"some junk", false, 5), CANON),
        ("little after AX", after(b"AX", false, 5), CANON),
        ("little after xAX", after(b"xAX.", false, 5), CANON),
        ("after junk", after(b"some junk", true, 5), adjusted),
        ("after AXS", after(b"AXSAXS*AX", true, 5), adjusted),
        (
            "before another",
            [after(b"junk", true, 1), EDITS.to_vec()].concat(),
            adjusted,
        ),
        (
            "after another",
            afcp(&[&jpeg[..], EDITS].concat(), true, 3, ENTRIES),
            COLOR,
        ),
        (
            "two, one moved",
            afcp(&after(b"", true, 9), true, 0, &[(b"TEXT", b"second")]),
            adjusted,
        ),
        (
            "two moved",
            afcp(&after(b"", true, 9), true, 9, &[(b"TEXT", b"second")]),
            adjusted,
        ),
        (
            "footer only",
            [&jpeg[..], b"AXS!\0\0\0\x05\0\0\0\0"].concat(),
            CANON,
        ),
        (
            "footer after junk",
            [&jpeg[..], b"junk!AXS*\0\0\0\x05\0\0\0\0"].concat(),
            CANON,
        ),
    ];
    // (a header over the end of what is read at once, 12 bytes and 64 kB)
    let full = 12 + 65536;
    for len in [
        full - 5,
        full - 4,
        full - 3,
        full - 2,
        full - 1,
        full,
        full + 1,
    ] {
        cases.push(("long", after(&vec![b'A'; len], true, 5), adjusted));
    }
    cases.push(("longer", after(&vec![b'S'; 3 * full], true, 5), adjusted));
    cases.push(("long little", after(&vec![b'S'; full - 1], false, 5), CANON));
    let names: Vec<_> = (0..cases.len())
        .map(|i| format!("{i} {}", cases[i].0))
        .collect();
    let cases: Vec<_> = cases
        .into_iter()
        .zip(&names)
        .map(|((_, data, expected), name)| (&name[..], data, expected))
        .collect();
    check_files(&cases);
    // (one byte before "AXS*": Perl searches the same place for ever)
    let dir = Scratch::new();
    let cause = unsupported_cause(&dir.write("a.jpg", &after(b"x", false, 5)));
    assert!(cause.contains("without end"), "{cause}");
}

// Directories with a wrong count, size or position, and a header that isn't
// before its footer.
#[test]
fn damaged_directories_match_perl() {
    let jpeg = jpeg_with(&[]);
    let whole = afcp(&jpeg, true, 0, ENTRIES);
    let edit = |at: usize, bytes: &[u8]| {
        let mut file = whole.clone();
        file[jpeg.len() + at..][..bytes.len()].copy_from_slice(bytes);
        file
    };
    let bad = "\"ExifTool:Warning\": \"Bad AFCP directory\"";
    let error = "\"ExifTool:Error\": \"[minor] Error reading AFCP directory\"";
    let far = 0xffff_fff0_u32.to_be_bytes();
    let footer = whole.len() - jpeg.len() - 12;
    let own = (whole.len() as u32 - 12).to_be_bytes();
    // (moved by so much that its first position is before the file)
    let mut before = afcp(&jpeg, true, 1 << 20, ENTRIES);
    before[jpeg.len() + 20..][..4].copy_from_slice(&[0; 4]);
    check_files(&[
        ("count", edit(6, b"\xff\xff"), error),
        ("fewer", edit(6, b"\0\x02"), TEXT),
        ("more", edit(6, b"\0\x07"), "\"AFCP:Text\""),
        ("size", edit(16, &far), bad),
        ("size limit", edit(16, &0x8000_0000_u32.to_be_bytes()), bad),
        ("large size", edit(16, &0x7fff_ffff_u32.to_be_bytes()), bad),
        ("size past the end", edit(28, &[0, 1, 0, 0]), bad),
        ("position", edit(32, &far), bad),
        ("no position", edit(32, &[0; 4]), "\"AFCP:Text\""),
        ("before the file", before, "offsets by -1048576\""),
        ("own footer", edit(footer + 4, &own), CANON),
        ("header", edit(0, b"AXS*"), CANON),
        ("cut", whole[..whole.len() - 1].to_vec(), CANON),
    ]);
    // (one that says it starts where the next one does, or at its footer)
    let first = afcp(&jpeg, true, 0, &[]);
    let starting = |at: usize| {
        let mut file = afcp(&first, true, 0, ENTRIES);
        file[first.len() - 8..][..4].copy_from_slice(&(at as u32).to_be_bytes());
        file
    };
    check_files(&[("at the next", starting(first.len()), TEXT)]);
    let dir = Scratch::new();
    let len = starting(0).len();
    let cause = unsupported_cause(&dir.write("a.jpg", &starting(len - 12)));
    assert!(cause.contains("starts after its end"), "{cause}");
}

// The image before the trailer: one of two scans, whose second start looks
// for trailers again, and one without an end.
#[test]
fn images_before_a_trailer_match_perl() {
    let jpeg = jpeg_with(&[]);
    let image = |end: &[u8]| {
        let sos = jpeg.windows(2).rposition(|w| w == b"\xff\xda").unwrap();
        [&jpeg[..sos], b"\xff\xda\0\x02ab\xff\0c\xff\xd0d", end].concat()
    };
    let scans = image(b"\xff\xda\0\x02ef\xff\xd9");
    let edited = |file: Vec<u8>| [file, EDITS.to_vec()].concat();
    check_files(&[
        ("two scans", edited(afcp(&scans, true, 0, ENTRIES)), TEXT),
        (
            "two scans moved",
            edited(afcp(&scans, true, 1, ENTRIES)),
            TEXT,
        ),
        ("no end", afcp(&image(b""), true, 0, ENTRIES), TEXT),
        ("no end moved", afcp(&image(b""), true, 1, ENTRIES), CANON),
        (
            "comment after the scan",
            afcp(&image(b"\xff\xfe\0\x04hi\xff\xd9"), true, 1, ENTRIES),
            TEXT,
        ),
        (
            "bad segment after the scan",
            afcp(&image(b"\xff\xe1\0\0\xff\xd9"), true, 1, ENTRIES),
            CANON,
        ),
    ]);
}

// Trailers after TIFF and CRW data: the first is searched for from wherever
// the reading ended, the second isn't.
#[test]
fn other_files_match_perl() {
    let tiff = &jpeg_from("Acme", "A1", &[], |_| Vec::new())[12..];
    let sample = |name| std::fs::read(vendored(name)).expect("a sample");
    let (exif, crw) = (sample("ExifTool.tif"), sample("CanonRaw.crw"));
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (name, data, moved) in [
        ("a.tif", tiff, true),
        ("b.tif", &exif, true),
        ("c.crw", &crw, false),
    ] {
        for (n, wrong) in [0, 40, -40].into_iter().enumerate() {
            let data = [data, b"some junk"].concat();
            let file = dir.write(&format!("{n}{name}"), &afcp(&data, true, wrong, ENTRIES));
            let out = check_session(std::slice::from_ref(&file), "-all");
            assert_eq!(out.contains(TEXT), wrong == 0 || moved, "{out}");
            files.push(file);
        }
    }
    let mut commands: Vec<_> = files.iter().map(|f| literal(f)).collect();
    // (that of ExifTool.tif looks for its city)
    let others = files
        .iter()
        .filter(|f| !f.to_string_lossy().ends_with("b.tif"));
    commands.extend(others.map(|f| photostructure(f)));
    check_commands(&commands);
    commands.reverse();
    check_commands(&commands);
}

// ExifTool's own sample, with both commands.
#[test]
fn sample_file_reads_like_perl() {
    let file = PathBuf::from(vendored("AFCP.jpg"));
    let commands = [literal(&file), photostructure(&file)];
    let out = check_commands(&commands);
    // (its only entry is IPTC data)
    assert!(out.contains("\"IPTC:Category\""), "{out}");
    check_commands(&commands.into_iter().rev().collect::<Vec<_>>());
}
