//! Panasonic.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes hold the values corpus files don't, read by both and compared.

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A maker note of `header` and an IFD whose offsets are from `base` bytes
/// before the header (from the start of the TIFF data if `base` is the
/// note's offset in it).
fn note(header: &[u8], base: usize, entries: &[Entry]) -> Vec<u8> {
    [header, &ifd(base + header.len(), entries)].concat()
}

/// A MakerNotePanasonic JPEG with these Panasonic::Main entries.
fn panasonic(model: &str, entries: &[Entry]) -> Vec<u8> {
    jpeg_from("Panasonic", model, &[], |start| {
        note(b"Panasonic\0\0\0", start, entries)
    })
}

fn text(s: &str) -> Vec<u8> {
    [s.as_bytes(), b"\0"].concat()
}

// Panasonic::Main tags whose conversions are subs or hand ports.
#[test]
fn main_tags_match_perl() {
    let power_on = |value: Entry| panasonic("DMC-FZ18", &[value]);
    let time = |n: u32| power_on((0x29, 4, u32s(&[n])));
    let ratio = |n: u32, d: u32| power_on((0x29, 5, u32s(&[n, d])));
    check_files(&[
        (
            "seconds",
            time(5999),
            "\"MakerNotes:TimeSincePowerOn\": \"00:00:59.99\"",
        ),
        (
            "hours",
            time(360_000 * 23 + 6000),
            "\"MakerNotes:TimeSincePowerOn\": \"23:01:00.00\"",
        ),
        (
            "days",
            time(8_640_000 * 2 + 1),
            "\"MakerNotes:TimeSincePowerOn\": \"2 days 00:00:00.01\"",
        ),
        (
            "rounded to a minute",
            ratio(599_996, 100),
            "\"MakerNotes:TimeSincePowerOn\": \"00:01:00.00\"",
        ),
        (
            "rounded to an hour",
            ratio(35_999_960, 100),
            "\"MakerNotes:TimeSincePowerOn\": \"01:00:00.00\"",
        ),
        (
            "forever",
            ratio(1, 0),
            "\"MakerNotes:TimeSincePowerOn\": \"Inf days NaN:NaN:00NaN\"",
        ),
        (
            "frame rate and ISO",
            panasonic(
                "DMC-FZ18",
                &[(0x27, 3, u16s(&[30])), (0x3c, 3, u16s(&[400]))],
            ),
            "\"MakerNotes:VideoFrameRate\": 30",
        ),
        (
            "no frame rate or ISO",
            panasonic(
                "DMC-FZ18",
                &[(0x27, 3, u16s(&[0])), (0x3c, 3, u16s(&[65535]))],
            ),
            "\"MakerNotes:ProgramISO\": \"n/a\"",
        ),
        (
            "AF point",
            panasonic("DMC-FZ18", &[(0x4d, 5, u32s(&[1, 2, 128, 1024]))]),
            "\"MakerNotes:AFPointPosition\": \"0.5 0.12\"",
        ),
        (
            "serial number",
            panasonic("DMC-FZ18", &[(0x25, 7, b"F041009120123\0\0\0".to_vec())]),
            "\"MakerNotes:InternalSerialNumber\": \"(F04) 2010:09:12 no. 0123\"",
        ),
        (
            "firmware and city",
            panasonic(
                "DMC-FZ18",
                &[
                    (2, 7, vec![0, 1, 0, 3]),
                    (0x51, 2, text("LUMIX G VARIO  ")),
                    (0x6d, 7, text("Montr\u{e9}al")),
                ],
            ),
            "\"MakerNotes:FirmwareVersion\": \"0.1.0.3\"",
        ),
    ]);
}

