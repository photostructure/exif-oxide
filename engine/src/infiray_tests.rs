//! InfiRay.pm's tables against vendored ExifTool: whole JPEG files with the
//! APP2 to APP9 segments that ProcessJPEG reads as InfiRay's only after the
//! APP2 one that says so.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::{literal, photostructure};
use crate::request_tests::{unsupported, vendored};
use crate::sony_tests::{check_files, jpeg_from};

type Segments = Vec<(u8, Vec<u8>)>;

/// Bytes that make small integers and ordinary floats.
fn fill(len: usize) -> Vec<u8> {
    (0..len).map(|i| [0, 0x40, 0x9c, 0x41][i % 4]).collect()
}

/// The APP2 segment, of this length.
fn version(len: usize) -> (u8, Vec<u8>) {
    let mut data = b"\x01\x02\x03\x04IJPEG\0".to_vec();
    data.extend((0..0x60).map(|i| i as u8));
    data.truncate(len);
    (0xe2, data)
}

/// `make`'s JPEG with these segments after its Exif segment.
fn jpeg_of(make: &str, segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let jpeg = jpeg_from(make, "P2", &[], |_| b"note".to_vec());
    let exif_end = 4 + usize::from(u16::from_be_bytes([jpeg[4], jpeg[5]]));
    let mut out = jpeg[..exif_end].to_vec();
    for (marker, data) in segments {
        out.extend([0xff, *marker]);
        out.extend((data.len() as u16 + 2).to_be_bytes());
        out.extend(data);
    }
    out.extend(&jpeg[exif_end..]);
    out
}

const ALL: [(u8, usize, &str); 6] = [
    (0xe4, 120, "\"APP4:FactStatusTempMap\": "),
    (0xe5, 38, "\"APP5:TempMeasureCount\": "),
    (0xe6, 129, "\"APP6:FusionIntensity\": "),
    (0xe7, 32, "\"APP7:DeviceTemp\": "),
    (0xe8, 32, "\"APP8:ChromaBarMin\": "),
    (0xe9, 768, "\"APP9:VisibleFocalLength\": "),
];

// Each segment at the shortest length that ProcessJPEG reads, one byte
// shorter, and longer; without the APP2 segment or before it.
#[test]
fn segments_match_perl() {
    let mut cases = Vec::new();
    let make = "\"EXIF:Make\": \"Canon\"";
    for (marker, len, last) in ALL {
        let seg = |len: usize| (marker, fill(len));
        let mut case = |name: &str, segments: Segments, expected| {
            cases.push((format!("{marker:x} {name}"), jpeg_with(&segments), expected));
        };
        case("shortest", vec![version(0x50), seg(len)], last);
        case("shorter", vec![version(0x50), seg(len - 1)], make);
        case("longer", vec![version(0x50), seg(len + 77)], last);
        case("alone", vec![seg(len)], make);
        case("before", vec![seg(len), version(0x50)], make);
        case("twice", vec![version(0x50), seg(len), seg(len + 9)], last);
        let odd: Vec<u8> = (0..len).map(|i| (i * 37 + 200) as u8).collect();
        case("other values", vec![version(0x50), (marker, odd)], last);
        let set = [0xff, 0x7f, 0x80].map(|b| (marker, vec![b; len]));
        case("limits", [&[version(0x50)], &set[..]].concat(), last);
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, data, expected)| (&name[..], data.clone(), *expected))
        .collect();
    check_files(&cases);
}

// The APP2 segment cut short, and what is almost one.
#[test]
fn versions_match_perl() {
    let mut cases = vec![
        (
            "whole",
            jpeg_with(&[version(0x60)]),
            "\"APP2:IJPEGVersion\": \"1 2 3 4\"",
        ),
        (
            "wrong name",
            jpeg_with(&[(0xe2, b"\x01\x02\x03\x04IJPEGs".to_vec())]),
            "\"EXIF:Make\"",
        ),
        (
            "newline",
            jpeg_with(&[(0xe2, b"\n\n\n\nIJPEG\0".to_vec())]),
            "\"APP2:IJPEGVersion\": \"10 10 10 10\"",
        ),
    ];
    for len in [10, 12, 13, 0x12, 0x27, 0x28, 0x37, 0x4b, 0x4f] {
        cases.push(("cut", jpeg_with(&[version(len)]), "\"APP2:IJPEGVersion\""));
    }
    let names: Vec<String> = (0..cases.len()).map(|i| format!("{i}")).collect();
    let cases: Vec<_> = cases
        .into_iter()
        .zip(&names)
        .map(|((_, data, expected), name)| (&name[..], data, expected))
        .collect();
    check_files(&cases);
}

