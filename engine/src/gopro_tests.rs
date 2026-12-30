//! GoPro.pm ports against vendored ExifTool: ExifTool's own GoPro.jpg, and
//! JPEG and MP4 files made here.

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::{atom, ftyp};
use crate::replay::tests::repo;

/// A record: its ID, format code, value size, number of values and data,
/// padded to four bytes.
fn record(tag: &[u8; 4], fmt: u8, len: u8, count: u16, data: &[u8]) -> Vec<u8> {
    let mut out = [&tag[..], &[fmt, len], &count.to_be_bytes(), data].concat();
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

/// A record of text.
fn text(tag: &[u8; 4], value: &[u8]) -> Vec<u8> {
    record(tag, b'c', 1, value.len() as u16, value)
}

/// A container of these records.
fn container(tag: &[u8; 4], records: &[Vec<u8>]) -> Vec<u8> {
    let data = records.concat();
    record(tag, 0, 1, data.len() as u16, &data)
}

/// A JPEG with an EXIF segment in this byte order, then an APP6 segment that
/// holds these records.
fn jpeg(order: &[u8; 2], records: &[Vec<u8>]) -> Vec<u8> {
    let tiff: &[u8] = match order {
        b"MM" => b"Exif\0\0MM\0*\0\0\0\x08\0\0\0\0\0\0",
        _ => b"Exif\0\0II*\0\x08\0\0\0\0\0\0\0\0\0",
    };
    let app6 = [&b"GoPro\0"[..], &records.concat()].concat();
    jpeg_with(&[(0xe1, tiff.to_vec()), (0xe6, app6)])
}

/// An MP4 whose user data holds a GPMF box of these records.
fn mp4(records: &[Vec<u8>]) -> Vec<u8> {
    let gpmf = atom(b"GPMF", &records.concat());
    [ftyp(b"mp42"), atom(b"moov", &atom(b"udta", &gpmf))].concat()
}

/// Read each case's file in one session, then in the other order in another,
/// and look for its expected text.
fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let mut files: Vec<_> = cases
        .iter()
        .map(|(name, data, _)| dir.write(name, data))
        .collect();
    let out = check_session(&files, "-all");
    let answers: Vec<&str> = out.split("\"SourceFile\"").skip(1).collect();
    assert_eq!(answers.len(), cases.len());
    for ((name, _, expected), answer) in cases.iter().zip(answers) {
        assert!(answer.contains(expected), "{name}: {answer}");
    }
    files.reverse();
    check_session(&files, "-all");
}

#[test]
fn exiftools_own_file_reads_like_perl() {
    let file = repo().join("third-party/exiftool/t/images/GoPro.jpg");
    let name = file.to_str().expect("path").to_owned();
    let argv = |args: &[&str]| -> Vec<String> {
        let args = ["-j", "-struct", "-G"].iter().chain(args);
        let args = args.map(|a| a.to_string());
        args.chain([name.clone()]).collect()
    };
    let out = check_commands(&[
        argv(&["-all"]),
        argv(&["-APP6:all"]),
        argv(&["-MediaUniqueID#", "-GoPro:all"]),
    ]);
    assert!(out.contains("\"APP6:MediaUniqueID\""), "{out}");
}