// FaceDetInfo and FaceRecInfo, whose RawConvs read the number of faces, and
// TimeInfo.
#[test]
fn binary_data_matches_perl() {
    let faces = u16s(&[2, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120]);
    let mut people = [&u16s(&[1, 0])[..], b"Ann", &[0; 17]].concat();
    people.extend(u16s(&[1, 2, 3, 4]));
    people.extend(b"0031:02:03 00:00:00\0");
    people.extend([0; 60]);
    let time = |bcd: &[u8; 8]| [&bcd[..], &[0xff; 8], &u32s(&[7])].concat();
    check_files(&[
        (
            "faces",
            panasonic("DMC-TZ7", &[(0x4e, 7, faces), (0x61, 7, people)]),
            "\"MakerNotes:Face2Position\": \"50 60 70 80\"",
        ),
        (
            "time",
            panasonic(
                "DMC-GH4",
                &[(0x2003, 7, time(b"\x20\x14\x05\x06\x07\x08\x09\x12"))],
            ),
            "\"MakerNotes:PanasonicDateTime\": \"2014:05:06 07:08:09.12\"",
        ),
        (
            "no time",
            panasonic("DMC-GH4", &[(0x2003, 7, time(&[0; 8]))]),
            "\"MakerNotes:TimeLapseShotNumber\": 7",
        ),
    ]);
}

// LensTypeModel, which loads Olympus.pm for its Composite tags: LensType is
// made from the two tags, and the files after it have their Composite tags
// in another order.
#[test]
fn lens_type_model_matches_perl() {
    let lens = |make: u16, model: u16| {
        panasonic(
            "DMC-GH4",
            &[(0xc4, 3, u16s(&[make])), (0xc5, 3, u16s(&[model]))],
        )
    };
    check_files(&[
        ("no lens", lens(0, 0), "\"MakerNotes:LensTypeMake\": 0"),
        (
            "a lens",
            lens(2, 0x1010),
            "\"Composite:LensID\": \"Lumix G 14mm F2.5 Asph.\"",
        ),
        (
            "an int32u lens",
            panasonic(
                "DC-S1",
                &[(0xc4, 4, u32s(&[257])), (0xc5, 4, u32s(&[0x1010]))],
            ),
            "\"EXIF:Model\": \"DC-S1\"",
        ),
        (
            "a later lens",
            panasonic("DC-G9M2", &[(0xe4, 3, u16s(&[0x1010]))]),
            "\"MakerNotes:LensTypeModel\": \"10 10\"",
        ),
        ("no lens again", lens(0, 0), "\"EXIF:Model\": \"DMC-GH4\""),
    ]);
}

// Composite AdvancedSceneMode: a scene by model, a scene, a shooting mode in
// each way, and neither.
#[test]
fn advanced_scene_mode_matches_perl() {
    let scene = |model: &str, scene: u16, kind: u16| {
        panasonic(
            model,
            &[(0x3d, 3, u16s(&[kind])), (0x8001, 3, u16s(&[scene]))],
        )
    };
    let expect = |s: &str| format!("\"Composite:AdvancedSceneMode\": \"{s}\"");
    let cases = [
        ("off", scene("DMC-FZ28", 0, 1), expect("Off")),
        ("scene", scene("DMC-FZ28", 2, 3), expect("Indoor Portrait")),
        ("TZ40", scene("DMC-TZ40", 90, 6), expect("Miniature")),
        ("GX7", scene("DMC-GX7", 90, 6), expect("Toy Pop")),
        ("mode", scene("DMC-FZ28", 6, 1), expect("Program")),
        (
            "auto",
            scene("DMC-GF3", 9, 5),
            expect("Macro (intelligent auto)"),
        ),
        (
            "auto plus",
            scene("DMC-GF3", 9, 7),
            expect("Macro (intelligent auto plus)"),
        ),
        ("other", scene("DMC-GF3", 9, 8), expect("Macro (8)")),
        ("unknown", scene("DMC-GF3", 0, 7), expect("Unknown (0 7)")),
    ];
    let cases = cases
        .each_ref()
        .map(|(name, file, expected)| (*name, file.clone(), expected.as_str()));
    check_files(&cases);
}

