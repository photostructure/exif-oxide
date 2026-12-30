//! CanonRaw.pm ports against vendored ExifTool: whole CRW files and CIFF
//! segments of JPEG files built here, and ExifTool's own, read by both and
//! compared.

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::png_tests::check_cases;
use crate::replay::tests::repo;
use crate::sony_tests::{check_files, u16s, u32s};

/// A CIFF directory entry: the tag with its location bits, and its value (8
/// bytes for one stored in the directory).
type Entry = (u16, Vec<u8>);

const IN_DIRECTORY: u16 = 0x4000;

/// A CIFF block: the values, the directory, and the directory's offset.
fn block(entries: &[Entry]) -> Vec<u8> {
    let mut values = Vec::new();
    let mut dir = u16::try_from(entries.len()).unwrap().to_le_bytes().to_vec();
    for (tag, value) in entries {
        dir.extend(tag.to_le_bytes());
        if tag & IN_DIRECTORY != 0 {
            dir.extend_from_slice(value);
        } else {
            dir.extend(u32s(&[value.len() as u32, values.len() as u32]));
            values.extend_from_slice(value);
        }
    }
    let offset = u32s(&[values.len() as u32]);
    [values, dir, offset].concat()
}

/// A CIFF file with `signature` whose main block is `block`.
fn ciff(signature: &[u8; 8], block: &[u8]) -> Vec<u8> {
    [
        b"II\x1a\0\0\0",
        &signature[..],
        &[2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        block,
    ]
    .concat()
}

pub(crate) fn crw(entries: &[Entry]) -> Vec<u8> {
    ciff(b"HEAPCCDR", &block(entries))
}

fn model(name: &str) -> Entry {
    (0x080a, [b"Canon\0", name.as_bytes(), b"\0"].concat())
}

/// A value of 8 bytes stored in the directory.
fn inside(tag: u16, value: &[u8]) -> Entry {
    let mut value = value.to_vec();
    value.resize(8, 0);
    (tag | IN_DIRECTORY, value)
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[test]
fn crw_values_match_perl() {
    let eos = |name: &str, entry: Entry| crw(&[model(name), entry]);
    let one = |entry: Entry| crw(&[entry]);
    let serial = u32s(&[0x0123_4567]);
    check_cases(
        "crw",
        &[
            (
                "make and model",
                one(model("Canon EOS D30")),
                "\"MakerNotes:Model\": \"Canon EOS D30\"",
            ),
            (
                "d30 serial number",
                eos("Canon EOS D30", inside(0x180b, &serial)),
                "\"MakerNotes:SerialNumber\": \"123-17767\"",
            ),
            (
                "serial number",
                eos("Canon EOS 10D", inside(0x180b, &serial)),
                "\"MakerNotes:SerialNumber\": \"0019088743\"",
            ),
            (
                "powershot number",
                eos("Canon PowerShot G2", inside(0x180b, &serial)),
                "\"MakerNotes:Model\": \"Canon PowerShot G2\"",
            ),
            (
                "file number",
                one(inside(0x1817, &u32s(&[1_234_567]))),
                "\"MakerNotes:FileNumber\": \"123-4567\"",
            ),
            (
                "short file number",
                one(inside(0x1817, &u32s(&[1234]))),
                "\"MakerNotes:FileNumber\": 1234",
            ),
            (
                "self timer",
                one(inside(0x1806, &u32s(&[2500]))),
                "\"MakerNotes:SelfTimerTime\": \"2.5 s\"",
            ),
            (
                "distance",
                one(inside(0x1807, &floats(&[1500.0]))),
                "\"MakerNotes:TargetDistanceSetting\": \"1500 mm\"",
            ),
            (
                "measured ev",
                one(inside(0x1814, &floats(&[7.5]))),
                "\"MakerNotes:MeasuredEV\": 12.5",
            ),
            (
                "color space",
                one(inside(0x10b4, &u16s(&[2]))),
                "\"MakerNotes:ColorSpace\": \"Adobe RGB\"",
            ),
            (
                "image type",
                one((0x0815, b"IMG:EOS 10D CRW\0".to_vec())),
                "\"MakerNotes:CanonImageType\": \"IMG:EOS 10D CRW\"",
            ),
            (
                "string in the directory",
                one(inside(0x0816, b"a.crw")),
                "\"MakerNotes:OriginalFileName\": \"a.crw\"",
            ),
            (
                "time",
                one((
                    0x180e,
                    u32s(&[1_000_000_000, (-28800i32) as u32, 0x8000_0000]),
                )),
                "\"MakerNotes:DateTimeOriginal\": \"2001:09:09 01:46:40\"",
            ),
            (
                "exposure",
                one((0x1818, floats(&[-1.0, 6.0, 4.0]))),
                "\"MakerNotes:ShutterSpeedValue\": \"1/64\"",
            ),
            (
                "no shutter speed",
                one((0x1818, floats(&[0.0, 100.0, 0.0]))),
                "\"MakerNotes:ShutterSpeedValue\": 0",
            ),
            (
                "image",
                one((
                    0x1810,
                    u32s(&[3072, 2048, 1.0f32.to_bits(), 270, 8, 24, 257]),
                )),
                "\"MakerNotes:Rotation\": 270",
            ),
            (
                "unknown tags",
                crw(&[
                    (0x0999, vec![1; 9]),
                    inside(0x1999, &[1]),
                    (0x2999, block(&[])),
                ]),
                "\"File:FileType\": \"CRW\"",
            ),
            (
                "no values",
                crw(&[(0x1028, vec![]), (0x100a, vec![]), (0x0810, vec![])]),
                "\"MakerNotes:OwnerName\": \"\"",
            ),
            (
                "several values",
                one((0x101c, u16s(&[100, 200, 400]))),
                "\"MakerNotes:BaseISO\": \"100 200 400\"",
            ),
        ],
    );
}

// Canon::Validate compares a block's first number with its size.
#[test]
fn crw_directories_match_perl() {
    let sized = |size: u16| u16s(&[&[size][..], &[7; 9]].concat());
    let functions = |name: &str, size| crw(&[model(name), (0x1033, sized(size))]);
    let invalid = "Invalid CustomFunctions";
    let description = |tag| (tag, block(&[(0x0805, b"text\0".to_vec())]));
    check_cases(
        "crw",
        &[
            (
                "10d",
                functions("Canon EOS 10D", 20),
                "\"File:FileType\": \"CRW\"",
            ),
            ("10d invalid", functions("Canon EOS 10D", 18), invalid),
            (
                "d30",
                functions("Canon EOS D30", 20),
                "\"File:FileType\": \"CRW\"",
            ),
            ("d30 invalid", functions("Canon EOS D30", 18), invalid),
            (
                "d60",
                functions("Canon EOS D60", 18),
                "\"File:FileType\": \"CRW\"",
            ),
            (
                "d60 with its size",
                functions("Canon EOS D60", 20),
                "\"File:FileType\"",
            ),
            ("d60 invalid", functions("Canon EOS D60", 10), invalid),
            (
                "other",
                functions("Canon EOS 300D", 20),
                "\"File:FileType\": \"CRW\"",
            ),
            (
                "white sample",
                crw(&[(0x1030, sized(20))]),
                "\"MakerNotes:WhiteSampleWidth\": 7",
            ),
            (
                "white sample in the directory",
                crw(&[inside(0x1030, &u16s(&[8, 1, 2, 3]))]),
                "\"MakerNotes:WhiteSampleHeight\": 2",
            ),
            (
                "description",
                crw(&[description(0x2804)]),
                "\"MakerNotes:CanonFileDescription\": \"text\"",
            ),
            (
                "comment",
                crw(&[description(0x2807)]),
                "\"MakerNotes:UserComment\": \"text\"",
            ),
            (
                "nested",
                crw(&[(0x300a, block(&[(0x300b, block(&[model("Canon EOS D30")]))]))]),
                "\"MakerNotes:Make\": \"Canon\"",
            ),
            (
                "unknown directory",
                crw(&[(0x3055, block(&[model("Canon EOS D30")]))]),
                "\"MakerNotes:Make\": \"Canon\"",
            ),
        ],
    );
}

/// The bytes of a directory entry for a value outside the directory.
fn raw_entry(tag: u16, size: u32, offset: u32) -> Vec<u8> {
    [&tag.to_le_bytes()[..], &u32s(&[size, offset])].concat()
}

/// A CRW whose main block is a directory of `entries` after 4 null bytes.
fn raw_crw(entries: &[Vec<u8>]) -> Vec<u8> {
    let count = (entries.len() as u16).to_le_bytes();
    let block = [&[0; 4][..], &count, &entries.concat(), &u32s(&[4])].concat();
    ciff(b"HEAPCCDR", &block)
}

// Offsets and sizes past the end, directories that contain themselves, and
// headers cut short.
#[test]
fn broken_crw_files_match_perl() {
    let good = crw(&[model("Canon EOS D30")]);
    let error = "CRW file format error";
    let value =
        |tag, size, offset| raw_crw(&[raw_entry(tag, size, offset), raw_entry(0x0810, 4, 0)]);
    let mut far_directory = good.clone();
    let end = far_directory.len();
    far_directory[end - 4..].copy_from_slice(&u32s(&[u32::MAX]));
    let mut far_block = good.clone();
    far_block[2..6].copy_from_slice(&u32s(&[u32::MAX]));
    let mut many_entries = good.clone();
    let count = end - 4 - 12;
    many_entries[count..count + 2].copy_from_slice(&[0xff, 0xff]);
    check_cases(
        "crw",
        &[
            (
                "long value",
                value(0x0816, 100, 0),
                "Error reading 100 bytes from 0x1a",
            ),
            (
                "longest value",
                value(0x080a, u32::MAX, 0),
                "Error reading 4294967295 bytes from 0x1a",
            ),
            (
                "furthest value",
                value(0x0816, 4, u32::MAX),
                "Error reading 4 bytes from 0x100000019",
            ),
            (
                "long binary value",
                value(0x2005, u32::MAX, 0),
                "\"MakerNotes:RawData\": \"(Binary data 4294967295 bytes",
            ),
            (
                "long unknown value",
                value(0x0999, 600, 0),
                "\"MakerNotes:OwnerName\"",
            ),
            (
                "bad entry",
                raw_crw(&[raw_entry(0x8816, 4, 0), raw_entry(0x0810, 4, 0)]),
                "Bad CRW directory entry",
            ),
            (
                "itself",
                raw_crw(&[raw_entry(0x2804, 20, 0)]),
                "Not processing double-referenced ImageDescription directory",
            ),
            (
                "twice",
                raw_crw(&[raw_entry(0x2804, 0, 4), raw_entry(0x2807, 0, 4)]),
                "\"File:FileType\": \"CRW\"",
            ),
            (
                "furthest directory",
                value(0x2804, u32::MAX, u32::MAX),
                "\"MakerNotes:OwnerName\"",
            ),
            ("far directory", far_directory, error),
            ("far block", far_block, error),
            ("too many entries", many_entries, error),
            ("only a header", good[..26].to_vec(), error),
            (
                "big-endian",
                [&b"MM\0\0\0\x1aHEAPCCDR"[..], &[0; 14], &[0, 0, 0, 0]].concat(),
                "\"File:FileType\": \"CRW\"",
            ),
        ],
    );
}

// ExifTool goes on to the other types, and reads these as TIFF files.
#[test]
fn files_that_are_not_crw_match_perl() {
    let good = crw(&[model("Canon EOS D30")]);
    let tiff = "\"File:FileType\": \"TIFF\"";
    check_cases(
        "crw",
        &[
            ("cut", good[..13].to_vec(), tiff),
            ("signature", ciff(b"HEAPABCD", &block(&[])), tiff),
        ],
    );
}

/// A CRW whose main block holds `depth` directories, one inside the other.
fn nested_crw(depth: usize) -> Vec<u8> {
    let mut nested = block(&[]);
    for _ in 0..depth {
        nested = block(&[(0x2804, nested)]);
    }
    ciff(b"HEAPCCDR", &nested)
}

// With 99 directories inside the main one, `exiftool -j -G FILE` prints
// `Deep recursion on subroutine "Image::ExifTool::CanonRaw::ProcessCanonRaw"`
// on stderr; with 98 it prints nothing there.
#[test]
fn deeply_nested_directories_match_perl_or_are_unsupported() {
    let dir = Scratch::new();
    check_session(&[dir.write("98.crw", &nested_crw(98))], "-all");
    for depth in [99, 1000] {
        let file = dir.write("deep.crw", &nested_crw(depth));
        let cause = "deep recursion in a CRW file (a Perl warning)";
        assert_eq!(unsupported_cause(&file), cause);
    }
}

/// Data over 512 bytes, which ExifTool describes instead of reading.
fn long_jpeg(byte: u8) -> Vec<u8> {
    [&[0xff, 0xd8, 0xff, 0xdb][..], &[byte; 600]].concat()
}

// ProcessCanonRaw replaces a long value's RawConv and then deletes it, so the
// rest of the session reads the tag without ValidateImage: sessions in both
// orders, with the previews requested and not.
#[test]
fn preview_sessions_match_perl_in_both_orders() {
    let dir = Scratch::new();
    let files = [
        crw(&[(0x2007, long_jpeg(1)), (0x2008, long_jpeg(2))]),
        crw(&[(0x2007, b"not a jpeg".to_vec()), (0x2008, b"none".to_vec())]),
        crw(&[(0x2007, vec![7; 600]), (0x2005, vec![8; 600])]),
        crw(&[(0x2008, b"\xff\xd8\xffabc".to_vec())]),
    ];
    let files: Vec<String> = files
        .iter()
        .enumerate()
        .map(|(i, file)| dir.write(&format!("{i}.crw"), file).display().to_string())
        .collect();
    let mut commands: Vec<Vec<String>> = files
        .iter()
        .chain(&files)
        .flat_map(|file| {
            [
                "-all",
                "-MakerNotes:JpgFromRaw",
                "-MakerNotes:ThumbnailImage",
            ]
            // (the file type too: a command that finds no tag is Unsupported)
            .map(|tag| {
                ["-j", "-struct", "-G", tag, "-File:FileType", file]
                    .map(String::from)
                    .to_vec()
            })
        })
        .collect();
    let out = check_commands(&commands);
    assert!(
        out.contains("\"MakerNotes:JpgFromRaw\": \"(Binary data 604 bytes"),
        "{out}"
    );
    commands.reverse();
    check_commands(&commands);
}

#[test]
fn image_data_hash_matches_perl() {
    let dir = Scratch::new();
    let whole = crw(&[model("Canon EOS D30"), (0x2005, vec![8; 70_000])]);
    let files = [
        dir.write("whole.crw", &whole),
        dir.write("empty.crw", &crw(&[(0x2005, vec![])])),
        dir.write("long.crw", &raw_crw(&[raw_entry(0x2005, u32::MAX, 0)])),
        dir.write("far.crw", &raw_crw(&[raw_entry(0x2005, 5, u32::MAX)])),
    ];
    let commands: Vec<Vec<String>> = files
        .iter()
        .flat_map(|file| {
            ["", "-fast "].map(|options| {
                let args = format!(
                    "-j -struct -G -all {options}-api requesttags=imagedatahash {}",
                    file.display()
                );
                args.split(' ').map(String::from).collect()
            })
        })
        .collect();
    let out = check_commands(&commands);
    assert!(out.contains("\"File:ImageDataHash\": "), "{out}");
    assert!(out.contains("Error reading raw data"), "{out}");
}

// The APP0 CIFF segment of a JPEG, which holds the same directory.
#[test]
fn ciff_segments_match_perl() {
    let segment = |block: &[u8]| (0xe0, ciff(b"HEAPJPGM", block));
    let entries = block(&[
        model("Canon PowerShot A5"),
        (0x2807, block(&[(0x0805, b"text\0".to_vec())])),
        (0x1030, u16s(&[4, 7])),
        (0x1810, u32s(&[640, 480])),
    ]);
    let cut = &entries[..entries.len() - 8];
    check_files(&[
        (
            "ciff",
            jpeg_with(&[segment(&entries)]),
            "\"MakerNotes:Model\": \"Canon PowerShot A5\"",
        ),
        (
            "cut ciff",
            jpeg_with(&[segment(cut)]),
            "CRW file format error",
        ),
        (
            "only a header",
            jpeg_with(&[(0xe0, b"II\x1a\0\0\0HEAPJPGM".to_vec())]),
            "CRW file format error",
        ),
        (
            "raw signature",
            jpeg_with(&[(0xe0, ciff(b"HEAPCCDR", &entries))]),
            "\"File:FileType\": \"JPEG\"",
        ),
    ]);
    let dir = Scratch::new();
    let twice = jpeg_with(&[segment(&entries), segment(&entries)]);
    let file = dir.write("twice.jpg", &twice);
    let cause = "second CIFF block with its directory at the same place (Perl warns)";
    assert_eq!(unsupported_cause(&file), cause);
}

#[test]
fn exiftool_test_images_match_perl() {
    let image = repo().join("third-party/exiftool/t/images/CanonRaw.crw");
    assert_eq!(unsupported_cause(&image), "CanonVRD trailer");
    let mut data = std::fs::read(image).unwrap();
    let trailer = b"CANON OPTIONAL DATA\0";
    let start = data.windows(trailer.len()).position(|w| w == trailer);
    data.truncate(start.expect("CanonVRD trailer"));
    let dir = Scratch::new();
    let out = check_session(&[dir.write("CanonRaw.crw", &data)], "-all");
    assert!(out.contains("\"MakerNotes:Model\": "), "{out}");
}
