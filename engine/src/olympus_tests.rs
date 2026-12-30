//! Olympus.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes hold the values corpus files don't, read by both and compared.

use crate::icc_profile_tests::{check_session, Scratch};
use crate::replay::tests::repo;
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

const MAKE: &str = "OLYMPUS IMAGING CORP.";

/// A MakerNoteOlympus JPEG ("OLYMP\0", offsets from the start of the TIFF
/// data) with these Olympus::Main entries.
fn old_jpeg(model: &str, entries: &[Entry]) -> Vec<u8> {
    jpeg_from("OLYMPUS OPTICAL CO.,LTD", model, &[], |start| {
        [b"OLYMP\0\x01\0", &ifd(start + 8, entries)[..]].concat()
    })
}

/// A maker note with `header` and offsets from its own start: Olympus::Main
/// holds `main`, then a pointer to each of `subs` in the format given.
fn note(header: &[u8], main: &[Entry], subs: &[(u16, u16, &[Entry])]) -> Vec<u8> {
    let with_pointers = |starts: &[usize]| {
        let mut entries = main.to_vec();
        for ((tag, format, _), start) in subs.iter().zip(starts) {
            entries.push((*tag, *format, u32s(&[*start as u32])));
        }
        entries.sort_by_key(|e| e.0);
        [header, &ifd(header.len(), &entries)].concat()
    };
    let mut starts = vec![with_pointers(&vec![0; subs.len()]).len()];
    let mut dirs = Vec::new();
    for (_, _, entries) in subs {
        let start = *starts.last().unwrap();
        let dir = ifd(start, entries);
        starts.push(start + dir.len());
        dirs.extend(dir);
    }
    [with_pointers(&starts), dirs].concat()
}

/// A MakerNoteOlympus2 JPEG with one sub-IFD.
fn new_jpeg(model: &str, exif: &[Entry], sub: u16, entries: &[Entry]) -> Vec<u8> {
    let note = note(b"OLYMPUS\0II\x03\0", &[], &[(sub, 13, entries)]);
    jpeg_from(MAKE, model, exif, |_| note.clone())
}