// The headers of @MakerNotes::Main for Panasonic: offsets from the start of
// the TIFF data, from 12 bytes after it (DC-FT7), and Type2, which is binary
// data.
#[test]
fn panasonic_headers_match_perl() {
    let lens: &[Entry] = &[(0x51, 2, text("LUMIX DC VARIO"))];
    let expected = "\"MakerNotes:LensType\": \"LUMIX DC VARIO\"";
    let ft7 = jpeg_from("Panasonic", "DC-FT7", &[], |start| {
        note(b"Panasonic\0\0\0", start - 12, lens)
    });
    let mke = jpeg_from("Panasonic", "NV-DS65", &[], |_| {
        b"MKE\0\0\0\x20\0\0\0".to_vec()
    });
    let leica = jpeg_from("LEICA", "DIGILUX 2", &[], |start| {
        note(b"LEICA\0\0\0", start, lens)
    });
    let d_lux7 = jpeg_from("LEICA CAMERA AG", "D-Lux 7", &[], |start| {
        note(b"LEICA CAMERA AG\0\0\0", start, lens)
    });
    check_files(&[
        ("Panasonic", panasonic("DMC-FZ18", lens), expected),
        ("DC-FT7", ft7, expected),
        ("MKE", mke, "\"MakerNotes:Gain\": 32"),
        ("LEICA", leica, expected),
        ("D-Lux 7", d_lux7, expected),
    ]);
}

// Leica2, with offsets from the IFD and from the header (FixLeicaBase), the
// lens names, and the white balances.
#[test]
fn leica_m8_matches_perl() {
    let m8 = |header: usize, lens: u32, wb: u16| {
        let entries = [
            (0x304, 3, u16s(&[wb])),
            (0x310, 4, u32s(&[lens])),
            (0x311, 5, u32s(&[0xffff_fff6, 4])),
            (0x312, 5, u32s(&[29, 4])),
            (0x320, 9, u32s(&[25])),
        ];
        jpeg_from("Leica Camera AG", "M8 Digital Camera", &[], |_| {
            [b"LEICA\0\0\0", &ifd(header, &entries)[..]].concat()
        })
    };
    let lens = |name: &str| format!("\"MakerNotes:LensType\": \"{name}\"");
    let cases = [
        (
            "offsets from the IFD",
            m8(0, 6 << 2, 1),
            "\"MakerNotes:MeasuredLV\": 7.25".to_string(),
        ),
        (
            "offsets from the header",
            m8(8, (6 << 2) + 2, 1),
            "\"MakerNotes:MeasuredLV\": 7.25".to_string(),
        ),
        (
            "lens with frame selector",
            m8(0, 6 << 2, 2),
            lens("Summilux-M 35mm f/1.4"),
        ),
        (
            "lens without",
            m8(0, (6 << 2) + 2, 2),
            lens("Summicron-M 35mm f/2 (IV)"),
        ),
        (
            "unknown lens",
            m8(0, (60 << 2) + 2, 0),
            lens("Unknown (60 2)"),
        ),
        (
            "Kelvin",
            m8(0, 0, 0x8000 + 5600),
            "\"MakerNotes:WhiteBalance\": \"5600 Kelvin\"".to_string(),
        ),
        (
            "unknown white balance",
            m8(0, 0, 5),
            "\"MakerNotes:WhiteBalance\": \"Unknown (5)\"".to_string(),
        ),
    ];
    let cases = cases
        .each_ref()
        .map(|(name, file, expected)| (*name, file.clone(), expected.as_str()));
    check_files(&cases);
}

