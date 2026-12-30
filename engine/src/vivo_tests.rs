//! ProcessVivo and ProcessJPEG's scan for HiddenData against vendored
//! ExifTool: whole files with the trailer in ExifTool.jpg, and with ones made
//! here.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::quicktime_tests::{literal, photostructure};
use crate::request_tests::{command, unsupported, vendored};
use crate::sony_tests::{check_files, jpeg_from};

const FOOTER: &[u8] = b"\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1";
const IMAGE: &[u8] = b"streamdata\xff\xd8\xff\xdbimage\xff\xd9streaminfo";
const JSON: &[u8] = b"vivo{\"mode\":\"night\",\"list\":[1,{\"a\":2}]}\0";

const CANON: &str = "\"EXIF:Make\": \"Canon\"";
const BOTH: &str = "\"Trailer:HDRImage\": \"(Binary data 11 bytes";
const INFO: &str = "\"Trailer:JSONInfo\": \"{\\\"mode\\\":\\\"night\\\"";

/// PhotoMechanic and AFCP trailers. The AFCP one has no entries, and says
/// that it starts at byte 1, so it is searched for as Vivo's is.
const EDITS: &[u8] = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl";
const AFCP: &[u8] = b"AXS!\0\x01\0\0\0\0\0\0AXS!\0\0\0\x01\0\0\0\0";
const COLOR: &str = "\"PhotoMechanic:ColorClass\"";
const ADJUSTED: &str = "Adjusted AFCP offsets";

/// A JPEG with this after its end.
fn jpeg(after: &[&[u8]]) -> Vec<u8> {
    [jpeg_with(&[]), after.concat()].concat()
}

/// The Vivo trailer of ExifTool.jpg, which is last in that file.
fn sample() -> Vec<u8> {
    let file = std::fs::read(vendored("ExifTool.jpg")).expect("ExifTool.jpg");
    let start = file.windows(6).rposition(|w| w == b"vivo{\"");
    file[start.expect("a Vivo trailer")..].to_vec()
}

// ExifTool's own trailer after other images, with both commands. (The city of
// ExifTool.tif is looked up by PhotoStructure's.)
#[test]
fn sample_trailer_reads_like_perl() {
    let trailer = sample();
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (n, name) in ["Canon.jpg", "Nikon.jpg", "Sony.jpg", "AFCP.jpg"]
        .iter()
        .enumerate()
    {
        let image = std::fs::read(vendored(name)).expect("a sample");
        let file = dir.write(name, &[&image[..], &trailer].concat());
        let out = check_commands(&[literal(&file)]);
        assert!(out.contains("\"Trailer:JSONInfo\""), "{n}: {out}");
        commands.extend([literal(&file), photostructure(&file)]);
    }
    check_commands(&commands);
    commands.reverse();
    check_commands(&commands);
}

// The image and the JSON: each alone, both, in the other order, repeated,
// empty, and without the bytes that end them.
#[test]
fn records_match_perl() {
    let image = |data: &[u8], end: &[u8]| [b"streamdata", data, end].concat();
    let trailer = |parts: &[&[u8]]| jpeg(&[&parts.concat(), FOOTER]);
    let count = image(b"\xff\xd8\xff\xdbimage\xff\xd9", b"streamcount\0\0\0\x01");
    let small = image(b"\xff\xd8\xff\xd9", b"streaminfo");
    let two = image(b"\xff\xd8\xffa\xff\xd9b\xff\xd9", b"streaminfo");
    let first = image(b"\xff\xd8\xffa\xff\xd9", b"streaminfob\xff\xd9streaminfo");
    let png = image(b"\x89PNG\xff\xd9", b"streaminfo");
    check_files(&[
        ("both", trailer(&[IMAGE, JSON]), BOTH),
        ("both JSON", trailer(&[IMAGE, JSON]), INFO),
        ("image", trailer(&[IMAGE]), BOTH),
        ("JSON", trailer(&[JSON]), INFO),
        // (the start is at the JSON, so the image isn't)
        ("JSON first", trailer(&[JSON, IMAGE]), INFO),
        ("two images", trailer(&[IMAGE, IMAGE, JSON]), BOTH),
        ("two JSON", trailer(&[JSON, b"vivo{\"b\":2}\0"]), INFO),
        ("streamcount", trailer(&[&count, JSON]), BOTH),
        ("small", trailer(&[&small]), "(Binary data 4 bytes"),
        ("two ends", trailer(&[&two]), "(Binary data 9 bytes"),
        ("two infos", trailer(&[&first]), "(Binary data 6 bytes"),
        ("not a JPEG", trailer(&[&png, JSON]), INFO),
        ("no image", trailer(&[b"streamdatastreaminfo", JSON]), INFO),
        ("only a start", trailer(&[b"streamdata"]), CANON),
        (
            "image without an end",
            trailer(&[b"streamdata\xff\xd8\xff\xdbimage", JSON]),
            INFO,
        ),
        // (the search for JSON goes on after the image's end)
        (
            "JSON in the image",
            trailer(&[&image(
                b"\xff\xd8\xffvivo{\"a\":1}\0\xff\xd9",
                b"streaminfo",
            )]),
            "(Binary data 17 bytes",
        ),
        ("empty JSON", trailer(&[b"vivo{\"}\0"]), "\"{\\\"}\""),
        ("empty object", trailer(&[b"vivo{}\0"]), CANON),
        ("JSON without a NUL", trailer(&[b"vivo{\"a\":1}"]), CANON),
        (
            "JSON cut",
            trailer(&[b"vivo{\"a\":{\"b\":1}, \0 \n\t\xe9\x01}\0"]),
            "Trailer:JSONInfo",
        ),
        ("nothing", trailer(&[b""]), CANON),
        ("neither", trailer(&[b"some data"]), CANON),
    ]);
}

