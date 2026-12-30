//! DJI.pm's tables and ProcessDJIInfo against vendored ExifTool: whole JPEG
//! files from a DJI camera with maker notes, debug information, XMP, and the
//! thermal segments that ProcessJPEG reads only for that make.

use crate::icc_profile_tests::Scratch;
use crate::jpeg_tests::unsupported_cause;
use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, Entry};

fn f32s(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A DJI JPEG with a maker note.
fn dji_note(note: &[u8]) -> Vec<u8> {
    jpeg_from("DJI", "FC330", &[], |_| note.to_vec())
}

/// A DJI JPEG with these segments (marker, data) after its Exif segment.
fn dji(segments: &[(u8, &[u8])]) -> Vec<u8> {
    let jpeg = jpeg_from("DJI", "MAVIC2-ENTERPRISE-ADVANCED", &[], |_| {
        b"DJI".to_vec()
    });
    let (soi, rest) = jpeg.split_at(2);
    let exif_len = 2 + usize::from(u16::from_be_bytes([rest[2], rest[3]]));
    let (exif, rest) = rest.split_at(exif_len);
    let mut out = [soi, exif].concat();
    for (marker, data) in segments {
        out.extend([0xff, *marker]);
        out.extend((data.len() as u16 + 2).to_be_bytes());
        out.extend(*data);
    }
    out.extend(rest);
    out
}

// Each kind of tag in DJI::Main, and one the table lacks.
#[test]
fn maker_notes_match_perl() {
    let note = |entries: &[Entry]| jpeg_from("DJI", "FC330", &[], |start| ifd(start, entries));
    check_files(&[
        (
            "speeds",
            note(&[
                (1, 2, b"DJI\0".to_vec()),
                (2, 1, vec![1, 0, 0, 0]),
                (3, 11, f32s(&[0.004])),
                (4, 11, f32s(&[-1.5])),
                (5, 11, f32s(&[-0.0])),
                (6, 11, f32s(&[f32::NAN])),
                (7, 11, f32s(&[f32::INFINITY])),
                (0xb, 11, f32s(&[1.25])),
            ]),
            "\"MakerNotes:SpeedY\": -1.50",
        ),
        ("no entries", note(&[]), "\"EXIF:Make\": \"DJI\""),
        ("AMBA", dji_note(b"\0\0\0@AMBA"), "\"EXIF:Make\": \"DJI\""),
    ]);
}

// ProcessDJIInfo: known and unknown names, values that aren't text, entries
// it skips, and data that ends the list. A name the table lacks makes a tag
// that stays in the table for the next files.
#[test]
fn debug_info_matches_perl() {
    let info = |data: &[u8]| dji(&[(0xe7, &[b"DJI-DBG\0", data].concat())]);
    let names = b"[ae_dbg_info:1 2][no such thing:v][ISO SPEED AB:v][q:v][1st:v][-x:v]\
        [:v][a_b c-d:v][GimbalDegree(Y,P,R):1,2,3][\xc3\xa9t:v][x\ny:v]";
    check_files(&[
        (
            "maker note",
            dji_note(b"[ae_dbg_info:0x1 a:b][awb_dbg_info:text\0\0][hiso:\x01\x02]"),
            "\"MakerNotes:AWBDebugInfo\": \"text\"",
        ),
        ("names", info(names), "\"APP7:NoSuchThing\": \"v\""),
        (
            "values",
            info(b"[xidiri:][sensor_id:a\nb][af_dbg_info:a]b][nocolon][][hiso:\0][x_y:t\n]"),
            "\"APP7:AFDebugInfo\": \"a]b\"",
        ),
        (
            "ends",
            info(b"[ae_dbg_info:a] [awb_dbg_info:b]"),
            "\"EXIF:Make\": \"DJI\"",
        ),
        (
            "newline at the end",
            info(b"[ae_dbg_info:a][awb_dbg_info:b]\n"),
            "\"APP7:AWBDebugInfo\": \"b\"",
        ),
        (
            "not first",
            info(b"x[ae_dbg_info:a]"),
            "\"EXIF:Make\": \"DJI\"",
        ),
        ("no data", info(b""), "\"EXIF:Make\": \"DJI\""),
        (
            "names again",
            info(b"[no such thing:w][ISO SPEED AB:w]"),
            "\"APP7:NoSuchThing\": \"w\"",
        ),
    ]);
    // a name that a tag table uses for itself: Perl warns on stderr
    let dir = Scratch::new();
    let cause = unsupported_cause(&dir.write("notes.jpg", &info(b"[NOTES:v]")));
    assert!(cause.contains("internal ExifTool variable"), "{cause}");
}

// The thermal segments: raw data over one APP3 segment and over three, the
// calibration, the analysis record, and the three kinds of parameters, whole,
// cut and after the 32 bytes that some models put first.
#[test]
fn thermal_segments_match_perl() {
    let mut first = b"\xaa\x55\x12\x06".to_vec();
    first.resize(0x24, 0);
    first.extend(f32s(&[1.5, 2.0, 0.25, -4.0, 0.95, 1430.1, 0.0, 1.0]));
    first.extend(u16s(&[5, 70, 95, 230, 25, 0]));
    first.extend([(-7i32).to_le_bytes(), [1, 0, 2, 0], [3, 0, 0, 0]].concat());
    let mut second = f32s(&[25.0, 5.0, 0.95, 0.7, 23.06]);
    second.resize(0x20, 0);
    second.extend(b"\x2c\x01\x20\0");
    second.resize(0x65, 0);
    second.extend(b"ID-0123456789\0\0\0");
    let shifted = [&[7; 32][..], &second].concat();
    let third = [&[7; 32][..], b"\xaa\x55\x38\0", &u16s(&[70, 50, 95, 235])].concat();
    let cut = &third[..40];
    check_files(&[
        (
            "first",
            dji(&[(0xe4, &first)]),
            "\"APP4:RelativeHumidity\": 70",
        ),
        (
            "second",
            dji(&[(0xe4, &second)]),
            "\"APP4:IDString\": \"ID-0123456789\"",
        ),
        (
            "second shifted",
            dji(&[(0xe4, &shifted)]),
            "\"APP4:AmbientTemperature\": \"25.0 C\"",
        ),
        ("third", dji(&[(0xe4, &third)]), "\"APP4:Emissivity\": 0.95"),
        (
            "third cut",
            dji(&[(0xe4, cut)]),
            "\"APP4:ObjectDistance\": 5",
        ),
        (
            "raw data",
            dji(&[(0xe3, b"0123456789")]),
            "\"APP3:ThermalData\": \"(Binary data 10 bytes",
        ),
        (
            "raw data in parts",
            dji(&[
                (0xe3, b"0123456789"),
                (0xe3, b"\xff\xd8\xff\xdb"),
                (0xe3, b"abc"),
                (0xe5, b"calibration"),
                (0xe6, b"DTAT\0\0\x07{\"a\":1}"),
            ]),
            "\"APP3:ThermalData\": \"(Binary data 17 bytes",
        ),
        (
            "raw data twice",
            dji(&[
                (0xe3, b"0123456789"),
                (0xe3, b"abc"),
                (0xe5, b""),
                (0xe3, b"more"),
            ]),
            "\"APP3:ThermalData\": \"(Binary data 4 bytes",
        ),
        (
            // (the data before it stays for a later segment)
            "raw data then Meta",
            dji(&[
                (0xe3, b"0123456789"),
                (0xe3, b"Meta\0\0II*\0\x08\0\0\0\0\0\0\0\0\0"),
                (0xe3, b"abc"),
            ]),
            "\"APP3:ThermalData\": \"(Binary data 13 bytes",
        ),
    ]);
    // Perl reads a later Exif segment as the end of that data: it warns on
    // stderr about $firstSegPos, then "Malformed APP1 EXIF segment"
    let file = dji(&[
        (0xe3, b"0123456789"),
        (0xe3, b"Meta\0\0II*\0\x08\0\0\0\0\0\0\0\0\0"),
        (0xe1, b"Exif\0\0II*\0\x08\0\0\0\0\0\0\0\0\0"),
    ]);
    let cause = unsupported_cause(&Scratch::new().write("exif.jpg", &file));
    assert_eq!(cause, "EXIF after other combined segment data");
}

// The XMP table: numbers, positions, and DJI's misspelled name.
#[test]
fn xmp_matches_perl() {
    let xmp = |attributes: &str| {
        let xmp = format!(
            "http://ns.adobe.com/xap/1.0/\0<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
             xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' \
             xmlns:drone-dji='http://www.dji.com/drone-dji/1.0/' {attributes}/>\
             </rdf:RDF></x:xmpmeta>"
        );
        dji(&[(0xe1, xmp.as_bytes())])
    };
    check_files(&[
        (
            "position",
            xmp(
                "drone-dji:AbsoluteAltitude='+112.30' drone-dji:GimbalYawDegree='-12.5' \
                 drone-dji:GpsLatitude='-12.5' drone-dji:GpsLongtitude='7.25' \
                 drone-dji:CamReverse='0' drone-dji:SelfData='s' drone-dji:NoSuchTag='1' \
                 drone-dji:DewarpData='2021-01-01;1,2,3'",
            ),
            "\"XMP:GPSLatitude\": \"12 deg 30' 0.00\\\" S\"",
        ),
        (
            "other names",
            xmp("drone-dji:Latitude='1.5' drone-dji:Longitude='-0.0001' \
                 drone-dji:GpsLongitude='181' drone-dji:RtkFlag='50'"),
            "\"XMP:Latitude\": \"1 deg 30' 0.00\\\" N\"",
        ),
    ]);
}