// The other Leica notes: the R9's IFD without a header, the M9's
// directories within directories, the X1's, the M and S with notes in the
// Exif segment, and the M Monochrom's offsets from the start of the file.
#[test]
fn leica_headers_match_perl() {
    let ag = "Leica Camera AG";
    let r9 = [
        (0x0b, 7, b"\0\0\0\x001234567\0".to_vec()),
        (0x0d, 3, u16s(&[1, 2, 3])),
    ];
    let m9 = |start: usize| {
        // (one directory, whose offsets are from the start of the header)
        let data1 = [&[0; 0x16][..], &u32s(&[(6 << 2) + 1])].concat();
        let sub = |at: usize| {
            ifd(
                at,
                &[
                    (0x3103, 2, text("4075309")),
                    (0x3405, 4, u32s(&[(6 << 2) + 1])),
                    (0x3901, 7, data1.clone()),
                ],
            )
        };
        assert!(start > 0);
        note(b"LEICA0\x03\0", 0, &[(0x3000, 7, sub(8 + 2 + 12 + 4))])
    };
    let x1 = [
        (0x305, 4, u32s(&[1234])),
        (0x40a, 7, u16s(&[1500, 24000])),
        (0x40d, 1, vec![1, 0, 0, 0]),
        (0x410, 7, u16s(&[35, 0, 0])),
        (0x500, 7, b"F471309040085\0\0\0".to_vec()),
    ];
    let profile: &[Entry] = &[(0x303, 2, text("Summilux-M 1:1.4/50 ASPH.  "))];
    let lens = "\"MakerNotes:LensType\": \"Summilux-M 1:1.4/50 ASPH.\"";
    let m = |model: &str, base: isize| {
        jpeg_from(ag, model, &[], |start| {
            note(
                b"LEICA\0\x02\xff",
                start.checked_add_signed(base).unwrap(),
                profile,
            )
        })
    };
    let x = |header: &'static [u8], from_tiff: bool| {
        jpeg_from("LEICA CAMERA AG", "LEICA X", &[], |start| {
            note(header, if from_tiff { start } else { 0 }, &x1)
        })
    };
    let serial = "\"MakerNotes:InternalSerialNumber\": \"(F47) 2013:09:04 no. 0085\"";
    check_files(&[
        (
            "R9",
            jpeg_from(ag, "R9 - Digital Back DMR", &[], |start| ifd(start, &r9)),
            "\"MakerNotes:SerialNumber\": 1234567",
        ),
        (
            "M9",
            jpeg_from(ag, "M9 Digital Camera", &[], m9),
            "\"MakerNotes:SerialNumber\": 4075309",
        ),
        ("X1", x(b"LEICA\0\x01\0", false), serial),
        ("Q", x(b"LEICA\0\x08\0", true), serial),
        ("M", m("LEICA M (Typ 240)", 0), lens),
        ("S2", m("S2", 0), lens),
        // (the TIFF data starts at byte 12 of the file)
        ("M Monochrom", m("LEICA M MONOCHROM (Typ 246)", 12), lens),
        (
            "M10",
            jpeg_from(ag, "LEICA M10", &[], |start| {
                note(
                    b"LEICA\0\x02\0",
                    start,
                    &[
                        (0x34c, 2, text("Standard")),
                        (0x359, 9, u32s(&[400])),
                        (0x35a, 9, u32s(&[2800])),
                    ],
                )
            }),
            "\"MakerNotes:ISOSelected\": 400",
        ),
    ]);
}

/// A Leica JPEG whose maker-note entry says `size` bytes at `shift` bytes
/// past the end of the image, with the trailer that `trailer` makes from its
/// file offset.
fn leica_trailer(
    model: &str,
    shift: u32,
    size: u32,
    trailer: impl Fn(usize) -> Vec<u8>,
) -> Vec<u8> {
    let mut jpeg = jpeg_from("Leica Camera AG", model, &[], |_| vec![0xee; 4]);
    let end = jpeg.len();
    let entry = [&[0x7c, 0x92, 7, 0, 4, 0, 0, 0][..], &[0xee; 4]].concat();
    let at = jpeg.windows(12).position(|w| w == entry).expect("0x927c");
    // (the TIFF data starts at byte 12 of the file)
    let offset = u32::try_from(end).unwrap() - 12 + shift;
    jpeg[at + 4..at + 12].copy_from_slice(&u32s(&[size, offset]));
    jpeg.extend(trailer(end));
    jpeg
}