fn i16s(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn i32s(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn text(s: &str) -> Vec<u8> {
    [s.as_bytes(), b"\0"].concat()
}

// Olympus::Main tags whose conversions are hand ports, and Quality for the
// camera types it reads differently.
#[test]
fn main_tags_match_perl() {
    let main = |entries: &[Entry]| old_jpeg("C-1", entries);
    let quality = |camera_type: &str, value: u16| {
        main(&[(0x201, 3, u16s(&[value])), (0x207, 2, text(camera_type))])
    };
    check_files(&[
        (
            "panorama",
            main(&[(0x200, 4, u32s(&[3, 2, 1]))]),
            "Panorama, Sequence: 2, Panorama: Left to Right",
        ),
        (
            "unknown mode",
            main(&[(0x200, 4, u32s(&[7, 0, 9]))]),
            "Unknown (7), Sequence: 0, Panorama: Unknown (9)",
        ),
        (
            "quality",
            quality("SX756", 1),
            "\"MakerNotes:Quality\": \"HQ (Normal)\"",
        ),
        (
            "quality of an SX151",
            quality("SX151 ", 1),
            "\"MakerNotes:Quality\": \"SQ (Low)\"",
        ),
        (
            "quality of a D4322",
            quality("D4322", 2),
            "\"MakerNotes:Quality\": \"SHQ (Fine)\"",
        ),
        (
            "unknown quality",
            quality("SR84", 0),
            "\"MakerNotes:Quality\": \"Unknown (0)\"",
        ),
        (
            "zoom and balance",
            main(&[
                (0x204, 5, u32s(&[2, 1])),
                (0x1017, 3, u16s(&[404, 64])),
                (0x1018, 3, u16s(&[256, 64])),
            ]),
            "\"MakerNotes:DigitalZoom\": 2.0",
        ),
    ]);
}

// ProcessAPP12 on Olympus::TextInfo, which is part of the maker note's data.
#[test]
fn text_info_matches_perl() {
    let info = |s: &str| old_jpeg("C-1", &[(0x208, 7, s.as_bytes().to_vec())]);
    check_files(&[
        (
            "text info",
            info("[pictureInfo] Resolution=1 [Camera Info] Type=SR84 Other=x y "),
            "\"MakerNotes:Resolution\": 1",
        ),
        ("short text", info("A=1"), "\"MakerNotes:TagA\": 1"),
        ("no pairs", info("nothing here"), "\"EXIF:Model\": \"C-1\""),
    ]);
}

// The three headers of @MakerNotes::Main for Olympus::Main, Epson's, the
// CAMER notes, and a sub-IFD as an "ifd", an int32u and a block of data.
#[test]
fn headers_and_subdirectories_match_perl() {
    let serial: &[Entry] = &[(0x101, 2, text("BHX100123    "))];
    let expected = "\"MakerNotes:SerialNumber\": \"BHX100123\"";
    let headers: [(&str, &[u8]); 2] = [
        ("OLYMPUS header", b"OLYMPUS\0II\x03\0"),
        ("OM SYSTEM header", b"OM SYSTEM\0\0\0II\x04\0"),
    ];
    for (name, header) in headers {
        for format in [13, 4] {
            let note = note(header, &[], &[(0x2010, format, serial)]);
            let file = jpeg_from("OM Digital Solutions", "OM-1", &[], |_| note.clone());
            check_files(&[(name, file, expected)]);
        }
    }
    // (its offsets are from the start of the TIFF data, so none are needed)
    let version: Entry = (0, 7, b"0100".to_vec());
    let block = old_jpeg("E-1", &[(0x2010, 7, ifd(0, &[version]))]);
    let special: Entry = (0x200, 4, u32s(&[0, 0, 0]));
    let old_header = |make: &str, header: &'static [u8]| {
        jpeg_from(make, "Other", &[], |start| {
            [header, &ifd(start + 8, std::slice::from_ref(&special))].concat()
        })
    };
    let normal = "\"MakerNotes:SpecialMode\": \"Normal, Sequence: 0, Panorama: (none)\"";
    check_files(&[
        ("block", block, "\"MakerNotes:EquipmentVersion\": \"0100\""),
        (
            "EPSON header",
            old_header("SEIKO EPSON CORP.", b"EPSON\0\x01\0"),
            normal,
        ),
        (
            "CAMER header",
            old_header("PENTAX Corporation", b"CAMER\0\x01\0"),
            normal,
        ),
    ]);
}

// Olympus::Equipment's hand ports, and Composite ExtenderStatus, which reads
// the lens name printed and the aperture.
#[test]
fn equipment_matches_perl() {
    // Olympus Zuiko Digital 14-54mm F2.8-3.5, with an extender
    let equipment = |extender: u8, apex: &[u32]| {
        new_jpeg(
            "E-1",
            &[(0x9205, 5, u32s(apex))],
            0x2010,
            &[
                (0x104, 4, u32s(&[0x1010])),
                (0x201, 1, vec![0, 0, 5, 0, 0, 0]),
                (0x204, 4, u32s(&[0x12])),
                (0x301, 1, vec![0, 0, extender, 0, 0, 0]),
            ],
        )
    };
    check_files(&[
        (
            "no extender",
            equipment(0, &[3, 1]),
            "\"Composite:ExtenderStatus\": \"Not attached\"",
        ),
        (
            "other extender",
            equipment(0x10, &[3, 1]),
            "\"Composite:ExtenderStatus\": \"Attached\"",
        ),
        (
            "attached extender",
            equipment(4, &[6, 1]),
            "\"Composite:ExtenderStatus\": \"Attached\"",
        ),
        (
            "removed extender",
            equipment(4, &[1, 1]),
            "\"Composite:ExtenderStatus\": \"Removed\"",
        ),
        (
            "firmware",
            equipment(0, &[3, 1]),
            "\"MakerNotes:BodyFirmwareVersion\": 1.010",
        ),
    ]);
}

// PrintLensID loads Canon.pm to match a lens to its focal lengths, which
// changes the order of the Composite tags in the files after it.
#[test]
fn lens_id_loads_canon_like_perl() {
    let image = |name: &str| repo().join("third-party/exiftool/t/images").join(name);
    let out = check_session(&[image("OlympusE1.jpg"), image("Olympus.jpg")], "-all");
    assert!(
        out.contains("\"Composite:LensID\": \"Olympus Zuiko Digital 14-54mm F2.8-3.5\""),
        "{out}"
    );
}

// Olympus::CameraSettings's hand ports, and Relist.
#[test]
fn camera_settings_match_perl() {
    let settings = |model: &str, entries: &[Entry]| new_jpeg(model, &[], 0x2020, entries);
    let gradation = |values: &[i16]| settings("E-M1", &[(0x50f, 8, i16s(values))]);
    check_files(&[
        (
            "AF areas",
            settings("E-1", &[(0x304, 4, u32s(&[0x3679_4285, 0, 0x0102_0304]))]),
            "\"MakerNotes:AFAreas\": \"Left (54,121)-(66,133), (1,2)-(3,4)\"",
        ),
        (
            "no AF areas",
            settings("E-1", &[(0x304, 4, u32s(&[0, 0]))]),
            "\"MakerNotes:AFAreas\": \"none\"",
        ),
        (
            "AF point",
            settings("E-3", &[(0x305, 10, i32s(&[0, 0, 1, 2, 1, 2, 1, 4, 3, 4]))]),
            "\"MakerNotes:AFPointSelected\": \"(50%,50%) (25%,75%)\"",
        ),
        (
            "undefined AF point",
            settings("E-3", &[(0x305, 10, i32s(&[0; 10]))]),
            "\"MakerNotes:AFPointSelected\": \"n/a\"",
        ),
        (
            "flash",
            settings(
                "E-3",
                &[
                    (0x405, 10, i32s(&[1, 3, 0, 0, 0, 0])),
                    (0x406, 10, i32s(&[1, 2, 1, 2, 1, 1])),
                ],
            ),
            "\"MakerNotes:FlashIntensity\": \"0.3333333333 undef undef\"",
        ),
        (
            "saturation of an E-1",
            settings("E-1", &[(0x503, 8, i16s(&[2, 0, 4]))]),
            "\"MakerNotes:CustomSaturation\": \"CS2 (min CS0, max CS4)\"",
        ),
        (
            "saturation and contrast",
            settings(
                "E-3",
                &[
                    (0x503, 8, i16s(&[0, -2, 2])),
                    (0x505, 8, i16s(&[1, -2, 2])),
                    (0x506, 8, i16s(&[-1, -2, 2])),
                ],
            ),
            "\"MakerNotes:ContrastSetting\": \"1 (min -2, max 2)\"",
        ),
        (
            "gradation of three values",
            gradation(&[-1, -1, 1]),
            "\"MakerNotes:Gradation\": \"Low Key\"",
        ),
        (
            "gradation of four values",
            gradation(&[0, -1, 1, 1]),
            "\"MakerNotes:Gradation\": \"Normal; Auto-Override\"",
        ),
        (
            "unknown gradation",
            gradation(&[5, -1]),
            "\"MakerNotes:Gradation\": \"Unknown (5 -1)\"",
        ),
        (
            "drive mode",
            settings("E-3", &[(0x600, 3, u16s(&[5, 2, 3]))]),
            "\"MakerNotes:DriveMode\": \"AE+WB Bracketing, Shot 2\"",
        ),
        (
            "newer drive mode",
            settings("E-M1MarkII", &[(0x600, 3, u16s(&[1, 0, 0, 0, 2, 0x12]))]),
            "\"MakerNotes:DriveMode\": \"Sequential L; Anti-shock\"",
        ),
        (
            "panorama",
            settings("E-3", &[(0x601, 3, u16s(&[2, 3]))]),
            "\"MakerNotes:PanoramaMode\": \"Right to Left, Shot 3\"",
        ),
        (
            "stacked image",
            settings("E-M1", &[(0x804, 4, u32s(&[9, 15]))]),
            "\"MakerNotes:StackedImage\": \"Focus-stacked (15 images)\"",
        ),
        (
            "unknown stacked image",
            settings("E-M1", &[(0x804, 4, u32s(&[77, 15]))]),
            "\"MakerNotes:StackedImage\": \"Unknown (77 15)\"",
        ),
        (
            "gauges",
            settings(
                "TG-1",
                &[
                    (0x901, 9, i32s(&[12, 39])),
                    (0x903, 8, i16s(&[-13, 1])),
                    (0x904, 8, i16s(&[25, 0])),
                ],
            ),
            "\"MakerNotes:ManometerReading\": \"1.2 m, 3.9 ft\"",
        ),
    ]);
}

// Olympus::FocusInfo's variants for the models its Conditions name.
#[test]
fn focus_info_matches_perl() {
    let entries = [
        (0x305, 5, u32s(&[1230, 10])),
        (0x308, 3, u16s(&[0x46])),
        (0x31b, 3, u16s(&[0x2911])),
        (0x328, 7, vec![7; 40]),
        (0x1209, 3, u16s(&[1, 64])),
        (0x1500, 8, i16s(&[534])),
        (0x1600, 7, vec![1; 48]),
    ];
    let focus = |model: &str| new_jpeg(model, &[], 0x2050, &entries);
    let cases = [
        "E-1", "E-3", "E-520", "E-620", "E-M1", "E-M5", "E-P1", "E-P2", "OM-1", "XZ-1",
    ]
    .map(|model| {
        (
            model,
            focus(model),
            "\"MakerNotes:ManualFlash\": \"On (1/64 strength)\"",
        )
    });
    check_files(&cases);
    check_files(&[(
        "infinity",
        new_jpeg(
            "E-3",
            &[],
            0x2050,
            &[
                (0x305, 5, u32s(&[0xffff_ffff, 1])),
                (0x1209, 3, u16s(&[0, 0])),
                (0x1500, 8, i16s(&[34, 0, 0])),
            ],
        ),
        "\"MakerNotes:SensorTemperature\": \"34 C\"",
    )]);
}

// ProcessORF on an ORF file, by either identifier, and ProcessTIFF on one
// named as a TIFF, which finds that it is an ORF.
#[test]
fn orf_files_match_perl() {
    let special: &[Entry] = &[(0x200, 4, u32s(&[0, 0, 0]))];
    let jpeg = old_jpeg("C-1", special);
    // the TIFF data between the JPEG's Exif header and its SOS segment
    let tiff = &jpeg[12..jpeg.len() - 6];
    let dir = Scratch::new();
    for (name, identifier) in [
        ("ro.orf", b"RO"),
        ("rs.orf", b"RS"),
        ("ro.ori", b"RO"),
        ("ro.tif", b"RO"),
        ("rs.tif", b"RS"),
        ("tiff.orf", b"*\0"),
    ] {
        let mut data = tiff.to_vec();
        data[2..4].copy_from_slice(identifier);
        let out = check_session(&[dir.write(name, &data)], "-all");
        for expected in [
            "\"File:FileType\": \"ORF\"",
            "\"MakerNotes:SpecialMode\": \"Normal, Sequence: 0, Panorama: (none)\"",
        ] {
            assert!(out.contains(expected), "{name}: {out}");
        }
    }
}

// Composite ZoomedPreviewImage: ExtractImage from the two tags, in the file
// and past its end.
#[test]
fn zoomed_preview_matches_perl() {
    let zoomed = |start: u32, len: u32| {
        old_jpeg(
            "C-1",
            &[(0xf04, 4, u32s(&[start])), (0xf05, 4, u32s(&[len]))],
        )
    };
    check_files(&[
        (
            "in the file",
            zoomed(0, 20),
            "\"MakerNotes:ZoomedPreviewLength\": 20",
        ),
        (
            "past the end",
            zoomed(60000, 20),
            "\"MakerNotes:ZoomedPreviewLength\": 20",
        ),
        (
            "no length",
            zoomed(0, 0),
            "\"MakerNotes:ZoomedPreviewLength\": 0",
        ),
    ]);
}
