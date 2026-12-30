//! Pentax.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes and APP7 segments hold the values corpus files don't, read by both
//! and compared.

use crate::flashpix_tests::jpeg_in;
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A MakerNotePentax5 JPEG (offsets are from the note's start) with these
/// Pentax::Main entries.
fn pentax(model: &str, entries: &[Entry]) -> Vec<u8> {
    let header = b"PENTAX \0II";
    let note = [&header[..], &ifd(header.len(), entries)].concat();
    jpeg_from("PENTAX", model, &[], |_| note.clone())
}

// Pentax::Main tags whose conversions are anonymous subs.
#[test]
fn main_tags_match_perl() {
    let k5 = |entry: Entry| pentax("PENTAX K-5", &[entry]);
    let bracket = |values: &[u16]| k5((0x18, 3, u16s(values)));
    let clarity = |values: [u8; 2]| k5((0x96, 6, values.to_vec()));
    let daylight = |value: &[u8]| k5((0x53, 7, value.to_vec()));
    let firmware = |value: &[u8]| k5((0x28, 7, value.to_vec()));
    let meter = |value: &[u8]| k5((0x209, 7, value.to_vec()));
    let note = |name: &str, value: &str| format!("\"MakerNotes:{name}\": {value}");
    let files: Vec<(&str, Vec<u8>, String)> = vec![
        ("third steps", bracket(&[1]), note("AutoBracketing", "0.3")),
        ("half steps", bracket(&[10, 0]), {
            note("AutoBracketing", "\"0.5 EV, No Extended Bracket\"")
        }),
        ("no step", bracket(&[0, 0x102]), {
            note("AutoBracketing", "\"0 EV, WB-BA+2\"")
        }),
        ("fraction", bracket(&[0x2002, 0x701]), {
            note("AutoBracketing", "\"2/3 EV, HighLowKey+1\"")
        }),
        ("unknown bracket", bracket(&[0x1001, 0x803]), {
            note("AutoBracketing", "\"1/2 EV, Unknown(8)+3\"")
        }),
        ("shots", k5((0x92, 3, u16s(&[2, 10]))), {
            note("IntervalShooting", "\"Shot 2 of 10\"")
        }),
        ("one shot", k5((0x92, 3, u16s(&[2]))), {
            note("IntervalShooting", "2")
        }),
        ("clarity", clarity([1, 3]), note("ClarityControl", "\"+3\"")),
        (
            "less clarity",
            clarity([1, 0xfe]),
            note("ClarityControl", "-2"),
        ),
        ("no clarity", clarity([1, 0]), note("ClarityControl", "0")),
        ("other clarity", clarity([2, 1]), {
            note("ClarityControl", "\"Unknown (2 1)\"")
        }),
        ("colors", daylight(&[0xba, 0xc6, 0, 0xf1]), {
            note("ColorTempDaylight", "\"5376 +1 -1\"")
        }),
        ("no shifts", daylight(&[0xba, 0xc6, 0, 0]), {
            note("ColorTempDaylight", "\"5376  0  0\"")
        }),
        ("short colors", daylight(b"1 0"), {
            note("ColorTempDaylight", "\"1  0\"")
        }),
        ("firmware", firmware(&[0xfe, 0xf5, 0xff, 0xff]), {
            note("CPUFirmwareVersion", "\"1.10.00.00\"")
        }),
        ("text firmware", firmware(b"1 2"), {
            note("CPUFirmwareVersion", "1.2")
        }),
        ("segments", meter(&[255, 0, 48, 81, 100]), {
            note("AEMeteringSegments", "\"n/a 0 0.0 4.1 6.5\"")
        }),
    ];
    let files: Vec<(&str, Vec<u8>, &str)> = files
        .iter()
        .map(|(name, file, expected)| (*name, file.clone(), &expected[..]))
        .collect();
    check_files(&files);
}

// LensRec's LensType, through %pentaxLensTypes' OTHER sub: the series it
// tries in turn.
#[test]
fn lens_types_match_perl() {
    let lens =
        |series: u8, model: u8| pentax("PENTAX *ist D", &[(0x3f, 1, vec![series, model, 0])]);
    check_files(&[
        (
            "series 7 as 4",
            lens(4, 217),
            "smc PENTAX-DA 50-200mm F4-5.6 ED WR (4 217)",
        ),
        (
            "series 8 as 7",
            lens(7, 18),
            "Sigma 8-16mm F4.5-5.6 DC HSM ? (7 18)",
        ),
        ("series 13 as 11", lens(11, 18), " ? (11 18)"),
        ("series 11 as 13", lens(13, 4), " ? (13 4)"),
        ("in neither", lens(13, 200), "\"Unknown (13 200)\""),
        // (8 199 but not 7 199)
        ("series 8 as 4", lens(4, 199), " ? (4 199)"),
        ("in no series", lens(4, 100), "\"Unknown (4 100)\""),
    ]);
}

// FilterInfo's filters: their names and settings, an unknown filter, unknown
// settings, and settings of 0.
#[test]
fn digital_filters_match_perl() {
    let filters = |filters: &[[u8; 17]]| {
        let mut info = vec![0; 5];
        info.extend(filters.concat());
        info.resize(0x159, 0);
        pentax("PENTAX K-5", &[(0x22a, 7, info)])
    };
    let filter = |values: &[u8]| {
        let mut filter = [0; 17];
        filter[..values.len()].copy_from_slice(values);
        filter
    };
    check_files(&[
        (
            "settings",
            filters(&[filter(&[1, 1, 0xfd, 2, 3, 3, 0]), filter(&[2, 6, 2, 7, 1])]),
            "[\"Base Parameter Adjust\",\"Brightness=-3\",\"Saturation=+3\",\"Hue=0\"]",
        ),
        (
            "unknown",
            filters(&[filter(&[99, 9, 7, 34, 5]), filter(&[17, 0, 1, 39, 5])]),
            "[\"Unknown (99)\",\"Color=Unknown(7)\",\"Unknown(34)=5\"]",
        ),
        (
            "every setting",
            filters(&[filter(&[
                254, 1, 1, 6, 2, 13, 4, 19, 3, 36, 2, 49, 6, 52, 1, 51, 5,
            ])]),
            "\"Toning2=+1\"",
        ),
    ]);
}

// KelvinWB of a length that ends before KelvinWB_16.
#[test]
fn kelvin_white_balance_matches_perl() {
    let mut values = vec![0];
    for i in 0..16 {
        values.extend([45000 + i, 100 * i, 8192 + i, 12288]);
    }
    let wb = u16s(&values);
    check_files(&[(
        "sixteen",
        pentax("PENTAX K-5", &[(0x221, 7, wb)]),
        "\"MakerNotes:KelvinWB_01\": \"8189 100 1.0001220703125 1.5\"",
    )]);
}

// The other kinds of Pentax notes: "AOC\0" notes of both byte orders, whose
// base is fixed, Casio-like ones, text, and "S1".
#[test]
fn note_types_match_perl() {
    let main: &[Entry] = &[(5, 4, u32s(&[0x12b9c])), (0x12, 4, u32s(&[2000]))];
    let long: &[Entry] = &[(0x229, 2, b"1234567\0".to_vec())];
    check_files(&[
        (
            "AOC",
            jpeg_from("PENTAX", "PENTAX K-x", &[], |start| {
                [b"AOC\0II", &ifd(start + 6, long)[..]].concat()
            }),
            "\"MakerNotes:SerialNumber\": 1234567",
        ),
        (
            "AOC with other offsets",
            jpeg_from("PENTAX", "PENTAX K-x", &[], |_| {
                [b"AOC\0II", &ifd(6, long)[..]].concat()
            }),
            "\"MakerNotes:SerialNumber\"",
        ),
        (
            "AOC without a byte order",
            jpeg_from("Asahi Optical Co.,Ltd.", "PENTAX Optio 330", &[], |start| {
                [b"AOC\0\0\0", &ifd(start + 6, main)[..]].concat()
            }),
            "\"MakerNotes:PentaxModelID\"",
        ),
        (
            "Casio-like",
            jpeg_from("Asahi Optical Co.,Ltd.", "PENTAX Optio 330", &[], |start| {
                ifd(start, &[(1, 3, u16s(&[1])), (0x14, 3, u16s(&[10]))])
            }),
            "\"MakerNotes:RecordingMode\": \"Night Scene\"",
        ),
        (
            "text",
            jpeg_from("PENTAX Corporation", "PENTAX Optio E20", &[], |_| {
                b"6100 F/W Version: 1.02\r\nAWB:3\0".to_vec()
            }),
            "\"MakerNotes:FirmwareVersion\": 1.02",
        ),
        (
            "S1",
            jpeg_from("PENTAX Corporation", "PENTAX Optio S1", &[], |_| {
                let header = b"S1\0\0\0\0\0\0\x0c\0\0\0";
                [&header[..], &ifd(12, &[(0, 7, b"0100".to_vec())])].concat()
            }),
            "\"MakerNotes:MakerNoteVersion\": \"0100\"",
        ),
    ]);
}

// The APP7 segments of Pentax and Ricoh cameras, with a header of either
// length.
#[test]
fn app7_segments_match_perl() {
    let segment = |header: &[u8], entries: &[Entry]| {
        jpeg_in(0xe7, &[[header, &ifd(header.len(), entries)].concat()])
    };
    let entries: &[Entry] = &[(0x229, 2, b"12345678\0".to_vec())];
    check_files(&[
        (
            "PENTAX",
            segment(b"PENTAX \0II", entries),
            "\"MakerNotes:SerialNumber\": 12345678",
        ),
        (
            "RICOH",
            segment(b"RICOH\0II", entries),
            "\"MakerNotes:SerialNumber\"",
        ),
    ]);
}