/// A Leica6 trailer for file offset `start`, with `gap` between its IFD and
/// the values, whose offsets are too small by `fix`.
fn leica6(start: usize, gap: &[u8], fix: usize, entries: &[Entry]) -> Vec<u8> {
    let mut dir = ifd(start + 8 + gap.len() - fix, entries);
    let values = 2 + 12 * entries.len() + 4;
    dir.splice(values..values, gap.iter().copied());
    [b"LEICA\0\x02\xff", &dir[..]].concat()
}

// The trailer of the S2 and M: read at SOS when the entry points to it, else
// at EOI, with its offsets corrected by what each model writes before the
// values.
#[test]
fn leica_trailers_match_perl() {
    let lens = |len: usize| {
        let mut name = b"Summarit-S 1:2.5/70 ASPH. CS".to_vec();
        name.resize(len, 0);
        (0x303, 2, name)
    };
    let s2 = |gap: &[u8], fix: usize| {
        let entries = [lens(60), (0x300, 7, b"\xff\xd8\xff\xdbpreview".to_vec())];
        leica_trailer("S2", 0, 500, |start| {
            let mut t = leica6(start, gap, fix, &entries);
            t.resize(500, 0);
            t
        })
    };
    let m = |gap: &[u8], lens_len: usize| {
        leica_trailer("LEICA M (Typ 240)", 0, 300, |start| {
            let mut t = leica6(start, gap, 0, &[lens(lens_len)]);
            t.resize(300, 0);
            t
        })
    };
    let at = |shift: u32, size: u32, junk: &'static [u8]| {
        leica_trailer("S2", shift, size, move |start| {
            [junk, &leica6(start + junk.len(), b"", 0, &[lens(60)])].concat()
        })
    };
    let mut two_scans = leica_trailer("S2", 5000, 60, |start| {
        leica6(start + 4, b"", 0, &[lens(60)])
    });
    let eoi = two_scans.windows(4).position(|w| w == b"\0\x02\xff\xd9");
    let eoi = eoi.expect("EOI") + 2;
    two_scans.splice(eoi..eoi, *b"\xff\xda\0\x02");
    let name = "\"MakerNotes:LensType\": \"Summarit-S 1:2.5/70 ASPH. CS\"";
    let fixed = |n: i32| format!("Possibly incorrect maker notes offsets (fixed by {n})\"");
    let big_endian = leica_trailer("S2", 0, 40, |start| {
        let value = u32::try_from(start + 26).unwrap().to_be_bytes();
        [
            &b"LEICA\0\x02\xff\0\x01\x03\x03\0\x02\0\0\0\x0a"[..],
            &value,
            &[0; 4],
            b"Summarit \0",
            &[0; 4],
        ]
        .concat()
    });
    let cases = [
        ("S2", s2(b"", 0), name.to_string()),
        ("S2 with 282 zeros", s2(&[0; 282], 0), name.to_string()),
        ("S2 with 100 zeros", s2(&[0; 100], 0), fixed(-100)),
        ("S2 with small offsets", s2(b"", 10), fixed(10)),
        ("M", m(&[0xee; 114], 60), name.to_string()),
        ("M without garbage", m(b"", 60), "fixed by ".to_string()),
        (
            "M with a short lens",
            m(&[0xee; 114], 29),
            "MakerNotes:LensType".to_string(),
        ),
        (
            "wrong entry offset",
            at(20, 60, b""),
            "Invalid Leica MakerNote offset".to_string(),
        ),
        ("entry past the end", at(5000, 60, b""), name.to_string()),
        ("two scans", two_scans, name.to_string()),
        ("junk before", at(5000, 60, b"LEICA junk"), name.to_string()),
        (
            "junk at the entry",
            at(0, 60, b"junk"),
            "Invalid Leica MakerNote offset".to_string(),
        ),
        (
            "big-endian",
            big_endian,
            "\"MakerNotes:LensType\": \"Summarit\"".to_string(),
        ),
        (
            "no trailer",
            leica_trailer("S2", 0, 60, |_| Vec::new()),
            "[minor] Error reading Leica MakerNote trailer".to_string(),
        ),
        (
            "another trailer",
            leica_trailer("S2", 0, 60, |_| vec![b'x'; 90]),
            "[minor] Invalid Leica MakerNote offset".to_string(),
        ),
        // (no trailer state is left for the next file)
        (
            "no maker notes",
            jpeg_from("Leica Camera AG", "S2", &[], |_| Vec::new()),
            "\"EXIF:Model\": \"S2\"".to_string(),
        ),
    ];
    let cases = cases
        .each_ref()
        .map(|(name, file, expected)| (*name, file.clone(), expected.as_str()));
    check_files(&cases);
}

