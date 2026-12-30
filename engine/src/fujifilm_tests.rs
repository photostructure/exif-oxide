//! FujiFilm.pm ports, MakerNotes.pm's ProcessGE2 and GE.pm's table against
//! vendored ExifTool: whole JPEG files whose maker notes hold the values
//! corpus files don't, read by both and compared.

use crate::icc_profile_tests::Scratch;
use crate::perl::PerlError;
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// FujiFilm maker notes with these FujiFilm::Main entries. Their offsets are
/// from the start of the notes.
fn fuji_note(entries: &[Entry]) -> Vec<u8> {
    [b"FUJIFILM\x0c\0\0\0", &ifd(12, entries)[..]].concat()
}

/// A FUJIFILM JPEG with these FujiFilm::Main entries.
fn fuji_jpeg(model: &str, entries: &[Entry]) -> Vec<u8> {
    jpeg_from("FUJIFILM", model, &[], |_| fuji_note(entries))
}

fn i32s(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

// FujiFilm::Main tags whose conversions are hand ports, lists of conversions,
// or whose Conditions read a member.
#[test]
fn main_tags_match_perl() {
    let serial = |text: &[u8]| fuji_jpeg("X100", &[(0x10, 2, text.to_vec())]);
    let tone = |tag, value| fuji_jpeg("X-T3", &[(tag, 9, i32s(&[value]))]);
    check_files(&[
        (
            "serial number with a date",
            serial(b"FPX20017035 592D31313034060427796060110384\0"),
            "\"MakerNotes:InternalSerialNumber\": \"FPX20017035 Y-1104 2006:04:27 796060110384\"",
        ),
        (
            "serial number of the 1990s",
            serial(b"FPX 20495643     592D313335990701318AD0101100\0"),
            "FPX 20495643     Y-135 1999:07:01 318AD0101100",
        ),
        (
            "serial number without a date",
            serial(b"FPX 592D3131303499999\0"),
            "\"MakerNotes:InternalSerialNumber\": \"FPX Y-1104 99999\"",
        ),
        (
            "serial number of text",
            serial(b"none\0"),
            "\"MakerNotes:InternalSerialNumber\": \"none\"",
        ),
        (
            "listed shadow tone",
            tone(0x1040, -32),
            "\"MakerNotes:ShadowTone\": \"+2 (hard)\"",
        ),
        (
            "other shadow tone",
            tone(0x1040, -24),
            "\"MakerNotes:ShadowTone\": 1.5",
        ),
        (
            "other highlight tone",
            tone(0x1041, 8),
            "\"MakerNotes:HighlightTone\": -0.5",
        ),
        (
            "X-T3 bracketing",
            fuji_jpeg("X-T3", &[(0x1100, 3, u16s(&[2]))]),
            "\"MakerNotes:AutoBracketing\": \"Pre-shot\"",
        ),
        (
            "other bracketing",
            fuji_jpeg("X-T4", &[(0x1100, 3, u16s(&[2]))]),
            "\"MakerNotes:AutoBracketing\": \"No flash & flash\"",
        ),
        (
            "flicker reduction on",
            fuji_jpeg("X-T3", &[(0x1446, 4, u32s(&[0x3100]))]),
            "\"MakerNotes:FlickerReduction\": \"On (0x3100)\"",
        ),
        (
            "flicker reduction off",
            fuji_jpeg("X-T3", &[(0x1446, 4, u32s(&[0]))]),
            "\"MakerNotes:FlickerReduction\": \"Off (0x0000)\"",
        ),
        (
            "simple conversions",
            fuji_jpeg(
                "X-T3",
                &[
                    (0x100a, 9, i32s(&[20, -40])),
                    (0x100b, 3, u16s(&[0x100])),
                    (0x1044, 4, u32s(&[12])),
                    (0x1304, 2, b"4320x3240\0".to_vec()),
                    (0x140b, 3, u16s(&[200])),
                    (0x1438, 3, u16s(&[0x8123])),
                ],
            ),
            "\"MakerNotes:WhiteBalanceFineTune\": \"Red +20, Blue -40\"",
        ),
        (
            "lists of conversions",
            fuji_jpeg(
                "X-T3",
                &[
                    (0x1422, 3, u16s(&[3, 1, 0])),
                    (0x4201, 1, vec![1, 2, 3, 99, 8]),
                ],
            ),
            "\"MakerNotes:FaceElementTypes\": [\"Face\",\"Left Eye\",\"Right Eye\",\"Unknown (99)\",\"Head\"]",
        ),
    ]);
}

// The tables of settings: every named value of the nibbles, and the values
// their OTHER subs print.
#[test]
fn settings_match_perl() {
    let set = |tag, format, value| fuji_jpeg("X-T3", &[(tag, format, value)]);
    let int32u = |tag, value| set(tag, 4, u32s(&[value]));
    check_files(&[
        (
            "priority",
            set(0x102b, 3, u16s(&[0x21])),
            "\"MakerNotes:AF-CPriority\": \"Focus\"",
        ),
        (
            "focus zone",
            int32u(0x102d, 0x0065_0112),
            "\"MakerNotes:AFAreaZoneSize\": \"5 x 3\"",
        ),
        (
            "focus point",
            int32u(0x102d, 0x3001),
            "\"MakerNotes:AFAreaPointSize\": 3",
        ),
        (
            "no focus area",
            int32u(0x102d, 0),
            "\"MakerNotes:AFAreaZoneSize\": \"n/a\"",
        ),
        (
            "listed AF-C setting",
            int32u(0x102e, 0x122),
            "\"MakerNotes:AF-CSetting\": \"Set 3 (accelerating subject)\"",
        ),
        (
            "other AF-C setting",
            int32u(0x102e, 0x24),
            "\"MakerNotes:AF-CSetting\": \"Set 6 (custom 0x024)\"",
        ),
        (
            "drive speed",
            int32u(0x1103, 0x0b00_0002),
            "\"MakerNotes:DriveSpeed\": \"11 fps\"",
        ),
        (
            "no drive speed",
            int32u(0x1103, 0),
            "\"MakerNotes:DriveSpeed\": \"n/a\"",
        ),
    ]);
}

/// FaceRecInfo for `faces` (name, birthday, category): the index, then each
/// face's 62 bytes with its name and birthday after them.
fn face_rec(faces: &[(&[u8], &[u8], u8)]) -> Vec<u8> {
    let mut index = Vec::new();
    let mut data = Vec::new();
    let data_start = 8 * faces.len() + 8;
    for (name, birthday, category) in faces {
        let start = data_start + data.len();
        index.extend(u32s(&[start as u32, 62]));
        let mut face = vec![0; 62];
        face[30..34].copy_from_slice(&u32s(&[name.len() as u32]));
        face[34..38].copy_from_slice(&u32s(&[start as u32 + 62]));
        face[46] = *category;
        face[54..58].copy_from_slice(&u32s(&[birthday.len() as u32]));
        face[58..62].copy_from_slice(&u32s(&[(start + 62 + name.len()) as u32]));
        data.extend(face);
        data.extend_from_slice(name);
        data.extend_from_slice(birthday);
    }
    [index, vec![0; 8], data].concat()
}

// ProcessFaceRec: names, birthdays and categories, more faces than the table
// has tags for, and pointers and lengths that end the list.
#[test]
fn face_recognition_matches_perl() {
    let info = |data: Vec<u8>| fuji_jpeg("FinePix F550EXR", &[(0x4282, 7, data)]);
    let two: &[(&[u8], &[u8], u8)] = &[(b"Ann", b"20010203", 2), (b"Bob", b"unknown", 0)];
    let nine: Vec<(&[u8], &[u8], u8)> = (0..9)
        .map(|i| (&b"Name"[..], &b"19990101"[..], i * 2))
        .collect();
    // face_rec(two) with the int32u at `at` replaced
    let with = |at: usize, value: u32| {
        let mut data = face_rec(two);
        data[at..at + 4].copy_from_slice(&u32s(&[value]));
        info(data)
    };
    let second = 24 + 62 + 11;
    check_files(&[
        (
            "two faces",
            info(face_rec(two)),
            // (ExifTool prints the month twice)
            "\"MakerNotes:Face1Birthday\": \"2001:02:02\"",
        ),
        (
            "categories",
            info(face_rec(&nine)),
            "\"MakerNotes:Face8Category\": \"Partner, Family, Friend\"",
        ),
        (
            "second face too short",
            with(12, 61),
            "\"MakerNotes:Face1Name\": \"Ann\"",
        ),
        (
            "second face past the end",
            with(8, 0xffff_ff00),
            "\"MakerNotes:Face1Name\": \"Ann\"",
        ),
        (
            "second name past the end",
            with(second + 34, 0xffff_ffff),
            "\"MakerNotes:Face1Name\": \"Ann\"",
        ),
        (
            "second birthday past the end",
            with(second + 54, 0xffff_ffff),
            "\"MakerNotes:Face2Name\": \"Bob\"",
        ),
        ("no room", info(vec![0; 7]), "\"EXIF:Make\": \"FUJIFILM\""),
    ]);
}

// ProcessExif's OffsetPt: notes that end before the pointer, and a pointer
// past the end of the data.
#[test]
fn directory_pointers_match_perl() {
    let note = |note: &'static [u8]| jpeg_from("FUJIFILM", "X100", &[], |_| note.to_vec());
    check_files(&[
        (
            "no pointer",
            note(b"FUJIFILM\x0c"),
            "Bad MakerNoteFujiFilm OffsetPt",
        ),
        (
            "far pointer",
            note(b"FUJIFILM\0\0\0\x80"),
            "Bad MakerNoteFujiFilm SubDirectory start",
        ),
        (
            "last pointer",
            note(b"FUJIFILM\xff\xff\xff\xff"),
            "Bad MakerNoteFujiFilm SubDirectory start",
        ),
        (
            "GENERALE notes",
            jpeg_from("GENERAL IMAGING CO.", "E1050TW", &[], |_| {
                let entries = [(0x1304, 2, b"3648x2736\0".to_vec())];
                [b"GENERALE\x0c\0\0\0", &ifd(12, &entries)[..]].concat()
            }),
            "\"MakerNotes:GEImageSize\": \"3648x2736\"",
        ),
    ]);
}

// GE::Main, with offsets from the start of the TIFF data, and from the start
// of the notes, which FixBase gets wrong.
#[test]
fn ge_type_1_notes_match_perl() {
    let make = "GENERAL IMAGING CO.";
    let note = |start: usize| {
        let entries = [
            (0x0104, 4, u32s(&[1])),
            (0x0202, 3, u16s(&[1])),
            (0x0207, 2, b"General Imaging A1030\0".to_vec()),
            (0x0300, 2, b"GEDSC DIGITAL CAMERA \0".to_vec()),
        ];
        [&b"GE\0\0"[..], &[0; 14], &ifd(start + 18, &entries)].concat()
    };
    let model = "\"MakerNotes:GEModel\": \"General Imaging A1030\"";
    let macro_on = "\"MakerNotes:Macro\": \"On\"";
    check_files(&[
        ("TIFF offsets", jpeg_from(make, "A1030", &[], note), model),
        (
            "note offsets",
            jpeg_from(make, "A1030", &[], |_| note(0)),
            macro_on,
        ),
    ]);
}

/// GE type 2 notes: 25 entries with no count, whose offsets are from 6 bytes
/// into the notes, with 210 added for tags from 0x1303 on.
fn ge2_note() -> Vec<u8> {
    let mut entries: Vec<Entry> = (0..23).map(|i| (0x1200 + i, 3, u16s(&[i]))).collect();
    entries.insert(0, (0x1000, 2, b"FINE   \0".to_vec()));
    entries.push((0x1304, 2, b"4320x3240\0".to_vec()));
    let mut dir = ifd(6, &entries);
    dir[..2].copy_from_slice(&[0, 0]);
    let last = 2 + 12 * 24 + 8;
    let offset = u32::from_le_bytes(dir[last..last + 4].try_into().unwrap());
    dir[last..last + 4].copy_from_slice(&u32s(&[offset + 210]));
    [b"GE\x0c\0\0\0\x16\0\0\0\0\0", &dir[..]].concat()
}

// ProcessGE2 and its FixOffsets.
#[test]
fn ge_type_2_notes_match_perl() {
    let make = "GENERAL IMAGING CO.";
    check_files(&[
        (
            "offset below 0x1303",
            jpeg_from(make, "G100", &[], |_| ge2_note()),
            "\"MakerNotes:Quality\": \"FINE   \"",
        ),
        (
            "fixed offset",
            jpeg_from(make, "G100", &[], |_| ge2_note()),
            "\"MakerNotes:GEImageSize\": \"4320x3240\"",
        ),
    ]);
}

// GE type 2 notes that end before their directory, in a TIFF file: Perl
// writes the entry count outside the data and dies.
#[test]
fn short_ge_type_2_notes_are_unsupported() {
    let dir = Scratch::new();
    let note = b"GE\x0c\0\0\0\x16\0\0\0";
    let data = crate::exif_tests::tiff_with("II", &[], &[(0x8769, &[(0x927c, 7, 10, note)])]);
    let file = dir.write("short.tif", &data);
    let file = file.to_str().unwrap().as_bytes();
    let answer = crate::json::exiftool_main(&[b"-j", b"-struct", b"-G", b"-all", file]);
    assert!(
        matches!(&answer, Err(PerlError::Unsupported(why)) if why.contains("GE type 2")),
        "a GE type 2 note outside its data"
    );
}
