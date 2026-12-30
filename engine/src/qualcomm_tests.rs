//! Qualcomm.pm ports against vendored ExifTool: JPEG files made here, read by
//! both and compared.

use crate::icc_profile_tests::{check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;

type Segment = (u8, Vec<u8>);

/// A value of an APP7 segment: the size of its data (as `len` says), its name,
/// its format code, two counts and the data.
fn sized(len: u16, name: &[u8], fmt: u8, data: &[u8]) -> Vec<u8> {
    let name_len = [name.len() as u8];
    let len = len.to_le_bytes();
    [&len[..], &name_len, name, &[fmt, 1, 0, 1, 0], data].concat()
}

fn value(name: &[u8], fmt: u8, data: &[u8]) -> Vec<u8> {
    sized(data.len() as u16, name, fmt, data)
}

fn app7(values: &[Vec<u8>]) -> Segment {
    let data = [&b"\x1aQualcomm Camera Attributes"[..], &values.concat()].concat();
    (0xe7, data)
}

fn app4(lines: &[u8]) -> Segment {
    let data = [&b"Qualcomm Dual Camera Attributes"[..], lines].concat();
    (0xe4, data)
}

/// Read each case's file in one session, then in the other order in another
/// (a file adds its unknown tags to the table for the rest of the session),
/// and look for its expected text.
fn check(cases: &[(&str, Segment, &str)]) {
    let dir = Scratch::new();
    let mut files: Vec<_> = cases
        .iter()
        .map(|(name, segment, _)| {
            let data = jpeg_with(std::slice::from_ref(segment));
            dir.write(&format!("{name}.jpg"), &data)
        })
        .collect();
    let out = check_session(&files, "-all");
    let answers: Vec<&str> = out.split("\"SourceFile\"").skip(1).collect();
    assert_eq!(answers.len(), cases.len());
    for ((name, _, expected), answer) in cases.iter().zip(answers) {
        assert!(answer.contains(expected), "{name}: {answer}");
    }
    files.reverse();
    check_session(&files, "-all");
}

#[test]
fn camera_attributes_read_like_perl() {
    let known = value(b"af_position", 4, &[7, 0, 0, 0]);
    check(&[
        (
            "formats",
            app7(&[
                value(b"aec_current_sensor_luma", 0, &[1, 200]),
                value(b"asf5_luma_filter[0]", 1, &[0xff]),
                value(b"r2_tl_x", 2, &[0x34, 0x12]),
                value(b"awb_sample_decision", 3, &[0xfe, 0xff]),
                known.clone(),
                value(b"HJR_enable", 5, &[0xff; 4]),
                value(b"la_detect", 6, &[0, 0, 0xc0, 0x3f]),
                value(b"la_enable", 7, &[0, 0, 0, 0, 0, 0, 0xf8, 0x3f]),
                // (a code past the list is binary data)
                value(b"asf5_enable", 8, b"binary"),
                value(b"asf5_filter_mode", 255, b""),
            ]),
            "\"MakerNotes:AFPosition\": 7",
        ),
        (
            // names that aren't in the table, and one no tag can have
            "new_names",
            app7(&[
                value(b"tl_new_value[3]", 0, &[1]),
                value(b"tl_new_value[12]", 0, &[2]),
                value(b"tl_new_value[123456789012345678901]", 0, &[3]),
                value(b"my value_A1_b2_3 [4]x", 0, &[4]),
                value(b"awbx_y__z", 0, &[5]),
                value(b"-dash", 0, &[6]),
                value(b"caf\xe9_9", 0, &[7]),
                value(b"[]", 0, &[8]),
                value(b"_", 0, &[9]),
                value(b"", 0, &[10]),
                known.clone(),
            ]),
            "\"MakerNotes:TLNewValue03\": 1",
        ),
        (
            // (a key of a tag's own information)
            "tag_id",
            app7(&[value(b"TagID", 0, &[3]), known.clone()]),
            "\"MakerNotes:AFPosition\": 7",
        ),
        (
            "sizes",
            app7(&[
                value(b"no_data", 4, b""),
                value(b"too_short", 4, &[1, 0]),
                value(b"three_words", 2, &[1, 0, 2, 0, 3, 0, 9]),
                known.clone(),
                // (runs past the end of the segment)
                sized(0xffff, b"la_detect", 0, &[1]),
                value(b"not_reached", 0, &[1]),
            ]),
            "\"MakerNotes:ThreeWords\": \"1 2 3\"",
        ),
        ("empty", app7(&[]), "\"EXIF:Make\": \"Canon\""),
        (
            "short",
            app7(&[known, vec![1, 0, 1, b'x']]),
            "\"MakerNotes:AFPosition\": 7",
        ),
    ]);
}

// Perl warns on stderr about a name that is one of a table's own settings.
#[test]
fn names_of_table_settings_are_unsupported() {
    let dir = Scratch::new();
    let file = dir.write(
        "groups.jpg",
        &jpeg_with(&[app7(&[value(b"GROUPS", 0, &[1])])]),
    );
    let cause = unsupported_cause(&file);
    assert!(cause.contains("conflicts with an internal"), "{cause}");
}

#[test]
fn dual_camera_attributes_read_like_perl() {
    check(&[
        (
            "known",
            app4(b"Sensor Crop left = 12\nAF ROI top=\nFocal length Ratio  =  1.5 \nDDM Crop top = 1"),
            "\"MakerNotes:SensorCropLeft\": 12",
        ),
        (
            "values",
            app4(b"ISP Crop left = 6\n=7\n8 = 9\nSensor Crop width=a=b\r\n"),
            "\"MakerNotes:SensorCropWidth\": \"a=b",
        ),
        (
            // (nothing is read after a line without "=")
            "no_value",
            app4(b"ISP Crop left = 6\nno value\nSensor Crop top = 5\n"),
            "\"MakerNotes:ISPCropLeft\": 6",
        ),
        ("early_newline", app4(b"\nSensor Crop left = 12\n"), "\"EXIF:Make\": \"Canon\""),
        (
            "new_names",
            app4(b"AE ROI AB = 1\nnew value (x) = 2\nx = 3\n-y z = 4\nnew value (x) = 5\n"),
            "\"MakerNotes:NewValueX\"",
        ),
        ("empty", app4(b""), "\"EXIF:Make\": \"Canon\""),
    ]);
}