// Where the trailer is: after padding, before other bytes; and what isn't one.
#[test]
fn places_match_perl() {
    let vivo = [IMAGE, JSON, FOOTER].concat();
    let mut bad = vivo.clone();
    *bad.last_mut().unwrap() = 0xb2;
    let mut early = vivo.clone();
    let at = early.len() - FOOTER.len();
    early[at] = 0;
    check_files(&[
        ("zeros before", jpeg(&[&[0; 100], &vivo]), BOTH),
        ("0xff before", jpeg(&[&[0xff; 100], &vivo]), BOTH),
        ("text before", jpeg(&[b"some text vivo{ ", &vivo]), BOTH),
        ("newline after", jpeg(&[&vivo, b"\n"]), BOTH),
        ("two newlines after", jpeg(&[&vivo, b"\n\n"]), CANON),
        ("zero after", jpeg(&[&vivo, b"\0"]), CANON),
        ("bad footer", jpeg(&[&bad]), CANON),
        ("bad footer start", jpeg(&[&early]), CANON),
        ("cut", jpeg(&[&vivo[..vivo.len() - 1]]), CANON),
        ("only a footer", jpeg(&[FOOTER]), CANON),
        ("no start", jpeg(&[b"stream", FOOTER]), CANON),
    ]);
    // A trailer that isn't smaller than 10 MB is refused.
    let whole = |len: usize| jpeg(&[JSON, &vec![0; len - JSON.len() - FOOTER.len()], FOOTER]);
    check_files(&[
        ("long", whole(9_999_999), INFO),
        ("too long", whole(10_000_000), CANON),
    ]);
}

// With other trailers, in both orders. The scan for this one starts at the
// end of the image, so it finds the start of the first of two.
#[test]
fn several_trailers_match_perl() {
    let vivo = [IMAGE, JSON, FOOTER].concat();
    let other = [b"vivo{\"other\":true}\0", FOOTER].concat();
    check_files(&[
        ("PhotoMechanic, Vivo", jpeg(&[EDITS, &vivo]), COLOR),
        ("PhotoMechanic, Vivo 2", jpeg(&[EDITS, &vivo]), BOTH),
        ("Vivo, PhotoMechanic", jpeg(&[&vivo, EDITS]), COLOR),
        ("Vivo, PhotoMechanic 2", jpeg(&[&vivo, EDITS]), BOTH),
        ("AFCP, Vivo", jpeg(&[AFCP, &vivo]), ADJUSTED),
        ("AFCP, Vivo 2", jpeg(&[AFCP, &vivo]), BOTH),
        ("Vivo, AFCP", jpeg(&[&vivo, AFCP]), ADJUSTED),
        ("three", jpeg(&[EDITS, &vivo, EDITS]), BOTH),
        ("padding between", jpeg(&[&vivo, &[0; 9], EDITS]), CANON),
        ("two", jpeg(&[&other, &vivo]), "{\\\"other\\\":true}"),
        ("bad one first", jpeg(&[b"vivo", FOOTER, EDITS]), COLOR),
    ]);
}