// At EOI, ProcessJPEG calls ProcessLeicaTrailer without loading Panasonic.pm,
// so ExifTool dies in a JPEG without SOS unless an earlier file loaded it.
#[test]
fn a_leica_trailer_without_sos_is_unsupported() {
    let mut jpeg = leica_trailer("S2", 0, 60, |_| Vec::new());
    let sos = jpeg.len() - 6;
    assert_eq!(jpeg.drain(sos..sos + 4).as_slice(), b"\xff\xda\0\x02");
    let dir = Scratch::new();
    let file = dir.write("no_sos.jpg", &jpeg);
    let file = file.to_str().expect("UTF-8").as_bytes();
    let args: [&[u8]; 5] = [b"-j", b"-struct", b"-G", b"-all", file];
    let error = crate::json::exiftool_main(&args).expect_err("an error");
    assert!(error.to_string().contains("without SOS"), "{error}");
}

// A PreviewImage whose offset is from the start of the trailer, which
// ChangeBase corrects: requested, so ExifTool reads it from there.
#[test]
fn a_leica_trailer_preview_is_read_at_the_changed_base() {
    let preview = b"\xff\xd8\xff\xdbpreview";
    let jpeg = leica_trailer("S2", 0, 250, |start| {
        let lens = (0x303, 2, vec![b'x'; 60]);
        let mut t = leica6(start, b"", 0, &[lens, (0x300, 7, preview.to_vec())]);
        // (as a file offset it is before the trailer, so outside the data)
        let at = t.len() - preview.len();
        assert!(at < start);
        t[30..34].copy_from_slice(&u32s(&[u32::try_from(at).unwrap()]));
        t.resize(250, 0);
        t
    });
    let dir = Scratch::new();
    let file = dir.write("preview.jpg", &jpeg);
    let file = file.to_str().expect("UTF-8");
    let request = "RequestTags=PreviewImage";
    let out = check_commands(&[["-j", "-struct", "-G", "-all", "-api", request, file]
        .map(String::from)
        .into()]);
    assert!(
        out.contains("\"MakerNotes:PreviewImage\": \"(Binary data 11 bytes"),
        "{out}"
    );
}

// Leica6's PreviewImage outside the Exif segment.
#[test]
fn leica_preview_outside_exif_matches_perl() {
    let outside = |model: &str| {
        jpeg_from("Leica Camera AG", model, &[], |start| {
            let mut t = leica6(start, b"", 0, &[(0x300, 7, vec![0; 8])]);
            // 5,000 bytes at offset 60,000
            t[14..22].copy_from_slice(&u32s(&[5000, 60000]));
            t
        })
    };
    check_files(&[
        (
            "M Typ 262",
            outside("LEICA M (Typ 262)"),
            "\"MakerNotes:PreviewImage\": \"(Binary data 5000 bytes, use -b option to extract)\"",
        ),
        (
            "S2",
            outside("S2"),
            "\"MakerNotes:PreviewImage\": \"(Binary data 5000 bytes, use -b option to extract)\"",
        ),
    ]);
}
