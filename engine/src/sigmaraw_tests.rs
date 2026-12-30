//! SigmaRaw.pm ports against vendored ExifTool: whole X3F files with what
//! corpus files don't hold, and ExifTool's own, read by both and compared.

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::replay::tests::repo;
use crate::sony_tests::{jpeg_from, u32s};

/// An X3F header of version `major`.`minor`, up to its Rotation.
fn header(major: u32, minor: u32) -> Vec<u8> {
    let words = u32s(&[0, 2640, 1760, 90]);
    let version = (major << 16 | minor).to_le_bytes();
    [b"FOVb", &version[..], b"0123456789abcdef", &words].concat()
}

/// The 160 bytes after the header of versions 2.1 to 2.3.
fn extended(values: &[(u8, f32)]) -> Vec<u8> {
    let mut out: Vec<u8> = values.iter().map(|(tag, _)| *tag).collect();
    out.resize(32, 0);
    out.extend(values.iter().flat_map(|(_, value)| value.to_le_bytes()));
    out.resize(160, 0);
    out
}

fn padded(text: &str) -> Vec<u8> {
    let mut out = text.as_bytes().to_vec();
    out.resize(32, 0);
    out
}

/// The whole header of a version 2.2 file.
fn header_22() -> Vec<u8> {
    [header(2, 2), padded("Sunlight"), extended(&[(2, -1.25)])].concat()
}

/// `head`, then these sections, their directory and the pointer to it.
fn with_sections(head: Vec<u8>, sections: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut file = head;
    let mut dir = [b"SECd", &u32s(&[0x20000, sections.len() as u32])[..]].concat();
    for (tag, data) in sections {
        dir.extend(u32s(&[file.len() as u32, data.len() as u32]));
        dir.extend(*tag);
        file.extend(data);
    }
    let start = file.len() as u32;
    file.extend(dir);
    file.extend(start.to_le_bytes());
    file
}

fn x3f(sections: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    with_sections(header_22(), sections)
}

/// A PROP section with these names and values.
fn properties(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut chars: Vec<u16> = Vec::new();
    let mut at = Vec::new();
    for (name, value) in entries {
        for text in [name, value] {
            at.push(chars.len() as u32);
            chars.extend(text.encode_utf16());
            chars.push(0);
        }
    }
    let words = [0x20000, entries.len() as u32, 0, 0, chars.len() as u32];
    let chars: Vec<u8> = chars.iter().flat_map(|c| c.to_le_bytes()).collect();
    [b"SECp", &u32s(&words)[..], &u32s(&at), &chars].concat()
}

/// An image section of this type and format.
fn image(type_: u32, format: u32, data: &[u8]) -> Vec<u8> {
    let words = u32s(&[0x20000, type_, format, 640, 480, 0]);
    [b"SECi", &words[..], data].concat()
}

