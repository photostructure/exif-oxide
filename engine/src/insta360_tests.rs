//! ProcessInsta360, and ProcessMOV's list of trailers, against vendored
//! ExifTool. ExifTool has no sample with this trailer: these are made after
//! the Perl sub, which reads each record type of theirs with -ee. Without that
//! option, as here, ExifTool only says that there is a trailer.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::quicktime_tests::{
    assert_has, atom, check, check_unsupported, ftyp, literal, mvhd, photostructure, sequence,
};
use crate::replay::tests::repo;
use crate::request_tests::{command, unsupported, vendored};
use crate::sony_tests::{check_files, jpeg_from};

const MAGIC: &[u8] = b"8db42d694ccc418790edff439fe026bf";
const USE_EE: &str = "\"ExifTool:Warning\": \"[minor] Use ExtractEmbedded option \
                      to extract timed metadata from Insta360 trailer";
const BAD_SIZE: &str = "\"ExifTool:Warning\": \"Bad Insta360 trailer size\"";
const CANON: &str = "\"EXIF:Make\": \"Canon\"";

/// Other trailers: PhotoMechanic, Vivo and OnePlus.
const EDITS: &[u8] = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl";
const VIVO: &[u8] = b"vivo{\"a\":1}\0\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1";
const ONE_PLUS: &[u8] = b"a value[{\"offset\":7}]jxrs\x16\0\0\0";
const COLOR: &str = "\"PhotoMechanic:ColorClass\"";
const INFO: &str = "\"Trailer:JSONInfo\"";

type Record<'a> = (u16, &'a [u8]);

