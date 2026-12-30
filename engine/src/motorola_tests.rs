//! Motorola.pm's table against vendored ExifTool: whole JPEG files with
//! Motorola maker notes, read by both and compared.

use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, Entry};

/// A Motorola JPEG with these entries, whose offsets are from the start of the
/// maker note.
fn motorola(entries: &[Entry]) -> Vec<u8> {
    let note = [&b"MOT\0\x01\0\0\0"[..], &ifd(8, entries)].concat();
    jpeg_from("motorola", "moto g", &[], |_| note.clone())
}

// Each tag of Motorola::Main, CustomRendered in the format its Condition
// wants and in another, and one the table lacks.
#[test]
fn motorola_notes_match_perl() {
    check_files(&[
        (
            "strings",
            motorola(&[
                (0x5500, 2, b"MPJ24.139-23.4\0".to_vec()),
                (0x5501, 2, b"AB12345678\0".to_vec()),
                (0x6420, 2, b"HDR on\0".to_vec()),
                (0x64d0, 2, b"continuous\0".to_vec()),
                (0x665e, 2, b"BACK,IMX230\0".to_vec()),
                (0x6705, 2, b"03Jun2015\0".to_vec()),
            ]),
            "\"MakerNotes:CustomRendered\": \"HDR on\"",
        ),
        (
            "another format",
            motorola(&[
                (0x5511, 3, u16s(&[1, 2, 3])),
                (0x6420, 9, vec![0; 4]),
                (0x6705, 3, u16s(&[7])),
            ]),
            "\"MakerNotes:ManufactureDate\": 7",
        ),
        ("no entries", motorola(&[]), "\"EXIF:Make\": \"motorola\""),
    ]);
}