// Each format code, in both byte orders, and the values that conversions of
// GoPro's own use.
#[test]
fn records_read_like_perl() {
    let records = vec![
        text(b"DVNM", b"Photo Global Settings"),
        text(b"FMWR", b"HD6.01\0\0"),
        record(b"VERS", b'B', 1, 3, &[7, 6, 4]),
        record(
            b"MUID",
            b'L',
            4,
            3,
            &[0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0],
        ),
        record(
            b"SHUT",
            b'f',
            4,
            2,
            &[0x3c, 0x23, 0xd7, 0x0a, 0x40, 0, 0, 0],
        ),
        record(b"TMPC", b'f', 4, 1, &[0x42, 0x04, 0, 0]),
        record(b"TZON", b's', 2, 1, &[0xfe, 0x20]),
        record(b"STMP", b'J', 8, 1, &[0, 0, 0, 0, 0, 0x98, 0x96, 0x80]),
        record(b"ZFOV", b'd', 8, 1, &[0x40, 0x62, 0x8a, 0xf3, 0, 0, 0, 0]),
        record(b"POLY", b'q', 4, 2, &[0, 1, 0x80, 0, 0xff, 0xff, 0x80, 0]),
        record(b"PIMX", b'b', 1, 2, &[0x7f, 0x80]),
        record(b"PIMN", b'l', 4, 1, &[0xff, 0xff, 0xff, 0xfe]),
        record(b"VRES", b'L', 4, 2, &[0, 0, 0x0f, 0xa0, 0, 0, 0x0b, 0xb8]),
        record(b"VFPS", b'L', 4, 2, &[0, 0, 0x75, 0x30, 0, 0, 0x03, 0xe9]),
        text(b"OREN", b"U"),
        text(b"PRTN", b"Y"),
        text(b"DZOM", b"?"),
        text(b"RMRK", b"caf\xe9"),
        // (a list of text, whose trailing spaces and nulls go)
        record(b"PTWB", b'c', 4, 3, b"AUTO5 \0 \0\0\0\0"),
        // (a list of IDs, and one alone)
        record(b"PTCL", b'F', 4, 2, b"FLATab  "),
        record(b"PTSH", b'F', 4, 1, b"HIGH"),
        // (a format the module doesn't name)
        record(b"RATE", b'x', 2, 2, b"1234"),
        record(b"WRGB", b'f', 4, 1, &[0x3f, 0x80, 0, 0]),
        // (an empty value, and tags that only the Unknown option prints)
        record(b"PRES", b'c', 0, 5, b""),
        record(b"DVID", b'L', 4, 1, &[0, 0, 0, 1]),
        text(b"QQQQ", b"no such tag"),
    ];
    let nested = vec![container(b"DEVC", &records)];
    check(&[
        ("big.jpg", jpeg(b"MM", &nested), "HD6.01"),
        ("little.jpg", jpeg(b"II", &nested), "[\"AUTO\",5,\"\"]"),
        ("flat.jpg", jpeg(b"MM", &records), "\"-08:00\""),
        ("movie.mp4", mp4(&nested), "\"QuickTime:DeviceName\""),
        ("flat.mp4", mp4(&records), "\"QuickTime:DeviceName\""),
    ]);
}

// The last record of a container is divided by the scale factors, a '?'
// record is laid out by the TYPE before it, and some tags print their units.
#[test]
fn scaled_structures_read_like_perl() {
    let scale = record(b"SCAL", b's', 2, 2, &[0, 10, 0, 4]);
    let values = record(b"PIMX", b'S', 2, 3, &[0, 5, 0, 6, 0, 7]);
    let types = |list: &[u8]| text(b"TYPE", list);
    let pressure = |count: u16, data: &[u8]| record(b"SCPR", b'?', 8, count, data);
    let units = record(b"UNIT", b'c', 3, 3, b"s\0\0Pa\0\xb0C\0");
    let one = [0, 0, 0, 5, 0, 7, 0xff, 0xf6];
    let two = [one, [0, 0, 0, 1, 0, 2, 0, 3]].concat();
    let stream = |records: &[Vec<u8>]| vec![container(b"STRM", records)];
    let jpeg = |records: &[Vec<u8>]| jpeg(b"MM", &stream(records));
    check(&[
        (
            "scaled.jpg",
            jpeg(&[scale.clone(), values.clone()]),
            "\"0.5 1.5 0.7\"",
        ),
        (
            // (only the last record is scaled)
            "middle.jpg",
            jpeg(&[scale.clone(), values.clone(), text(b"PTEV", b"1.0")]),
            "\"5 6 7\"",
        ),
        (
            "no_scale.jpg",
            jpeg(&[text(b"SCAL", b" "), values.clone()]),
            "\"5 6 7\"",
        ),
        (
            "structure.jpg",
            jpeg(&[types(b"LSs"), units.clone(), pressure(1, &one)]),
            // (the script prints a byte that isn't UTF-8 as "?")
            "\"5 s 7 Pa -10 ?C\"",
        ),
        (
            "structures.jpg",
            jpeg(&[
                types(b"LSs"),
                units.clone(),
                scale.clone(),
                pressure(2, &two),
            ]),
            "\"0.5 s 1.75 Pa -1 ?C\"",
        ),
        (
            // (as many units as values, or none are printed)
            "too_few_units.jpg",
            jpeg(&[types(b"LS"), units.clone(), pressure(1, &one)]),
            "\"5 7\"",
        ),
        (
            "no_type.jpg",
            jpeg(&[pressure(1, &one)]),
            "\"APP6:ScaledPressure\"",
        ),
        (
            // (an unknown code ends a structure, and so does its size)
            "short_types.jpg",
            jpeg(&[types(b"L!S"), pressure(1, &one)]),
            "\"APP6:ScaledPressure\": 5",
        ),
        (
            "long_types.jpg",
            jpeg(&[types(b"LSsL"), pressure(1, &one)]),
            "\"5 7 -10\"",
        ),
        (
            "unknown_type.jpg",
            jpeg(&[types(b"!"), pressure(1, &one)]),
            "\"APP6:ScaledPressure\"",
        ),
        (
            "scaled.mp4",
            mp4(&stream(&[scale, values])),
            "\"0.5 1.5 0.7\"",
        ),
    ]);
}