/// An Insta360 trailer of these records that says it is `len` bytes long.
fn saying(records: &[Record], len: impl Fn(u32) -> u32) -> Vec<u8> {
    let mut out = Vec::new();
    for (id, data) in records {
        out.extend(*data);
        out.extend(id.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
    }
    out.extend([0; 32]);
    let len = len(out.len() as u32 + 40);
    out.extend(len.to_le_bytes());
    out.extend(3_u32.to_le_bytes());
    out.extend(MAGIC);
    out
}

fn insta360(records: &[Record]) -> Vec<u8> {
    saying(records, |len| len)
}

/// Numbers of 8 bytes, little-endian.
fn doubles(values: &[f64]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A trailer with a record of each type that the Perl sub reads.
fn all_records() -> Vec<u8> {
    let notes = b"\x0a\x06SER123\x12\x06Cam X9\x1a\x04v1.2\x2a\x052_0_1";
    let preview = b"\xff\xd8\xff\xe1preview";
    let time = 5000_u64.to_le_bytes();
    let motion56 = [&time[..], &doubles(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0])].concat();
    let motion20 = [&time[..], &[0x10, 0x80].repeat(6)].concat();
    let exposure = [&time[..], &doubles(&[0.01])].concat();
    let fix = |status: &[u8], ns: &[u8], ew: &[u8]| {
        let start = [&1_700_000_000_u32.to_le_bytes()[..], &[0; 4], &[250, 0]];
        let angle = |v: f64| doubles(&[v]);
        [
            &start.concat()[..],
            status,
            &angle(12.5),
            ns,
            &angle(34.25),
            ew,
            &doubles(&[1.5, 90.0, 100.0]),
        ]
        .concat()
    };
    let gps = [fix(b"A", b"S", b"O"), fix(b"V", b" ", b" ")].concat();
    insta360(&[
        (0x101, notes),
        (0x200, preview),
        (0x300, &motion56),
        (0x300, &motion20),
        (0x400, &exposure),
        (0x600, &time),
        (0x700, &gps),
        (0x900, b"unknown"),
    ])
}

/// A trailer with a directory of its records.
fn with_directory() -> Vec<u8> {
    let time = 7000_u64.to_le_bytes();
    let mut table = 0x600_u16.to_le_bytes().to_vec();
    table.extend(8_u32.to_le_bytes());
    table.extend(0_u32.to_le_bytes());
    insta360(&[(0x600, &time), (0, &table)])
}

fn jpeg(after: &[&[u8]]) -> Vec<u8> {
    [jpeg_with(&[]), after.concat()].concat()
}

/// A video with this after its boxes. Its dates give no warning, which would
/// hide those about trailers.
fn video(after: &[&[u8]]) -> Vec<u8> {
    let header = mvhd(3_800_000_000, 3_800_000_000);
    [sequence(b"mp42", &[header]), after.concat()].concat()
}

/// The warning about a trailer at the end of `file`.
fn at_end(file: &[u8], len: usize) -> String {
    let start = file.len() - len;
    format!(
        "\"ExifTool:Warning\": \"[minor] Insta360 trailer at offset 0x{start:x} ({len} bytes)\""
    )
}

// ExifTool itself reads what these tests build, each record type of it, when
// it is asked for embedded data. The engine leaves that to it.
#[test]
fn exiftool_reads_these_trailers() {
    let dir = Scratch::new();
    let boxed = video(&[&atom(b"inst", &all_records())]);
    for (name, data) in [
        ("a.jpg", jpeg(&[&all_records()])),
        ("b.insp", jpeg(&[&all_records()])),
        ("c.mp4", video(&[&all_records()])),
        ("d.insv", video(&[&all_records()])),
        ("e.insv", boxed),
        ("f.insv", video(&[&with_directory()])),
    ] {
        let file = dir.write(name, &data);
        let args = command("-j -struct -G -ee -all FILE", file.to_str().expect("path"));
        let perl = Command::new("perl")
            .arg(repo().join("third-party/exiftool/exiftool"))
            .args(&args)
            .output()
            .expect("perl");
        assert!(perl.stderr.is_empty());
        let out = String::from_utf8_lossy(&perl.stdout);
        let records: &[&str] = match name {
            "f.insv" => &["\"Trailer:VideoTimeStamp\": 7.000"],
            _ => &[
                "\"Trailer:SerialNumber\": \"SER123\"",
                "\"Trailer:Model\": \"Cam X9\"",
                "\"Trailer:Firmware\": \"v1.2\"",
                "\"Trailer:Parameters\": \"2 0 1\"",
                "\"Trailer:PreviewImage\": \"(Binary data 11 bytes",
                "\"Trailer:Accelerometer\"",
                // (the 20-byte record, the last of the two and the first read)
                "\"Trailer:Accelerometer\": \"0.016 0.016 0.016\"",
                "\"Trailer:AngularVelocity\"",
                "\"Trailer:ExposureTime\"",
                "\"Trailer:VideoTimeStamp\"",
                "\"Trailer:GPSLatitude\": \"12 deg 30' 0.00\\\" S\"",
                "\"Trailer:GPSLongitude\": \"34 deg 15' 0.00\\\" W\"",
            ],
        };
        assert_has(&out, records);
        assert_eq!(unsupported(&args), "exiftool option -ee");
    }
}

// JPEG files: each record type, none, and lengths that aren't right.
#[test]
fn jpeg_trailers_match_perl() {
    let any = |len: u32| jpeg(&[&saying(&[(0x400, &[1; 16])], |_| len)]);
    let size = any(0).len() as u32;
    let edit = |from_end: usize, byte: u8| {
        let mut bad = all_records();
        let at = bad.len() - from_end;
        bad[at] = byte;
        jpeg(&[&bad])
    };
    let one = |id: u16, data: &[u8]| jpeg(&[&insta360(&[(id, data)])]);
    check_files(&[
        ("all", jpeg(&[&all_records()]), USE_EE),
        ("directory", jpeg(&[&with_directory()]), USE_EE),
        ("none", jpeg(&[&insta360(&[])[..]]), USE_EE),
        ("notes", one(0x101, b"\x0a\x01a"), USE_EE),
        ("preview", one(0x200, b"\xff\xd8\xff\xe1"), USE_EE),
        ("unknown preview", one(0x200, b"\0\0\x01\x34"), USE_EE),
        ("empty record", one(0x300, b""), USE_EE),
        ("odd record", one(0x300, &[0; 21]), USE_EE),
        (
            "repeated",
            jpeg(&[&insta360(&[(0x600, &[0; 8]), (0x600, &[0; 8])])]),
            USE_EE,
        ),
        ("length 0", any(0), USE_EE),
        ("length 1", any(1), USE_EE),
        ("length 78", any(78), USE_EE),
        ("length of the image too", any(size - 1), USE_EE),
        ("length of the file", any(size), USE_EE),
        ("longer than the file", any(size + 1), BAD_SIZE),
        ("longest", any(u32::MAX), BAD_SIZE),
        ("zeros before", jpeg(&[&[0; 100], &all_records()]), USE_EE),
        ("zero after", jpeg(&[&all_records(), b"\0"]), CANON),
        // (IdentifyTrailer takes it, and ProcessInsta360 doesn't)
        ("newline after", jpeg(&[&all_records(), b"\n"]), CANON),
        ("bad signature", edit(1, b'F'), CANON),
        ("bad signature start", edit(32, b'9'), CANON),
        ("only a signature", jpeg(&[MAGIC]), BAD_SIZE),
        (
            "cut",
            jpeg(&[&all_records()[..all_records().len() - 1]]),
            CANON,
        ),
    ]);
}

// With other trailers, in both orders. ExifTool gives a warning once, so what
// is before a trailer shows that it was read past.
#[test]
fn several_trailers_match_perl() {
    let trailer = all_records();
    let short = insta360(&[]);
    check_files(&[
        ("PhotoMechanic, Insta360", jpeg(&[EDITS, &trailer]), COLOR),
        ("Insta360, PhotoMechanic", jpeg(&[&trailer, EDITS]), USE_EE),
        ("Vivo, Insta360", jpeg(&[VIVO, &trailer]), INFO),
        ("Insta360, Vivo", jpeg(&[&trailer, VIVO]), USE_EE),
        ("OnePlus, Insta360", jpeg(&[ONE_PLUS, &trailer]), INFO),
        ("Insta360, OnePlus", jpeg(&[&trailer, ONE_PLUS]), USE_EE),
        ("two", jpeg(&[EDITS, &trailer, &short]), COLOR),
        (
            "all",
            jpeg(&[&trailer, EDITS, VIVO, ONE_PLUS, &short]),
            USE_EE,
        ),
        (
            "bad size last",
            jpeg(&[EDITS, &saying(&[], |_| u32::MAX)]),
            BAD_SIZE,
        ),
        (
            "bad size first",
            jpeg(&[&saying(&[], |_| u32::MAX), EDITS]),
            BAD_SIZE,
        ),
        ("size 0 last", jpeg(&[EDITS, &saying(&[], |_| 0)]), USE_EE),
        ("padding between", jpeg(&[EDITS, b"\0", &trailer]), USE_EE),
    ]);
}

// Trailers after TIFF and CRW data, and a byte. (The CRW file has a CanonVRD
// trailer.)
#[test]
fn other_files_match_perl() {
    let tiff = &jpeg_from("Acme", "A1", &[], |_| Vec::new())[12..];
    let crw = std::fs::read(vendored("CanonRaw.crw")).expect("CanonRaw.crw");
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (name, data) in [("a.tif", tiff), ("b.crw", &crw)] {
        let file = dir.write(name, &[data, b"\0", EDITS, &all_records()].concat());
        let out = check_session(std::slice::from_ref(&file), "-all");
        // (a CRW file with bytes after it has a warning of its own first)
        let expected = [USE_EE, "CRW file format error"][usize::from(name == "b.crw")];
        assert!(out.contains(expected) && out.contains(COLOR), "{out}");
        commands.extend([literal(&file), photostructure(&file)]);
    }
    check_commands(&commands);
}

/// Read each video as MP4 and as INSV, with both commands and with
/// PhotoStructure's without -fast. Returns what the first prints for MP4.
fn check_videos(cases: &[(&str, Vec<u8>, String)]) {
    let files: Vec<(String, &Vec<u8>)> = cases
        .iter()
        .map(|(name, data, _)| (format!("{}.mp4", name.replace(' ', "_")), data))
        .collect();
    let files: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (&n[..], (*d).clone())).collect();
    // (PhotoStructure's command leaves out minor warnings)
    let (out, _) = check(&files);
    let answers: Vec<&str> = out.split("}]\n").collect();
    for (n, (name, _, expected)) in cases.iter().enumerate() {
        assert!(answers[n].contains(expected), "{name}: {}", answers[n]);
    }
    let dir = Scratch::new();
    let insv = |(n, (_, data, _)): (usize, &(&str, Vec<u8>, String))| {
        dir.write(&format!("{n}.insv"), data)
    };
    let insv: Vec<PathBuf> = cases.iter().enumerate().map(insv).collect();
    let slow = |file: &Path| {
        let mut args = photostructure(file);
        args.retain(|a| a != "-fast");
        args
    };
    let mut commands: Vec<_> = insv
        .iter()
        .flat_map(|f| [literal(f), photostructure(f), slow(f)])
        .collect();
    check_commands(&commands);
    commands.reverse();
    check_commands(&commands);
}