// The image data of APP3, in one segment and in several, which other APP3
// segments can come between; and what another branch then finds left of it.
#[test]
fn imaging_data_matches_perl() {
    let app3 = |data: &[u8]| (0xe3, data.to_vec());
    let image = |segments: &[(u8, Vec<u8>)]| {
        let mut all = vec![version(0x50)];
        all.extend_from_slice(segments);
        jpeg_with(&all)
    };
    let jps = app3(b"_JPSJPS_\0\x04\x10\x02\x05\x01\0\0");
    let left = [app3(b"HDR_RI a=1~\0"), jps];
    let hdr = |data: &[u8]| (0xeb, [b"HDR_RI ", data].concat());
    check_files(&[
        (
            "one",
            image(&[app3(b"0123456789")]),
            "\"APP3:ImagingData\": \"(Binary data 10 bytes",
        ),
        (
            "three",
            image(&[app3(b"0123"), app3(b"456"), app3(b"78")]),
            "\"APP3:ImagingData\": \"(Binary data 9 bytes",
        ),
        (
            "a jpeg",
            image(&[app3(b"\xff\xd8\xff\xdbab")]),
            "\"APP3:ImagingData\": \"(Binary data 6 bytes",
        ),
        (
            "apart",
            image(&[app3(b"0123"), version(0x50), app3(b"456")]),
            "\"APP3:ImagingData\": \"(Binary data ",
        ),
        ("empty", image(&[app3(b"")]), "\"APP2:IJPEGVersion\""),
        (
            "left for JPEG-HDR",
            image(&[left[0].clone(), left[1].clone(), hdr(b"b=2~\0image")]),
            "\"APP11:RatioImage\": \"(Binary data 5 bytes",
        ),
        (
            "left with an early mark",
            image(&[
                app3(b"abc~\0defgh, x=12345, y=6"),
                left[1].clone(),
                hdr(b"~\0i"),
            ]),
            "\"APP11:RatioImage\"",
        ),
    ]);
    // (too little data for JPEG-HDR's header: Perl warns on stderr)
    let dir = Scratch::new();
    let short = image(&[app3(b"~\0"), left[1].clone(), hdr(b"~\0")]);
    let cause = unsupported_cause(&dir.write("short.jpg", &short));
    assert!(cause.contains("without its header"), "{cause}");
}

// Segments that another branch claims first, in an InfiRay file; and a DJI
// camera's file with the APP2 segment, whose APP5 data is then read as
// InfiRay's by JPEG::Main's Conditions.
#[test]
fn other_segments_match_perl() {
    let long = |start: &[u8]| {
        let mut data = start.to_vec();
        data.extend(fill(800));
        data
    };
    let infiray = |segments: &[(u8, Vec<u8>)]| {
        let mut all = vec![version(0x50)];
        all.extend_from_slice(segments);
        all
    };
    let spiff = [
        (0xe8, long(b"SPIFF\0")[..32].to_vec()),
        (0xe8, long(b"SPIFF\0")),
    ];
    let seal = [(0xe8, long(b"SEAL\0")), (0xe9, long(b"SEAL\0"))];
    let mut cases = vec![
        (
            "spiff",
            jpeg_with(&infiray(&spiff)),
            "\"APP8:SPIFFVersion\"",
        ),
        (
            "seal",
            jpeg_with(&infiray(&seal)),
            "\"APP9:IRSensorManufacturer\": \"SEAL\"",
        ),
        (
            "dtat",
            jpeg_with(&infiray(&[(0xe6, long(b"DTAT\0\0x{"))])),
            "\"APP6:MixMode\": 68",
        ),
        (
            "ssuniqueid",
            jpeg_with(&infiray(&[(0xe5, b"ssuniqueid\0ab".to_vec())])),
            "\"MakerNotes:UniqueID\": 6162",
        ),
        (
            "preview",
            jpeg_with(&infiray(&[
                (0xe4, b"abcd".to_vec()),
                (0xe5, b"efg".to_vec()),
            ])),
            "\"APP2:IJPEGVersion\"",
        ),
    ];
    let thermal = [
        (0xe3, b"0123".to_vec()),
        (0xe4, long(b"\xaa\x55\x12\x06")),
        (0xe4, long(b"abcd")),
        (0xe5, long(b"")),
        (0xe5, b"short".to_vec()),
        (0xe6, long(b"")),
    ];
    let dji = |segments: &[(u8, Vec<u8>)]| jpeg_of("DJI", segments);
    cases.push(("dji", dji(&infiray(&thermal)), "\"APP5:Humidity\""));
    cases.push(("dji alone", dji(&thermal), "\"APP5:ThermalCalibration\""));
    check_files(&cases);
    // (without the APP2 segment, or too short for InfiRay, it is SEAL's)
    let dir = Scratch::new();
    let short = infiray(&[(0xe8, b"SEAL\0".to_vec())]);
    for segments in [&seal[..1], &seal[1..], &short] {
        let file = dir.write("seal.jpg", &jpeg_with(segments));
        assert!(unsupported_cause(&file).contains("SEAL"));
    }
}

// ExifTool's own sample, before and after another file that has the same
// segments without the APP2 one. (PhotoStructure's command looks up the place
// of its GPS position.)
#[test]
fn sample_file_reads_like_perl() {
    let sample = PathBuf::from(vendored("InfiRay.jpg"));
    let segments = ALL.map(|(marker, len, _)| (marker, fill(len)));
    let dir = Scratch::new();
    let other = dir.write("other.jpg", &jpeg_with(&segments));
    let whole = [&[version(0x50)], &segments[..]].concat();
    let whole = dir.write("whole.jpg", &jpeg_with(&whole));
    let mut commands = vec![literal(&sample)];
    commands.extend(
        [&other, &whole]
            .map(|f| [literal(f), photostructure(f)])
            .concat(),
    );
    check_commands(&commands);
    check_commands(&commands.into_iter().rev().collect::<Vec<_>>());
    let cause = unsupported(&photostructure(&sample));
    assert!(cause.starts_with("Geolocation.dat lookup"), "{cause}");
}