/// Read each (name, X3F file, expected text) in one session with its
/// ImageDataHash, and require the text in ExifTool's output for that file;
/// then read them all again in the reverse order without it.
fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let command = |options: &str, (name, data, _): &(&str, Vec<u8>, &str)| -> Vec<String> {
        let file = dir.write(&format!("{}.x3f", name.replace(' ', "_")), data);
        let args = options.split(' ').map(String::from);
        args.chain([file.to_str().expect("path").into()]).collect()
    };
    let hash = "-j -struct -G -all -api requesttags=imagedatahash";
    let mut commands: Vec<_> = cases.iter().map(|case| command(hash, case)).collect();
    let rest = cases.iter().rev();
    commands.extend(rest.map(|case| command("-j -struct -G -fast -all", case)));
    let out = check_commands(&commands);
    for ((name, _, expected), out) in cases.iter().zip(out.split("}]\n")) {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// Each layout of the header, the extended header's tags, and files that end
// inside of the header.
#[test]
fn headers_match_perl() {
    let all: Vec<(u8, f32)> = (0..=11)
        .chain([255])
        .map(|t| (t, 0.35 - 0.1 * f32::from(t)))
        .collect();
    let file = |head: &[&[u8]]| with_sections(head.concat(), &[]);
    let mut marked = header_22();
    marked[24..28].copy_from_slice(&0x8000_0005u32.to_le_bytes());
    let mut v4 = header(4, 1);
    v4.resize(0x300, 7);
    let mut v5 = header(5, 1);
    v5.resize(0x300, 0);
    let mut cut_4 = header(4, 0);
    cut_4.resize(0x2ff, 0);
    let white = padded("Auto");
    check(&[
        (
            "2 1",
            file(&[&header(2, 1), &white, &extended(&all)]),
            "\"SigmaRaw:FileVersion\": 2.1",
        ),
        (
            "2 3",
            file(&[&header(2, 3), &white, &padded("Portrait"), &extended(&all)]),
            "\"SigmaRaw:SceneCaptureType\": \"Portrait\"",
        ),
        (
            "2 3 no extended tags",
            file(&[&header(2, 3), &white, &white, &extended(&[])]),
            "\"SigmaRaw:SceneCaptureType\": \"Auto\"",
        ),
        (
            "2 10",
            file(&[&header(2, 10), &white, &extended(&all)]),
            "\"SigmaRaw:FileVersion\": 2.10",
        ),
        (
            "3 0",
            file(&[&header(3, 0), &white, &white, &extended(&all)]),
            "\"SigmaRaw:X3FillLight\": ",
        ),
        (
            "marks",
            with_sections(marked, &[]),
            "\"SigmaRaw:MarkBits\": \"[0], [2], [31]\"",
        ),
        (
            "4 1",
            with_sections(v4, &[]),
            "\"SigmaRaw:FileVersion\": 4.1",
        ),
        (
            "5 1",
            with_sections(v5, &[]),
            "[minor] Untested X3F version (5.1)",
        ),
        (
            "cut",
            header_22()[..231].to_vec(),
            "Error reading X3F header",
        ),
        ("cut 4", cut_4, "Error reading X3F header"),
        (
            "only the first part",
            header(2, 2),
            "Error reading X3F header",
        ),
    ]);
}

// SigmaRaw::Properties: each conversion, on the values it knows and on others.
#[test]
fn properties_match_perl() {
    let one = |entries: &[(&str, &str)]| x3f(&[(b"PROP", properties(entries))]);
    let value = |name: &str, value: &str| format!("\"SigmaRaw:{name}\": {value}");
    let cases = [
        ("AEMODE", "C", "MeteringMode", "\"Center-weighted average\""),
        ("AEMODE", "9", "MeteringMode", "\"Unknown (9)\""),
        ("AFAREA", "CENTER_V", "AFArea", "\"CENTER_V\""),
        ("APERTURE", "8.44", "FNumber", "8.4"),
        ("DRIVE", "2S", "DriveMode", "\"2 s Timer\""),
        ("EXPCOMP", "-0.333333", "ExposureCompensation", "\"-1/3\""),
        ("EXPNET", "0.5", "NetExposureCompensation", "\"+1/2\""),
        ("EXPTIME", "24390", "IntegrationTime", "\"1/41\""),
        ("EXPTIME", "2500000", "IntegrationTime", "2.5"),
        ("FLASH", "RED-EYE", "FlashMode", "\"Red-eye\""),
        ("FLENGTH", "30", "FocalLength", "\"30.0 mm\""),
        (
            "FLEQ35MM",
            "51.04",
            "FocalLengthIn35mmFormat",
            "\"51.0 mm\"",
        ),
        ("FOCUS", "NO LOCK", "Focus", "\"Auto-focus Didn't Lock\""),
        ("IMAGERTEMP", "20", "SensorTemperature", "\"20 C\""),
        ("LENSMODEL", "1006", "LensType", "\""),
        ("LENSMODEL", "FFFE", "LensType", "\"Unknown (0xfffe)\""),
        ("LENSMODEL", "a lens", "LensType", "\"Unknown (a lens)\""),
        ("PMODE", "S", "ExposureProgram", "\"Shutter Priority\""),
        ("RESOLUTION", "MED", "Quality", "\"Medium\""),
        ("SHUTTER", "0.00926", "ExposureTime", "\"1/108\""),
        (
            "TIME",
            "978309395",
            "DateTimeOriginal",
            "\"2001:01:01 00:36:35\"",
        ),
        ("TIME", "0", "DateTimeOriginal", "\"0000:00:00 00:00:00\""),
        (
            "CAMMODEL",
            "caf\u{e9} \u{1f4f7}",
            "Model",
            "\"caf\u{e9} \u{1f4f7}\"",
        ),
        ("CAMNAME", "", "CameraName", "\"\""),
    ];
    let files: Vec<(String, Vec<u8>, String)> = cases
        .iter()
        .enumerate()
        .map(|(i, (tag, text, name, expected))| {
            let file = one(&[(tag, text)]);
            (format!("{i} {name}"), file, value(name, expected))
        })
        .collect();
    let files: Vec<(&str, Vec<u8>, &str)> = files
        .iter()
        .map(|(name, file, expected)| (&name[..], file.clone(), &expected[..]))
        .collect();
    check(&files);
    check(&[
        (
            "repeated and unknown",
            one(&[("ISO", "100"), ("XYZ", "1"), ("", "2"), ("ISO", "200")]),
            "\"SigmaRaw:ISO\": 100",
        ),
        (
            "two sections",
            x3f(&[
                (b"PROP", properties(&[("ISO", "100")])),
                (b"PROP", properties(&[("ISO", "200"), ("SENSORID", "x")])),
            ]),
            "\"SigmaRaw:SensorID\": \"x\"",
        ),
        ("none", one(&[]), "\"SigmaRaw:FileVersion\": 2.2"),
    ]);
}

// PROP sections that ProcessX3FProperties rejects or reads in part.
#[test]
fn bad_properties_match_perl() {
    let good = properties(&[("ISO", "100"), ("SENSORID", "x")]);
    let edit = |at: usize, word: u32| {
        let mut data = good.clone();
        data[at..at + 4].copy_from_slice(&word.to_le_bytes());
        x3f(&[(b"PROP", data)])
    };
    let chars = (good.len() - 40) as u32 / 2;
    let unended = &good[..good.len() - 2];
    check(&[
        ("signature", edit(0, 0), "Bad properties header"),
        (
            "short",
            x3f(&[(b"PROP", good[..23].to_vec())]),
            "Bad properties header",
        ),
        ("empty", x3f(&[(b"PROP", vec![])]), "Bad properties header"),
        (
            "many entries",
            edit(8, u32::MAX),
            "Truncated Property directory",
        ),
        (
            "many characters",
            edit(20, u32::MAX),
            "Truncated Property directory",
        ),
        // (the length counts characters, but is checked as bytes)
        (
            "more characters",
            edit(20, 2 * chars),
            "\"SigmaRaw:SensorID\": \"x\"",
        ),
        (
            "fewer characters",
            edit(20, chars - 2),
            "Bad Property pointer",
        ),
        ("format", edit(12, 3), "Unsupported character format 3"),
        ("name past the end", edit(24, chars), "Bad Property pointer"),
        (
            "value past the end",
            edit(36, u32::MAX),
            "Bad Property pointer",
        ),
        (
            "last character",
            edit(28, chars - 1),
            "\"SigmaRaw:ISO\": \"\"",
        ),
        (
            "unended value",
            x3f(&[(b"PROP", unended.to_vec())]),
            "\"SigmaRaw:SensorID\": \"x\"",
        ),
        (
            "odd length",
            x3f(&[(b"PROP", [unended, b"y"].concat())]),
            "\"SigmaRaw:SensorID\": \"x\"",
        ),
    ]);
}

// Each kind of image, and sections that aren't read.
#[test]
fn images_match_perl() {
    let exif = jpeg_from("SIGMA", "SIGMA SD14", &[], |_| Vec::new());
    let jpeg = [&exif[..2], b"\xff\xda\0\x02\xff\xd9"].concat();
    let raw: Vec<u8> = (0..70_000u32).map(|i| i as u8).collect();
    let made = |tag: &[u8; 4], type_, format, data: &[u8]| {
        let sections = [
            (tag, image(type_, format, data)),
            (b"PROP", properties(&[("CAMMODEL", "after")])),
        ];
        x3f(&sections)
    };
    // (the first section's entry: its offset, length and tag)
    let entry = |file: &[u8]| file.len() - 4 - 24;
    let edit = |file: &[u8], at: usize, word: u32| {
        let mut file = file.to_vec();
        file[at..at + 4].copy_from_slice(&word.to_le_bytes());
        file
    };
    let raw_file = made(b"IMAG", 1, 5, &raw);
    let at = entry(&raw_file);
    let shorter = edit(&raw_file, at + 4, 20);
    let longer = edit(&raw_file, at + 4, u32::MAX);
    let preview = made(b"IMAG", 2, 18, &jpeg);
    let at = entry(&preview);
    let hash = "\"File:ImageDataHash\": \"";
    let binary = |name: &str, n: usize| format!("\"SigmaRaw:{name}\": \"(Binary data {n} bytes");
    let preview_text = binary("PreviewImage", jpeg.len());
    let raw_text = binary("JpgFromRaw", exif.len());
    let exif_text = binary("PreviewImage", exif.len());
    check(&[
        ("preview", preview.clone(), &preview_text),
        (
            "preview in IMA2",
            made(b"IMA2", 2, 18, &jpeg),
            &preview_text,
        ),
        ("JpgFromRaw", made(b"IMA2", 2, 18, &exif), &raw_text),
        ("IMAG with EXIF", made(b"IMAG", 2, 18, &exif), &exif_text),
        ("raw", raw_file, hash),
        ("raw in IMA2", made(b"IMA2", 3, 30, &raw), hash),
        (
            "bitmap preview",
            made(b"IMAG", 2, 3, &raw),
            "\"SigmaRaw:Model\": \"after\"",
        ),
        (
            "two raw images",
            x3f(&[
                (b"IMAG", image(1, 5, b"ab")),
                (b"IMA2", image(3, 30, b"cd")),
            ]),
            hash,
        ),
        ("short raw", shorter, "Error reading SigmaRaw IMAG data"),
        ("long raw", longer, "Error reading SigmaRaw IMAG data"),
        (
            "empty raw",
            made(b"IMAG", 1, 5, &[]),
            "\"SigmaRaw:Model\": \"after\"",
        ),
        (
            "empty preview",
            made(b"IMAG", 2, 18, &[]),
            "\"SigmaRaw:PreviewImage\": \"",
        ),
        (
            "preview without its header",
            edit(&preview, at + 4, 27),
            "Error reading PreviewImage data",
        ),
        (
            "long preview",
            edit(&preview, at + 4, u32::MAX),
            "Error reading PreviewImage data",
        ),
        (
            "preview past the end",
            edit(&preview, at, u32::MAX),
            "Error reading PreviewImage header",
        ),
        (
            "other sections",
            x3f(&[
                (b"CAMF", raw.clone()),
                (b"\0\0\0\0", vec![]),
                (b"PROP", properties(&[("ISO", "50")])),
            ]),
            "\"SigmaRaw:ISO\": 50",
        ),
        (
            "JPEG without a table",
            made(b"IMA2", 2, 18, &exif[..4]),
            "Binary data 4 bytes",
        ),
    ]);
}

// Directories that aren't where the file says, or that it ends inside of.
#[test]
fn bad_directories_match_perl() {
    let good = x3f(&[(b"PROP", properties(&[("ISO", "50")]))]);
    let end = good.len();
    let edit = |at: usize, word: u32| {
        let mut file = good.clone();
        file[at..at + 4].copy_from_slice(&word.to_le_bytes());
        file
    };
    let dir = end - 4 - 24;
    check(&[
        ("good", good.clone(), "\"SigmaRaw:ISO\": 50"),
        ("no pointer", header_22(), "\"ExifTool:Warning\": \""),
        (
            "past the end",
            edit(end - 4, u32::MAX),
            "Truncated X3F image",
        ),
        (
            "at the end",
            edit(end - 4, end as u32 - 11),
            "Truncated X3F image",
        ),
        ("signature", edit(dir, 0), "Bad section header"),
        (
            "no entries",
            edit(dir + 8, 0),
            "\"SigmaRaw:FileVersion\": 2.2",
        ),
        (
            "too many entries",
            edit(dir + 8, 9),
            "Truncated X3F directory",
        ),
        // (one more than Perl reads at once)
        (
            "many entries",
            edit(dir + 8, 0x1000_0000),
            "Truncated X3F directory",
        ),
        // (the directory pointer and what follows it aren't an entry)
        (
            "section too long",
            edit(dir + 16, 999),
            "Error reading Properties data",
        ),
        (
            "section past the end",
            edit(dir + 12, u32::MAX),
            "Error reading Properties data",
        ),
    ]);
}

// ExifTool's own files, and one after the other.
#[test]
fn own_files_match_perl() {
    let images = repo().join("third-party/exiftool/t/images");
    let read = |name: &str| std::fs::read(images.join(name)).expect("a file of t/images");
    let (sd10, dp2) = (read("Sigma.x3f"), read("SigmaDP2.x3f"));
    check(&[
        (
            "SD10",
            sd10.clone(),
            "\"SigmaRaw:LensType\": \"Sigma Lens (0x145)\"",
        ),
        (
            "DP2",
            dp2,
            "\"SigmaRaw:JpgFromRaw\": \"(Binary data 2676 bytes",
        ),
        ("SD10 again", sd10, "\"SigmaRaw:Model\": \"SIGMA SD10\""),
    ]);
}

// Where Perl warns on stderr: a header length it hasn't set, and property
// names that are ExifTool's own keys of a table. And a directory that Perl
// may need more memory for than there is.
#[test]
fn other_x3f_files_are_unsupported() {
    let dir = Scratch::new();
    let old = [header(2, 0), header_22()].concat();
    let special = x3f(&[(b"PROP", properties(&[("GROUPS", "1")]))]);
    let mut huge = x3f(&[]);
    let at = huge.len() - 8;
    huge[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    for (name, file, cause) in [
        ("old", old, "X3F version 2.0"),
        ("special", special, "internal ExifTool variable"),
        ("huge", huge, "X3F directory over 4 GB"),
    ] {
        let why = unsupported_cause(&dir.write(&format!("{name}.x3f"), &file));
        assert!(why.contains(cause), "{name}: {why}");
    }
}