// Videos with a trailer after their boxes, whose lengths may not be right.
#[test]
fn video_trailers_match_perl() {
    let trailer = all_records();
    let len = trailer.len();
    let any = |len: u32| video(&[&saying(&[(0x400, &[1; 16])], |_| len)]);
    let size = any(0).len() as u32;
    let own = saying(&[(0x400, &[1; 16])], |_| 0).len() as u32;
    let warning = |file: Vec<u8>, len: usize| {
        let expected = at_end(&file, len);
        (file, expected)
    };
    let mut bad = trailer.clone();
    *bad.last_mut().unwrap() = b'F';
    let free = atom(b"free", &[0; 8]);
    let mut cases = Vec::new();
    let mut add = |name, (file, expected): (Vec<u8>, String)| cases.push((name, file, expected));
    add("all", warning(video(&[&trailer]), len));
    add("none", warning(video(&[&insta360(&[])]), 72));
    add("free before", warning(video(&[&free, &trailer]), len));
    let is_mp4 = || String::from("\"File:FileType\": \"MP4\"");
    add("zeros before", (video(&[&[0; 20], &trailer]), is_mp4()));
    add("zero after", (video(&[&trailer, b"\0"]), is_mp4()));
    add("bad signature", (video(&[&bad]), is_mp4()));
    add("only a signature", (video(&[&[1; 8], MAGIC]), is_mp4()));
    add("in the movie", warning(any(own + 9), own as usize + 9));
    add("whole file", warning(any(size), size as usize));
    add("length 1", (any(1), is_mp4()));
    add("length 40", (any(40), is_mp4()));
    add("a byte shorter", (any(own - 1), is_mp4()));
    add("a header shorter", (any(own - 8), is_mp4()));
    // (a start before the file)
    let start = i64::from(size) - 0xffff_ffff;
    let text = format!("offset 0x{start:x} (4294967295 bytes)");
    add("longest", (any(u32::MAX), text));
    let two = video(&[&insta360(&[]), &trailer]);
    let start = two.len() - len - 72;
    add("two", (two, format!("offset 0x{start:x} (72 bytes)")));
    check_videos(&cases);
}

