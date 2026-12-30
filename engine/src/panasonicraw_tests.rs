//! PanasonicRaw.pm ports against vendored ExifTool: small RW2, RWL and RAW
//! files, read by both and compared.

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::sony_tests::{ifd, jpeg_from, u16s, u32s, Entry};

/// ProcessTIFF's RW2/RWL signature.
const MAGIC: &[u8; 16] = b"\x88\xe7\x74\xd8\xf8\x25\x1d\x4d\x94\x7a\x6e\x77\x82\x2b\x5d\x6a";

/// A Panasonic raw file with these IFD0 entries, with `signature` before the
/// IFD.
fn raw(signature: &[u8], entries: &[Entry]) -> Vec<u8> {
    let start = 8 + signature.len();
    let header = [
        b"IIU\0",
        &u32s(&[u32::try_from(start).unwrap()])[..],
        signature,
    ];
    [&header.concat()[..], &ifd(start, entries)].concat()
}

fn text(s: &str) -> Vec<u8> {
    [s.as_bytes(), b"\0"].concat()
}

/// Read one file, and require each text in ExifTool's output.
fn check(name: &str, data: &[u8], expected: &[&str]) {
    let dir = Scratch::new();
    let out = check_session(&[dir.write(name, data)], "-all");
    for expected in expected {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

/// A Panasonic JPEG with maker notes.
fn jpeg() -> Vec<u8> {
    let exif: &[Entry] = &[(0x829a, 5, u32s(&[1, 60]))];
    jpeg_from("Panasonic", "DMC-GF1", exif, |start| {
        let lens: Entry = (0x51, 2, text("LUMIX G 20/F1.7"));
        [b"Panasonic\0\0\0", &ifd(start + 12, &[lens])[..]].concat()
    })
}

// ProcessTIFF's file types for identifier 0x55, by extension and signature,
// and ProcessRAW, which a .RAW file is tried as first. The sensor borders
// make the Composite image size.
#[test]
fn raw_file_types_match_perl() {
    let entries = [
        (4, 3, u16s(&[4])),
        (5, 3, u16s(&[8])),
        (6, 3, u16s(&[3004])),
        (7, 3, u16s(&[4008])),
        (0x10f, 2, text("Panasonic")),
        (0x110, 2, text("DMC-GF1")),
        (0x111, 4, u32s(&[0xffff_ffff])),
        (0x112, 3, u16s(&[6])),
        (0x117, 4, u32s(&[0])),
        (0x118, 4, u32s(&[2048])),
        (0x13b, 2, text("Someone   ")),
    ];
    for (name, signature, file_type) in [
        ("a.rw2", &MAGIC[..], "RW2"),
        ("a.rwl", MAGIC, "RWL"),
        ("a.raw", MAGIC, "RW2"),
        ("a.tif", MAGIC, "RW2"),
        ("b.rw2", b"", "RAW"),
        ("b.raw", b"", "RAW"),
        ("c.rw2", b"another signatur", "RAW"),
    ] {
        check(
            name,
            &raw(signature, &entries),
            &[
                &format!("\"File:FileType\": \"{file_type}\""),
                "\"EXIF:RawDataOffset\": 2048",
                "\"Composite:ImageSize\": \"4000x3000\"",
                "\"EXIF:Artist\": \"Someone\"",
            ],
        );
    }
}

#[test]
fn a_kyocera_raw_file_is_unsupported() {
    let mut data = vec![0; 200];
    data[0x19..0x20].copy_from_slice(b"ARECOYK");
    let dir = Scratch::new();
    let file = dir.write("contax.raw", &data);
    let file = file.to_str().expect("UTF-8").as_bytes();
    let args: [&[u8]; 5] = [b"-j", b"-struct", b"-G", b"-all", file];
    let error = crate::json::exiftool_main(&args).expect_err("an error");
    assert!(error.to_string().contains("Kyocera RAW"), "{error}");
}

// JpgFromRaw: its metadata, and the image itself, valid or not. The tags of
// the raw file's own IFD follow it, in the byte order and with the file type
// from before it.
#[test]
fn jpg_from_raw_matches_perl() {
    let file = |image: Vec<u8>| {
        raw(
            MAGIC,
            &[
                (0x17, 3, u16s(&[200])),
                (0x2e, 7, image),
                (0x110, 2, text("DMC-GF1")),
                (0x118, 4, u32s(&[2048])),
            ],
        )
    };
    let image = "\"EXIF:JpgFromRaw\": \"(Binary data";
    let offset = "\"EXIF:RawDataOffset\": 2048";
    check(
        "a.rw2",
        &file(jpeg()),
        &[
            "\"MakerNotes:LensType\": \"LUMIX G 20/F1.7\"",
            "\"EXIF:ExposureTime\": \"1/60\"",
            image,
            offset,
        ],
    );
    let big_endian = [
        &b"\xff\xd8\xff\xe1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0"[..],
        b"\0\0\0\0\xff\xda\0\x02\xff\xd9",
    ]
    .concat();
    check("big.rw2", &file(big_endian), &[image, offset]);
    check(
        "bad.rw2",
        &file(b"not a JPEG image".to_vec()),
        &[image, offset],
    );
    check("none.rw2", &file(b"none\0".to_vec()), &[offset]);
    // the image requested, which must be a JPEG then
    let dir = Scratch::new();
    let request = "RequestTags=JpgFromRaw";
    let commands: Vec<Vec<String>> = [
        dir.write("a.rw2", &file(jpeg())),
        dir.write("bad.rw2", &file(b"not a JPEG image".to_vec())),
    ]
    .iter()
    .map(|f| {
        let f = f.to_str().expect("UTF-8");
        ["-j", "-struct", "-G", "-all", "-api", request, f]
            .map(String::from)
            .into()
    })
    .collect();
    let out = check_commands(&commands);
    assert!(
        out.contains("JpgFromRaw is not a valid JPEG image"),
        "{out}"
    );
}

// The Composite GPS tags, which BuildCompositeTags makes for each document:
// the raw file's own position, the JPEG's, both, and parts of one in each.
#[test]
fn gps_in_either_document_matches_perl() {
    let position = |degrees: u32| -> Vec<Entry> {
        vec![
            (1, 2, text("S")),
            (2, 5, u32s(&[degrees, 1, 30, 1, 0, 1])),
            (3, 2, text("E")),
            (4, 5, u32s(&[degrees, 1, 15, 1, 0, 1])),
            (5, 1, vec![1]),
            (6, 5, u32s(&[degrees, 2])),
            (7, 5, u32s(&[10, 1, 20, 1, 30, 1])),
            (0x1d, 2, text("2024:05:06")),
        ]
    };
    let whole = position(47);
    let refs: Vec<Entry> = whole.iter().filter(|e| e.0 % 2 == 1).cloned().collect();
    let values: Vec<Entry> = whole.iter().filter(|e| e.0 % 2 == 0).cloned().collect();
    // a raw file with these GPS tags of its own and in its JPEG
    let file = |own: &[Entry], embedded: &[Entry]| {
        let make: Entry = (0x10f, 2, text("Panasonic"));
        let ifd0 = |gps: usize| {
            let gps = u32s(&[u32::try_from(gps).unwrap()]);
            ifd(8, &[make.clone(), (0x8825, 4, gps)])
        };
        let gps = 8 + ifd0(0).len();
        let tiff = [b"II*\0\x08\0\0\0", &ifd0(gps)[..], &ifd(gps, embedded)].concat();
        let len = u16::try_from(tiff.len() + 8).unwrap().to_be_bytes();
        let image = [
            b"\xff\xd8\xff\xe1",
            &len[..],
            b"Exif\0\0",
            &tiff,
            b"\xff\xda\0\x02\xff\xd9",
        ]
        .concat();
        let entries = |gps: usize| {
            let gps = u32s(&[u32::try_from(gps).unwrap()]);
            [(0x2e, 7, image.clone()), (0x8825, 4, gps)]
        };
        let gps = raw(MAGIC, &entries(0)).len();
        [raw(MAGIC, &entries(gps)), ifd(gps, own)].concat()
    };
    let latitude =
        |degrees: u32| format!("\"Composite:GPSLatitude\": \"{degrees} deg 30' 0.00\\\" S\"");
    let none: &[Entry] = &[(0, 1, vec![2, 3, 0, 0])];
    check("own.rw2", &file(&whole, none), &[&latitude(47)]);
    check("embedded.rw2", &file(none, &whole), &[&latitude(47)]);
    check("both.rw2", &file(&position(12), &whole), &[&latitude(12)]);
    let version = "\"EXIF:GPSVersionID\"";
    check(
        "split.rw2",
        &file(&refs, &values),
        &["\"EXIF:GPSLatitude\""],
    );
    check("neither.rw2", &file(none, none), &[version]);
}

// DistortionInfo with the right checksums, wrong ones, and another size.
#[test]
fn distortion_info_matches_perl() {
    let info = |data: Vec<u8>| raw(MAGIC, &[(0x110, 2, text("DMC-GF1")), (0x119, 7, data)]);
    let scale = "\"PanasonicRaw:DistortionScale\": 1";
    let warning = |s: &str| format!("\"ExifTool:Warning\": \"[minor] {s}\"");
    check("a.rw2", &info(vec![0; 32]), &[scale]);
    let mut data = vec![0; 32];
    data[8] = 0x40;
    check(
        "checksum.rw2",
        &info(data),
        &[scale, &warning("Invalid DistortionInfo checksum")],
    );
    check(
        "short.rw2",
        &info(vec![0; 20]),
        &[scale, &warning("Invalid DistortionInfo")],
    );
}

// WBInfo and WBInfo2, and the CameraIFD, a TIFF whose offsets are from its
// own start and whose format codes 0x101 and 0x102 are read as int32u.
#[test]
fn subdirectories_match_perl() {
    let mut camera = ifd(
        8,
        &[
            (0x1102, 4, u32s(&[1])),
            (0x1201, 3, u16s(&[2])),
            (0x1202, 3, u16s(&[0x1010])),
            (0x1203, 3, u16s(&[28])),
            (0x1301, 8, u16s(&[1024])),
            (0x1302, 8, u16s(&[1536])),
            (0x1303, 8, u16s(&[1280])),
            (0x1305, 3, u16s(&[0])),
            (0x3300, 1, vec![13]),
        ],
    );
    camera[4..6].copy_from_slice(&u16s(&[0x101]));
    let camera = [b"II*\0\x08\0\0\0", &camera[..]].concat();
    let wb = u16s(&[2, 1, 300, 400, 3, 500, 600]);
    let wb2 = u16s(&[2, 1, 300, 256, 400, 3, 500, 256, 600]);
    let entries = [
        (0x13, 7, wb),
        (0x27, 7, wb2),
        (0x110, 2, text("DC-S9")),
        (0x118, 4, u32s(&[2048])),
        (0x11c, 3, u16s(&[300])),
        (0x120, 7, camera),
        (0x121, 4, u32s(&[65536])),
    ];
    check(
        "a.rw2",
        &raw(MAGIC, &entries),
        &[
            "\"PanasonicRaw:FlashFired\": \"Yes\"",
            "\"PanasonicRaw:ShutterSpeedValue\": \"1/64\"",
            "\"PanasonicRaw:WhiteBalanceSet\": \"Kelvin\"",
            "\"EXIF:Multishot\": \"Pixel Shift\"",
        ],
    );
}

// Values over ProcessExif's BINARY_DATA_LIMIT: a tag that isn't known isn't
// read, and an image that isn't flagged Binary is.
#[test]
fn large_values_match_perl() {
    let mut image = vec![0; 10 * 1024 * 1024 + 1];
    image[..4].copy_from_slice(b"\xff\xd8\xff\xdb");
    let entries = [
        (0x44, 7, image.clone()),
        (0x110, 2, text("DC-S9")),
        (0x127, 7, image.clone()),
    ];
    check(
        "a.rw2",
        &raw(MAGIC, &entries),
        &["\"EXIF:JpgFromRaw2\": \"(Binary data 10485761 bytes"],
    );
    // one of Exif.pm's flagged Binary, not read unless it is requested
    let tiff = [b"II*\0\x08\0\0\0", &ifd(8, &[(0x15b, 7, image)])[..]].concat();
    let dir = Scratch::new();
    let file = dir.write("a.tif", &tiff);
    let file = file.to_str().expect("UTF-8");
    let request = "RequestTags=JPEGTables";
    let commands: [Vec<String>; 2] = [
        ["-j", "-struct", "-G", "-all", file]
            .map(String::from)
            .into(),
        ["-j", "-struct", "-G", "-all", "-api", request, file]
            .map(String::from)
            .into(),
    ];
    let out = check_commands(&commands);
    let tag = "\"EXIF:JPEGTables\": \"(Binary data 10485761 bytes";
    assert_eq!(out.matches(tag).count(), 2, "{out}");
}
