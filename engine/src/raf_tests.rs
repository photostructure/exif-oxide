//! FujiFilm.pm's RAF subs against vendored ExifTool: whole RAF files with what
//! corpus files don't hold, read by both and compared.

use crate::exif_tests::tiff_with;
use crate::icc_profile_tests::{check_commands, Scratch};
use crate::perl::PerlError;
use crate::sony_tests::jpeg_from;

/// A RAF directory with these tags.
fn raf_dir(entries: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut dir = u32::try_from(entries.len()).unwrap().to_be_bytes().to_vec();
    for (tag, value) in entries {
        dir.extend(tag.to_be_bytes());
        dir.extend(u16::try_from(value.len()).unwrap().to_be_bytes());
        dir.extend(value);
    }
    dir
}

/// A RAF file: its header, an embedded JPEG from this model (none for ""),
/// and `parts`, each with the header offset that points to it.
fn raf(model: &str, parts: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut file = b"FUJIFILMCCD-RAW 0201FA392001TestRAF".to_vec();
    file.resize(0x3c, 0);
    file.extend(b"0100");
    file.resize(0x94, 0);
    let add = |file: &mut Vec<u8>, at: usize, part: &[u8]| {
        let (start, len) = (file.len() as u32, part.len() as u32);
        file[at..at + 4].copy_from_slice(&start.to_be_bytes());
        file[at + 4..at + 8].copy_from_slice(&len.to_be_bytes());
        file.extend(part);
    };
    if !model.is_empty() {
        let jpeg = jpeg_from("FUJIFILM", model, &[], |_| Vec::new());
        add(&mut file, 0x54, &jpeg);
    }
    for (at, part) in parts {
        add(&mut file, *at, part);
    }
    file
}