// The `inst` box, whose payload is a trailer. It isn't taken for a trailer
// after the boxes if it starts where it says.
#[test]
fn inst_boxes_match_perl() {
    let trailer = all_records();
    let inst = atom(b"inst", &trailer);
    let free = atom(b"free", &[0; 8]);
    let use_ee = || USE_EE.to_owned();
    let is_mp4 = || String::from("\"File:FileType\": \"MP4\"");
    let mut truncated = inst.clone();
    truncated[3] = truncated[3].wrapping_add(9);
    // (a length that takes in the header of the box, or part of it)
    let longer = |more: u32| {
        let trailer = saying(&[], |len| len + more);
        let file = video(&[&atom(b"inst", &trailer)]);
        let expected = at_end(&file, 72 + more as usize);
        (file, expected)
    };
    let shorter = video(&[&atom(b"inst", &saying(&[], |len| len - 1))]);
    let whole = longer(8);
    let part = longer(7);
    check_videos(&[
        ("last", video(&[&inst]), use_ee()),
        ("before another box", video(&[&inst, &free]), use_ee()),
        ("two", video(&[&inst, &inst]), use_ee()),
        ("a trailer too", video(&[&inst, &trailer]), use_ee()),
        ("empty", video(&[&atom(b"inst", b"")]), is_mp4()),
        (
            "not a trailer",
            video(&[&atom(b"inst", &[1; 90])]),
            is_mp4(),
        ),
        ("past the end", video(&[&truncated]), is_mp4()),
        ("shorter", shorter, use_ee()),
        ("its header too", whole.0, whole.1),
        ("part of its header", part.0, use_ee()),
        (
            "bad size",
            video(&[&atom(b"inst", &saying(&[], |_| u32::MAX)), &free]),
            BAD_SIZE.to_owned(),
        ),
    ]);
}

