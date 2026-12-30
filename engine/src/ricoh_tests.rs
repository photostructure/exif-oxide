//! Ricoh.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes and APP5 segments hold the values corpus files don't, read by both
//! and compared.

use std::cell::Cell;

use crate::flashpix_tests::jpeg_in;
use crate::icc_profile_tests::{jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A Ricoh JPEG with these Ricoh::Main entries.
fn ricoh(model: &str, entries: &[Entry]) -> Vec<u8> {
    jpeg_from("RICOH", model, &[], |start| {
        [b"Ricoh\0\0\0", &ifd(start + 8, entries)[..]].concat()
    })
}

/// A big-endian IFD at `start` of string (format 2) and undef (7) entries.
fn be_ifd(start: usize, entries: &[Entry]) -> Vec<u8> {
    let mut dir = u16::try_from(entries.len()).unwrap().to_be_bytes().to_vec();
    let mut data: Vec<u8> = Vec::new();
    let data_start = start + 2 + 12 * entries.len() + 4;
    for (tag, format, value) in entries {
        dir.extend(tag.to_be_bytes());
        dir.extend(format.to_be_bytes());
        dir.extend((value.len() as u32).to_be_bytes());
        dir.extend(((data_start + data.len()) as u32).to_be_bytes());
        data.extend(value);
    }
    dir.extend([0; 4]);
    dir.extend(data);
    dir
}

#[test]
fn main_tags_match_perl() {
    let one = |entry: Entry| ricoh("GR", &[entry, (0x1307, 4, u32s(&[5000]))]);
    let text = |tag: u16, text: &str| one((tag, 2, [text.as_bytes(), b"\0"].concat()));
    let undef = |value: &[u8]| one((5, 7, value.to_vec()));
    check_files(&[
        (
            "firmware",
            text(2, "Rev0113"),
            "\"MakerNotes:FirmwareVersion\": 1.13",
        ),
        (
            "other firmware",
            text(2, "Rev1.1"),
            "\"MakerNotes:FirmwareVersion\": \"Rev1.1\"",
        ),
        (
            "serial number",
            undef(b"    WD0012345678"),
            "\"MakerNotes:SerialNumber\": \"(    WD00)12345678\"",
        ),
        (
            "short serial number",
            undef(b"1234567"),
            "\"MakerNotes:SerialNumber\": 1234567",
        ),
        (
            "internal serial number",
            undef(b"\x01\x02\xff\0\0\0"),
            "\"MakerNotes:InternalSerialNumber\": \"0102ff000000\"",
        ),
        (
            "contrast",
            one((0x1012, 4, u32s(&[0xffff_fffe]))),
            "\"MakerNotes:Contrast\": -2",
        ),
        (
            "most contrast",
            one((0x1012, 4, u32s(&[0x7fff_ffff]))),
            "\"MakerNotes:Contrast\": \"MAX\"",
        ),
        (
            "sharpness",
            one((0x1003, 4, u32s(&[2]))),
            "\"MakerNotes:Sharpness\": \"Soft\"",
        ),
        (
            "white balance",
            one((0x1003, 3, u16s(&[12]))),
            "\"MakerNotes:WhiteBalance\": \"Shade\"",
        ),
        (
            "flash compensation",
            one((0x100b, 10, u32s(&[7, 10]))),
            "\"MakerNotes:FlashExposureComp\": \"+0.7\"",
        ),
        (
            "focal length",
            one((0x1500, 5, u32s(&[183, 10]))),
            "\"MakerNotes:FocalLength\": \"18.3 mm\"",
        ),
    ]);
}

// Ricoh::ImageInfo: the date in hexadecimal digits, and the preview.
#[test]
fn image_info_matches_perl() {
    let mut info = vec![0; 48];
    info[..4].copy_from_slice(&[0, 16, 0, 12]);
    info[6..13].copy_from_slice(&[0x20, 0x10, 0x03, 0x04, 0x15, 0x06, 0x59]);
    info[28..32].copy_from_slice(&[0x00, 0x20, 0x10, 0x00]);
    info[32] = 2;
    let jpeg = |info: Vec<u8>| ricoh("CX3", &[(0x1001, 7, info)]);
    check_files(&[
        (
            "date",
            jpeg(info.clone()),
            "\"MakerNotes:RicohDate\": \"2010:03:04 15:06:59\"",
        ),
        (
            "preview",
            jpeg(info.clone()),
            "\"MakerNotes:PreviewImageLength\": 16",
        ),
        ("short", jpeg(info[..6].to_vec()), "RicohImageHeight"),
    ]);
}

/// Ricoh::Subdir at `start`: a header, and a big-endian IFD whose offsets are
/// from `base`.
fn subdir(start: usize, base: usize) -> Vec<u8> {
    let mut faces = vec![0; 0x118];
    faces[0xb5] = 2;
    faces[0xbc..0xc0].copy_from_slice(&[0, 10, 0, 20]);
    faces[0xc8..0xcc].copy_from_slice(&[0, 30, 0, 40]);
    let pad = |s: &str, len: usize| {
        let mut text = s.as_bytes().to_vec();
        text.resize(len, 0);
        text
    };
    let serials = ["RS1 :V01020200", "SID:00100056", "RL2 :V01020300", "LID:1"];
    let entries: [Entry; 4] = [
        (4, 2, pad("2009:11:12 13:14:15", 20)),
        (0x1a, 7, faces),
        (0x29, 7, [pad("Rev 1", 12), pad("Rev 2", 12)].concat()),
        (0x2c, 7, serials.map(|s| pad(s, 16)).concat()),
    ];
    [
        &b"[Ricoh Camera Info]\0"[..],
        &be_ifd(start + 20 - base, &entries),
    ]
    .concat()
}

/// A Ricoh JPEG whose 0x2001 tag has this format, holding or pointing to a
/// subdirectory whose offsets are from the TIFF data or from its own start.
fn with_subdir(model: &str, format: u16, own_base: bool) -> Vec<u8> {
    jpeg_from("RICOH", model, &[], |start| {
        let at = start + 8 + 2 + 12 + 4;
        let subdir = subdir(at, if own_base { at } else { 0 });
        let value = match format {
            4 => u32s(&[at as u32]),
            _ => subdir.clone(),
        };
        let mut dir = ifd(start + 8, &[(0x2001, format, value)]);
        if format == 4 {
            dir.extend(&subdir);
        }
        [b"Ricoh\0\0\0", &dir[..]].concat()
    })
}

#[test]
fn subdirectories_match_perl() {
    let date = "\"MakerNotes:ManufactureDate1\": \"2009:11:12 13:14:15\"";
    let lens = "\"Composite:LensID\": \"Ricoh Lens S10 24-70mm F2.5-4.4 VC\"";
    check_files(&[
        ("undef", with_subdir("GXR", 7, false), date),
        ("lens", with_subdir("GXR", 7, false), lens),
        (
            "faces",
            with_subdir("GXR", 7, false),
            "\"MakerNotes:Face2Position\": \"30 40 0 0\"",
        ),
        ("pointer", with_subdir("CX6", 4, false), date),
        ("RR1", with_subdir("Caplio RR1", 7, true), date),
        (
            "no header",
            ricoh("GXR", &[(0x2001, 7, vec![1; 40])]),
            "Invalid RicohSubdir data",
        ),
    ]);
}

// The Theta's subdirectory, and the Composite tags made from it.
#[test]
fn theta_tags_match_perl() {
    let theta = |roll: u32| {
        let at = Cell::new(0);
        jpeg_from("RICOH", "RICOH THETA", &[], |start| {
            at.set(start + 8 + 2 + 12 + 4);
            let entries = [
                (3, 10, u32s(&[roll, 10, (-35i32) as u32, 10])),
                (4, 5, u32s(&[2713, 10])),
                (10, 2, b"+09:00\0".to_vec()),
            ];
            let dir = ifd(start + 8, &[(0x4001, 4, u32s(&[at.get() as u32]))]);
            [b"Ricoh\0\0\0", &dir[..], &ifd(at.get(), &entries)].concat()
        })
    };
    check_files(&[
        ("roll", theta(125), "\"Composite:RicohRoll\": 12.5"),
        (
            "negative roll",
            theta(3595),
            "\"Composite:RicohRoll\": -0.5",
        ),
        ("pitch", theta(125), "\"Composite:RicohPitch\": -3.5"),
    ]);
}

// Type 2 notes, with 2 extra bytes after the entry count, and those of the
// WG-M1.
#[test]
fn type_2_notes_match_perl() {
    let note = |order: &[u8]| {
        let entries = [
            (0x207, 2, b"XG-1 a\0".to_vec()),
            (0x300, 7, b"RICOH   ".to_vec()),
        ];
        let mut dir = ifd(10, &entries);
        dir.splice(2..2, [0, 0]);
        [order, &dir[..]].concat()
    };
    check_files(&[
        (
            "XG-1",
            jpeg_from("PENTAX RICOH IMAGING", "PENTAX XG-1", &[], |_| {
                note(b"II*\0\x08\0\0\0")
            }),
            "\"MakerNotes:RicohMake\": \"RICOH\"",
        ),
        (
            "WG-M1",
            jpeg_from("RICOH IMAGING COMPANY, LTD.", "RICOH WG-M1", &[], |_| {
                note(b"12345678")
            }),
            "\"EXIF:Make\"",
        ),
    ]);
}

// ProcessRicohText: known and unknown tags, blank notes and others.
#[test]
fn text_notes_match_perl() {
    let text = |note: &[u8]| jpeg_from("RICOH", "RDC-5300", &[], |_| note.to_vec());
    check_files(&[
        (
            "Rv",
            text(b"Rv0102;Sf0;Rg0F;Gg12;Bg7\0"),
            "\"MakerNotes:FirmwareVersion\": 1.02",
        ),
        (
            "gains",
            text(b"Rv0102;Sf0;Rg0F;Gg12;Bg7\0"),
            "\"MakerNotes:RedGain\": \"0F\"",
        ),
        (
            "Rev",
            text(b"Rev01A2;Rev0113;"),
            "\"MakerNotes:FirmwareVersion\": 1.13",
        ),
        ("blank", text(&[0; 20]), "\"EXIF:Make\""),
        ("bad", text(b"Sf0;Rev0113;"), "Bad Ricoh maker notes"),
    ]);
}

/// An RMETA segment in this byte order: a header with the segment number,
/// then sections of a type, a size and data.
fn rmeta(order: &[u8], number: u16, entries: u16, sections: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let int = |v: u16| match order {
        b"II" => v.to_le_bytes(),
        _ => v.to_be_bytes(),
    };
    let mut data = [&b"RMETA\0"[..], order, &[0, 0], &int(number), &[0, 0]].concat();
    data.extend(int(10)); // the directory's place
    data.extend(int(entries));
    data.extend([0; 8]);
    for (type_, section) in sections {
        data.extend(int(*type_));
        data.extend(int(section.len() as u16 + 2));
        data.extend(section);
    }
    data
}

fn be16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

// ProcessRicohRMETA's directory: known and new tags, their words
// capitalized; numbers with and without names; text input; empty entries;
// tags without a name; and sections out of the ordinary. The tags and values
// it adds to the table stay for the files after it.
#[test]
fn rmeta_directories_match_perl() {
    let jpeg = |segment: Vec<u8>| jpeg_in(0xe5, &[segment]);
    let names = b"Sign type\0Lit\0my own-tag 2\0\0Condition\0\0".to_vec();
    let values = b"Stop\0\0free text\0\0\0lone\0".to_vec();
    let numbers = be16s(&[1, 2, 0xffff, 0, 3, 9]);
    let sections = [(1, names.clone()), (2, values.clone()), (3, numbers)];
    let all = jpeg(rmeta(b"MM", 0, 6, &sections));
    let text_only = jpeg(rmeta(b"MM", 0, 6, &[(1, names.clone()), (18, values)]));
    check_files(&[
        ("known tag", all.clone(), "\"APP5:SignType\": \"Stop\""),
        ("new tag", all.clone(), "\"APP5:MyOwn-Tag2\": \"free text\""),
        (
            "without a name",
            all.clone(),
            "\"APP5:RMETA_Unknown\": \"lone\"",
        ),
        ("table value", all, "\"APP5:Condition\": 3"),
        ("text only", text_only, "\"APP5:SignType\": \"Stop\""),
        (
            // ("Stop" stays the name of 1 after the first file)
            "later file",
            jpeg(rmeta(
                b"II",
                0,
                1,
                &[(1, b"Lit\0".to_vec()), (3, vec![7, 0])],
            )),
            "\"APP5:Lit\": 7",
        ),
        (
            "short numbers",
            jpeg(rmeta(
                b"MM",
                0,
                2,
                &[(1, b"Lit\0Sign type\0".to_vec()), (3, vec![0, 1])],
            )),
            "Truncated RMETA section 3",
        ),
        (
            "other sections",
            jpeg(rmeta(b"MM", 0, 1, &[(16, vec![0; 4]), (17, vec![0; 4])])),
            "Unrecognized RMETA section (type 17, len 4)",
        ),
        (
            "too many",
            jpeg(rmeta(b"MM", 0, 101, &[(1, names)])),
            "Bad RMETA entry count",
        ),
        (
            "corrupt",
            jpeg([rmeta(b"MM", 0, 1, &[]), be16s(&[1, 100, 0])].concat()),
            "Corrupted Ricoh RMETA data",
        ),
        (
            "short",
            jpeg(b"RMETA\0MM\0\0\0\0".to_vec()),
            "Truncated Ricoh RMETA data",
        ),
        (
            "bad byte order",
            jpeg(rmeta(b"XX", 0, 1, &[(1, vec![0; 8])])),
            "Bad Ricoh RMETA data",
        ),
    ]);
}

// Later RMETA segments: bar codes, and audio in two segments.
#[test]
fn rmeta_blocks_match_perl() {
    let block = |at_14: &[u8]| {
        let mut data = rmeta(b"MM", 1, 0, &[]);
        data.truncate(18);
        data.extend(at_14);
        data
    };
    let barcodes = |codes: &[u8]| block(&[b"\0\0BARCODE", codes].concat());
    let audio =
        |sound: &[u8]| block(&[&(sound.len() as u16).to_be_bytes(), sound, &[0; 12]].concat());
    let one = |segment: Vec<u8>| jpeg_in(0xe5, &[segment]);
    let sound = jpeg_in(0xe5, &[audio(b"RIFF1234"), audio(b"5678")]);
    check_files(&[
        (
            "bar codes",
            one(barcodes(b"_ID,02,5,ABCDE,3,123\0,4,none")),
            "\"APP5:Barcodes\": [\"ABCDE\",123]",
        ),
        (
            "long bar code",
            one(barcodes(b"_ID,02,5,ABCDE,99,123")),
            "\"APP5:Barcodes\": [\"ABCDE\"]",
        ),
        ("no bar codes", one(barcodes(b"_ID,02,")), "MIMEType"),
        ("names", one(block(b"ASCII\0\0\0\0\0")), "MIMEType"),
        (
            "audio",
            sound,
            "\"APP5:SoundFile\": \"(Binary data 12 bytes,",
        ),
        ("unknown", one(audio(b"none")), "Unknown Ricoh RMETA type"),
        (
            "truncated audio",
            one(block(&[1, 0, 0, 0, 0, 0, 0, 0])),
            "Truncated Ricoh RMETA audio data",
        ),
    ]);
}

// RMETA data in the byte order of its container: the Exif segment's, or an
// earlier file's.
#[test]
fn rmeta_in_its_containers_byte_order() {
    let segment = rmeta(b"\0\0", 0, 1, &[(1, b"Lit\0".to_vec()), (3, vec![0, 2])]);
    let dir = Scratch::new();
    let alone = dir.write("alone.jpg", &jpeg_with(&[(0xe5, segment.clone())]));
    assert_eq!(
        unsupported_cause(&alone),
        "Ricoh RMETA data in the byte order of an earlier file"
    );
    let exif = b"Exif\0\0MM\0*\0\0\0\x08\0\0\0\0\0\0".to_vec();
    check_files(&[(
        "after Exif",
        jpeg_with(&[(0xe1, exif), (0xe5, segment)]),
        "\"APP5:Lit\": 2,",
    )]);
    // (a directory outside the segment)
    let mut outside = rmeta(b"MM", 0, 1, &[]);
    outside[14..16].copy_from_slice(&[1, 0]);
    let outside = dir.write("outside.jpg", &jpeg_with(&[(0xe5, outside)]));
    assert_eq!(
        unsupported_cause(&outside),
        "Ricoh RMETA directory outside the segment (Perl warns or dies)"
    );
}