#[test]
fn damaged_records_read_like_perl() {
    let name = text(b"DVNM", b"Hero");
    let truncated = record(b"PRES", b'c', 1, 200, b"12MP");
    let big = record(b"PRES", b'c', 255, 0xffff, b"12MP");
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "truncated.jpg",
            jpeg(b"MM", &[name.clone(), truncated.clone()]),
            "Truncated GoPro record",
        ),
        (
            "huge.jpg",
            jpeg(b"MM", &[name.clone(), big]),
            "Truncated GoPro record",
        ),
        (
            "unrecognized.jpg",
            jpeg(
                b"MM",
                &[name.clone(), text(b"A.BC", b"x"), truncated.clone()],
            ),
            "Unrecognized GoPro record",
        ),
        (
            // (a null ID ends the records without a warning)
            "null.jpg",
            jpeg(b"MM", &[name.clone(), vec![0; 8], truncated.clone()]),
            "\"APP6:DeviceName\": \"Hero\"",
        ),
        (
            "short.jpg",
            jpeg(b"MM", &[name.clone(), b"PRESc\x01".to_vec()]),
            "\"APP6:DeviceName\": \"Hero\"",
        ),
        ("empty.jpg", jpeg(b"MM", &[]), "\"EXIF:Make\": \"Canon\""),
        (
            // (a container cut off by the end of the segment)
            "nested.jpg",
            jpeg(b"MM", &[container(b"DEVC", &[name, truncated])]),
            "Truncated GoPro record",
        ),
    ];
    check(&cases);
}

// ExifTool scans the media data of a CR3 for GPS and GoPro records, unless it
// has found embedded metadata already.
#[test]
fn gopro_records_stop_the_scan_of_media_data() {
    let gpmf = atom(b"GPMF", &text(b"DVNM", b"Hero"));
    let file = |user_data: &[u8]| {
        let mdat = [&b"GP\x06\0\0"[..], &[0; 64]].concat();
        let moov = atom(b"moov", &atom(b"udta", user_data));
        [ftyp(b"crx "), moov, atom(b"mdat", &mdat)].concat()
    };
    check(&[(
        "found.cr3",
        file(&gpmf),
        "\"QuickTime:DeviceName\": \"Hero\"",
    )]);
    let dir = Scratch::new();
    let cause = unsupported_cause(&dir.write("scanned.cr3", &file(b"")));
    assert!(cause.contains("GoPro data in the media data"), "{cause}");
}

// Text scaled as a number and tables of timed metadata make Perl warn on
// stderr; before an EXIF segment, the byte order is the last file's.
#[test]
fn what_perl_warns_about_is_unsupported() {
    let dir = Scratch::new();
    let scale = record(b"SCAL", b's', 2, 1, &[0, 10]);
    let gps = record(b"GPS5", b'l', 4, 5, &[0; 20]);
    let early = [&b"GoPro\0"[..], &text(b"DVNM", b"Hero")].concat();
    // (a single zero would be false, so nothing would be scaled)
    let zero = record(b"SCAL", b's', 2, 2, &[0, 0, 0, 1]);
    let number = record(b"PIMX", b'S', 2, 1, &[0, 5]);
    for (name, data, expected) in [
        (
            "text",
            jpeg(b"MM", &[scale.clone(), text(b"PTEV", b"HIGH")]),
            "isn't a number",
        ),
        (
            "scale",
            jpeg(b"MM", &[text(b"SCAL", b"x"), number.clone()]),
            "isn't a number",
        ),
        ("gps", jpeg(b"MM", &[gps]), "ProcessString"),
        ("early", jpeg_with(&[(0xe6, early)]), "byte order"),
    ] {
        let file = dir.write(&format!("{name}.jpg"), &data);
        let cause = unsupported_cause(&file);
        assert!(cause.contains(expected), "{name}: {cause}");
    }
    let file = dir.write("zero.jpg", &jpeg(b"MM", &[zero, number]));
    let file = file.to_str().expect("path").as_bytes();
    let answer = crate::json::exiftool_main(&[b"-j", b"-struct", b"-G", b"-all", file]);
    assert!(
        matches!(&answer, Err(crate::perl::PerlError::Die(m)) if m.contains("division by zero")),
        "{answer:?}"
    );
}