// HEIC and MOV files take the same way. A CR3 file, for which ProcessMOV sets
// the ExtractEmbedded option, reads the records.
#[test]
fn other_quicktime_files_match_perl() {
    let trailer = all_records();
    let dir = Scratch::new();
    let sample = |name| std::fs::read(vendored(name)).expect("a sample");
    let mut commands = Vec::new();
    for name in ["QuickTime.mov", "QuickTime.heic", "QuickTime.m4a"] {
        let data = [sample(name), trailer.clone()].concat();
        let file = dir.write(name, &data);
        let out = check_commands(&[literal(&file)]);
        assert!(out.contains("Insta360 trailer at offset"), "{out}");
        commands.extend([literal(&file), photostructure(&file)]);
    }
    check_commands(&commands);
    // (in an `inst` box, it is ProcessInsta360 that stops)
    let inst = [&atom(b"inst", &trailer)[..], &atom(b"free", b"")].concat();
    for after in [trailer, inst] {
        let cr3 = [sample("CanonRaw.cr3"), after].concat();
        let cause = unsupported(&literal(&dir.write("a.cr3", &cr3)));
        assert_eq!(cause, "Insta360 records (ExtractEmbedded option)");
    }
}

// A JPEG with this trailer loads QuickTime.pm, whose Composite tags later
// files in the session then get in another order.
#[test]
fn sessions_match_perl() {
    let dir = Scratch::new();
    let insp = dir.write("a.insp", &jpeg(&[&all_records()]));
    let insv = dir.write("b.insv", &video(&[&all_records()]));
    let mut files = vec![insp, insv];
    let samples = ["Canon.jpg", "Nikon.jpg", "GPS.jpg", "Sony.jpg", "XMP.jpg"];
    files.extend(samples.map(|name| PathBuf::from(vendored(name))));
    files.push(vendored("QuickTime.mov").into());
    check_session(&files, "-all");
    files.reverse();
    check_session(&files, "-all");
}

// Trailers that aren't ported, before or after this one; and a length of 0,
// with which IdentifyTrailers finds the same trailer without end.
#[test]
fn unported_video_trailers_are_unsupported() {
    let trailer = insta360(&[]);
    let ligo = [&[1; 32][..], b"&&&&\0\0\0\x28"].concat();
    let mie = b"~\0\x04\0zmie~\0\0\x06\0\0\0\x0e\x10\x04";
    let mie = [&[0; 30][..], mie].concat();
    let zero = saying(&[], |_| 0);
    check_unsupported(&[
        ("a.mp4", video(&[&ligo, &trailer]), "LigoGPS trailer"),
        ("b.mp4", video(&[&trailer, &ligo]), "LigoGPS trailer"),
        ("c.mp4", video(&[&mie, &trailer]), "MIE trailer"),
        ("d.mp4", video(&[&trailer, &mie]), "MIE trailer"),
        (
            "e.mp4",
            video(&[&zero]),
            "Insta360 trailer with a length of 0",
        ),
    ]);
    // (an atom of a file that has no trailers ends the reading first)
    let ends = [&ftyp(b"mp42")[..], &trailer].concat();
    check(&[("f.mp4", ends)]);
}