// Trailers after TIFF and CRW data, where ProcessVivo has no TrailerStart, or
// isn't told to scan; and after a JPEG without an end.
#[test]
fn other_files_match_perl() {
    let vivo = [IMAGE, JSON, FOOTER].concat();
    let tiff = &jpeg_from("Acme", "A1", &[], |_| Vec::new())[12..];
    let crw = std::fs::read(vendored("CanonRaw.crw")).expect("CanonRaw.crw");
    let image = jpeg(&[]);
    let no_end = &image[..image.len() - 2];
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (name, data) in [("a.tif", tiff), ("b.crw", &crw), ("c.jpg", no_end)] {
        for (n, trailers) in [&[&vivo[..]][..], &[&vivo, EDITS], &[EDITS, &vivo]]
            .iter()
            .enumerate()
        {
            let file = dir.write(&format!("{n}{name}"), &[data, &trailers.concat()].concat());
            let out = check_session(std::slice::from_ref(&file), "-all");
            assert!(!out.contains("Trailer:HDRImage"), "{name} {n}: {out}");
            commands.extend([literal(&file), photostructure(&file)]);
        }
    }
    check_commands(&commands);
}

// HiddenData in the EXIF of a phone whose Make is exactly "vivo", unless a
// UserComment starts like it. PhotoStructure's command reads it too.
#[test]
fn hidden_data_matches_perl() {
    let hidden = b"filter: 1; mode: 2; \n\0";
    let with = |make: &str, tag: u16, data: &[u8]| {
        jpeg_from(make, "V1", &[(tag, 7, data.to_vec())], |_| Vec::new())
    };
    let note = |make: &str, data: &[u8]| {
        let data = data.to_vec();
        jpeg_from(make, "V1", &[], move |_| data.clone())
    };
    let value = "\"EXIF:HiddenData\": \"filter: 1; mode: 2; ";
    let make = "\"EXIF:Make\": \"";
    let comment = |data: &[u8]| [b"ASCII\0\0\0", data].concat();
    let cases = [
        ("maker note", note("vivo", hidden), value),
        ("unknown tag", with("vivo", 0xfe00, hidden), value),
        ("other make", with("Vivo", 0xfe00, hidden), make),
        ("longer make", with("vivo X", 0xfe00, hidden), make),
        ("comment", with("vivo", 0x9286, &comment(hidden)), make),
        (
            "other comment",
            with("vivo", 0x9286, &comment(b"a filter: 3; \n\0")),
            "\"EXIF:HiddenData\": \"filter: 3; ",
        ),
        (
            "without its end",
            with("vivo", 0xfe00, b"filter: 1; mode: 2;\n\0"),
            make,
        ),
        (
            "several lines",
            with("vivo", 0xfe00, b"filter: 1; \n\n2; \n\0filter: 4; \n\0"),
            "\"EXIF:HiddenData\": \"filter: 1; ",
        ),
        ("nothing", with("vivo", 0xfe00, b"none"), make),
        (
            "and a trailer",
            [&note("vivo", hidden)[..], JSON, FOOTER].concat(),
            INFO,
        ),
    ];
    check_files(&cases);
    let dir = Scratch::new();
    let files: Vec<PathBuf> = cases
        .iter()
        .enumerate()
        .map(|(n, (_, data, _))| dir.write(&format!("{n}.jpg"), data))
        .collect();
    let mut commands: Vec<_> = files.iter().map(|f| photostructure(f)).collect();
    let out = check_commands(&commands);
    assert!(out.contains(value), "{out}");
    commands.reverse();
    check_commands(&commands);
}

// The options that ask for the bytes themselves, and for a dump.
#[test]
fn options_match_perl() {
    let dir = Scratch::new();
    let file = dir.write("a.jpg", &jpeg(&[IMAGE, JSON, FOOTER]));
    let file = file.to_str().expect("path");
    for args in [
        "-j -G1 -all FILE",
        "-b -Trailer:HDRImage FILE",
        "-b -JSONInfo FILE",
        "-j -struct -G -fast -all FILE",
    ] {
        check_commands(&[command(args, file)]);
    }
    let cause = unsupported(&command("-v -j -all FILE", file));
    assert!(cause.contains("erbose") || cause.contains("-v"), "{cause}");
}