fn be16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn le32s(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Read each (name, RAF file, expected text) in one session with its
/// ImageDataHash, and require the text in ExifTool's output for that file.
fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let commands: Vec<Vec<String>> = cases
        .iter()
        .map(|(name, data, _)| {
            let file = dir.write(&format!("{}.raf", name.replace(' ', "_")), data);
            let args = "-j -struct -G -all -api requesttags=imagedatahash".split(' ');
            args.chain([file.to_str().expect("path")])
                .map(String::from)
                .collect()
        })
        .collect();
    let out = check_commands(&commands);
    for ((name, _, expected), out) in cases.iter().zip(out.split("}]\n")) {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// FujiFilm::RAF's sizes in both layouts and on the S2 Pro, its layouts and
// numbers, two RAF directories, and values of an unusual length.
#[test]
fn raf_directories_match_perl() {
    let sizes = vec![
        (0x100, be16s(&[3000, 4000])),
        (0x115, be16s(&[2, 3])),
        (0x121, be16s(&[1501, 2001])),
    ];
    let layout = |v: u8| {
        let mut all = vec![(0x130, vec![v, 0, 0, 0])];
        all.extend(sizes.clone());
        all
    };
    let xtrans = vec![(0x131, (0..36u8).map(|i| i % 4).collect::<Vec<u8>>())];
    let one = |tag, value: Vec<u8>| raf("X100", &[(0x5c, raf_dir(&[(tag, value)]))]);
    let rational = |n: i16, d: i16| [n.to_be_bytes(), d.to_be_bytes()].concat();
    check(&[
        (
            "plain layout",
            raf("X100", &[(0x5c, raf_dir(&layout(0)))]),
            "\"RAF:RawImageSize\": \"2001x1501\"",
        ),
        (
            "rotated layout",
            raf("X100", &[(0x5c, raf_dir(&layout(0x80)))]),
            "\"RAF:RawImageSize\": \"1000.5x3002\"",
        ),
        (
            "S2 Pro",
            raf("FinePixS2Pro", &[(0x5c, raf_dir(&sizes))]),
            "\"RAF:RawImageSize\": \"3002x1000.5\"",
        ),
        (
            "no JPEG",
            raf("", &[(0x5c, raf_dir(&sizes)), (0x78, raf_dir(&layout(0)))]),
            "\"RAF:RawImageAspectRatio\": \"3:2\"",
        ),
        (
            "X-Trans",
            raf("X100", &[(0x5c, raf_dir(&xtrans))]),
            "\"RAF:XTransLayout\": \"RGB3RG B3RGB3 ",
        ),
        (
            "exposure",
            one(0x9200, rational(1, 2)),
            "\"RAF:RelativeExposure\": -1.0",
        ),
        ("no exposure", one(0x9200, rational(0, 1)), "\"RAF:"),
        (
            "bias",
            one(0x9650, rational(-2, 3)),
            "\"RAF:RawExposureBias\": -0.7",
        ),
        (
            "short value",
            one(0x110, vec![0]),
            "\"File:FileType\": \"RAF\"",
        ),
        (
            "empty value",
            one(0x110, vec![]),
            "Possibly corrupt RAF information",
        ),
        (
            "unknown tag",
            one(0x4321, vec![1, 2, 3, 4]),
            "\"File:FileType\": \"RAF\"",
        ),
    ]);
}

// FujiFilm::RAFData: the sizes, and the shifted tables of values too large.
#[test]
fn raf_data_matches_perl() {
    let data = |layout: u8, values: &[u32]| {
        let entries = [(0x130, vec![layout, 0, 0, 0]), (0xc000, le32s(values))];
        raf("X100", &[(0x5c, raf_dir(&entries))])
    };
    check(&[
        (
            "width first",
            data(0, &[4000, 3000, 7, 8]),
            "\"MakerNotes:RawImageHeight\": 3000",
        ),
        (
            "width second",
            data(0, &[10_000, 4000, 3000, 8]),
            "\"MakerNotes:RawImageWidth\": 4000",
        ),
        (
            "width third",
            data(0, &[10_000, 10_000, 4000, 3000]),
            "\"MakerNotes:RawImageWidth\": 4000",
        ),
        (
            "rotated",
            data(0x80, &[4001, 3000, 7, 8]),
            "\"MakerNotes:RawImageWidth\": 2000.5",
        ),
    ]);
}

// The FujiIFD directories, one that isn't a TIFF, and files that end early.
#[test]
fn other_parts_match_perl() {
    let ifd = tiff_with(
        "II",
        &[],
        &[(0xf000, &[(0xf001, 4, 1, &[0xa0, 0x0f, 0, 0])])],
    );
    // (StripOffsets 4 and StripByteCounts 6, from the start of the TIFF)
    let strips = |more: &[u8]| {
        let entries: [(u16, u16, u32, &[u8]); 2] =
            [(0xf007, 4, 1, &[4, 0, 0, 0]), (0xf008, 4, 1, &[6, 0, 0, 0])];
        [&tiff_with("II", &entries, &[]), more].concat()
    };
    // (longer than the 65536 bytes ImageDataHash reads at once)
    let mut cut = raf("X100", &[(0x64, b"raw image data".to_vec())]);
    cut[0x68..0x6c].copy_from_slice(&65537u32.to_be_bytes());
    // (256 entries, one more than a directory may have)
    let bad_dir = raf("X100", &[(0x5c, vec![0, 0, 1, 0])]);
    check(&[
        (
            "two IFDs",
            raf("X100", &[(0x64, ifd.clone()), (0x80, ifd)]),
            "\"RAF:RawImageFullWidth\": 4000",
        ),
        (
            "not a TIFF",
            raf("X100", &[(0x64, b"raw image data".to_vec())]),
            "\"File:FileType\": \"RAF\"",
        ),
        ("cut image data", cut, "Error reading raw data"),
        (
            "image data of a TIFF",
            raf("X100", &[(0x64, strips(&[])), (0x80, strips(&[0; 4]))]),
            "\"File:ImageDataHash\": ",
        ),
        ("bad directory", bad_dir, "Possibly corrupt RAF information"),
        (
            "bad JPEG",
            {
                let mut file = raf("X100", &[]);
                let start = 0x94;
                file[start] = 0;
                file
            },
            "\"File:FileType\": \"RAF\"",
        ),
    ]);
}

// An M-RAW header, and a directory that the file ends inside of.
#[test]
fn other_raf_files_are_unsupported() {
    let dir = Scratch::new();
    let mut cut = raf("X100", &[(0x5c, raf_dir(&[(0x110, vec![0; 4])]))]);
    cut.truncate(cut.len() - 1);
    for (name, file, cause) in [
        ("mraw", raf("X100", &[(0x48, vec![0; 16])]), "M-RAW"),
        ("cut", cut, "cut short"),
    ] {
        let file = dir.write(&format!("{name}.raf"), &file);
        let file = file.to_str().unwrap().as_bytes();
        let answer = crate::json::exiftool_main(&[b"-j", b"-struct", b"-G", b"-all", file]);
        assert!(
            matches!(&answer, Err(PerlError::Unsupported(why)) if why.contains(cause)),
            "{name}"
        );
    }
}
