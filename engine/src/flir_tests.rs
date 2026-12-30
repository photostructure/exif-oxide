//! FLIR.pm ports against vendored ExifTool: whole files, made here, read by
//! both and compared.

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::{atom, ftyp, photostructure};
use crate::sony_tests::{ifd, jpeg_from, u16s, u32s, Entry};

/// A record of an FFF file: its type and data.
type Record = (u16, Vec<u8>);

/// A file to read: its name, its data, and text ExifTool prints for it.
type Case<'a> = (&'a str, Vec<u8>, &'a str);

/// Read each case's file in one session, then in the other order in another.
fn check(cases: &[Case]) {
    let dir = Scratch::new();
    let mut files: Vec<_> = cases
        .iter()
        .map(|(name, data, _)| dir.write(name, data))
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

/// An integer in the byte order of the data around it.
fn int16(big_endian: bool, value: u16) -> [u8; 2] {
    if big_endian {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    }
}

fn int32(big_endian: bool, value: u32) -> [u8; 4] {
    if big_endian {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    }
}

/// An FFF header: the format ID, creator, version, and the position and
/// number of the directory's entries.
fn header(big_endian: bool, id: &[u8; 3], version: u32, pos: u32, num: u32) -> Vec<u8> {
    let mut out = [&id[..], b"\0", b"CAMCTRL\0\0\0\0\0\0\0\0\0"].concat();
    for value in [version, pos, num, 2] {
        out.extend(int32(big_endian, value));
    }
    out.resize(0x40, 0);
    out
}

/// A directory entry: the record's type, position and length.
fn entry(big_endian: bool, type_: u16, pos: u32, len: u32) -> Vec<u8> {
    let mut out = int16(big_endian, type_).to_vec();
    out.extend(int16(big_endian, 1));
    for value in [0x64, 1, pos, len, 0, 0, 0] {
        out.extend(int32(big_endian, value));
    }
    out
}

/// An FFF (or AFF) file of these records.
fn records(big_endian: bool, id: &[u8; 3], records: &[Record]) -> Vec<u8> {
    let num = records.len() as u32;
    let mut out = header(big_endian, id, 100, 0x40, num);
    let mut pos = 0x40 + 0x20 * num;
    for (type_, data) in records {
        out.extend(entry(big_endian, *type_, pos, data.len() as u32));
        pos += data.len() as u32;
    }
    for (_, data) in records {
        out.extend(data);
    }
    out
}

/// A FLIR APP1 segment: chunk `num` of `last` + 1.
fn chunk(num: u8, last: u8, data: &[u8]) -> (u8, Vec<u8>) {
    (0xe1, [b"FLIR\0\x01", &[num, last][..], data].concat())
}

/// A JPEG whose APP1 segment holds these FFF records, big-endian as in
/// FLIR's cameras.
fn jpeg(list: &[Record]) -> Vec<u8> {
    jpeg_with(&[chunk(0, 0, &records(true, b"FFF", list))])
}

/// `len` bytes holding each value at its offset.
fn block(len: usize, values: &[(usize, &[u8])]) -> Vec<u8> {
    let mut out = vec![0; len];
    for (at, value) in values {
        out[*at..at + value.len()].copy_from_slice(value);
    }
    out
}

/// A RawData record (or one laid out like it): the byte order mark, width and
/// height at `at`, and the image at `image_at`.
fn image(big_endian: bool, at: usize, image_at: usize, size: [u16; 2], data: &[u8]) -> Vec<u8> {
    let mut out = vec![0; image_at];
    let mark = usize::from(at > 2) * 2;
    out[mark..mark + 2].copy_from_slice(&int16(big_endian, 2));
    out[at..at + 2].copy_from_slice(&int16(big_endian, size[0]));
    out[at + 2..at + 4].copy_from_slice(&int16(big_endian, size[1]));
    [out, data.to_vec()].concat()
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and more";

// GetImageType, and ProcessBinaryData after a RawConv changes the byte order.
#[test]
fn raw_data_matches_perl() {
    let raw = |big_endian, data: &[u8]| jpeg(&[(1, image(big_endian, 2, 0x20, [3, 2], data))]);
    let short = |len: usize| {
        let mut data = image(false, 2, 0x20, [3, 2], &[0; 4]);
        data.truncate(len);
        jpeg(&[(1, data)])
    };
    let unknown = "\"ExifTool:Warning\": \"Unrecognized FLIR RawThermalImage data format\"";
    check(&[
        (
            "tiff.jpg",
            raw(false, &[1; 12]),
            // (a 204-byte header and the image)
            "\"APP1:RawThermalImage\": \"(Binary data 216 bytes",
        ),
        (
            "tiff type.jpg",
            raw(false, &[1; 12]),
            "\"APP1:RawThermalImageType\": \"TIFF\"",
        ),
        (
            "big endian.jpg",
            raw(true, &[1; 12]),
            "\"Don't yet support big-endian TIFF RawThermalImage\"",
        ),
        (
            "png.jpg",
            raw(true, PNG),
            "\"APP1:RawThermalImageType\": \"PNG\"",
        ),
        (
            "jpg.jpg",
            raw(false, b"\xff\xd8\xff\xdb"),
            "\"APP1:RawThermalImageType\": \"JPG\"",
        ),
        ("other size.jpg", raw(false, &[1; 11]), unknown),
        (
            "no image.jpg",
            short(0x20),
            "\"APP1:RawThermalImageHeight\": 2",
        ),
        ("one byte.jpg", short(0x21), unknown),
        (
            "no height.jpg",
            short(4),
            "\"APP1:RawThermalImageWidth\": 3",
        ),
        ("one mark byte.jpg", short(1), "APP1:CreatorSoftware"),
        ("nothing.jpg", short(0), "APP1:CreatorSoftware"),
    ]);
}

// The images of the GainDeadData, CoarseData and PaintData tables are
// references to references, which FormatJSON prints as "<err>".
#[test]
fn other_raw_images_match_perl() {
    let raw = |type_, at, image_at, data: &[u8]| {
        jpeg(&[(type_, image(false, at, image_at, [3, 2], data))])
    };
    check(&[
        (
            "gain.jpg",
            raw(5, 2, 0x20, &[1; 12]),
            "\"APP1:GainDeadMapImage\": \"<err>\"",
        ),
        (
            "coarse.jpg",
            raw(6, 2, 0x20, PNG),
            "\"APP1:CoarseMapImage\": \"<err>\"",
        ),
        (
            "paint.jpg",
            raw(0x28, 0x0a, 0x28, &[1; 12]),
            "\"APP1:PaintImage\": \"<err>\"",
        ),
    ]);
}

#[test]
fn embedded_images_match_perl() {
    let embedded =
        |big_endian, data: &[u8]| jpeg(&[(0x0e, image(big_endian, 2, 0x20, [640, 480], data))]);
    check(&[
        (
            "png.jpg",
            embedded(true, PNG),
            "\"APP1:EmbeddedImageType\": \"PNG\"",
        ),
        (
            "jpg.jpg",
            embedded(false, b"\xff\xd8\xff\xe0 and more"),
            "\"APP1:EmbeddedImage\": \"(Binary data 13 bytes",
        ),
        (
            "dat.jpg",
            embedded(false, b"\x03"),
            "\"APP1:EmbeddedImageType\": \"DAT\"",
        ),
    ]);
}

/// A CameraInfo record with a value at each of these offsets.
fn camera_info(big_endian: bool, values: &[(usize, &[u8])]) -> Vec<u8> {
    let mut out = block(0x470, &[(0, &int16(big_endian, 2))]);
    let mut float = |at: usize, v: f32| {
        out[at..at + 4].copy_from_slice(&int32(big_endian, v.to_bits()));
    };
    for at in (0x20..0x38).chain(0x58..0x64).chain(0x70..0x84).step_by(4) {
        float(at, at as f32 / 7.0 + 0.95);
    }
    for at in (0x90..0xb0).step_by(4) {
        float(at, 273.15 - 160.0 + at as f32);
    }
    float(0x3c, 0.5);
    float(0x1b4, 25.0);
    float(0x30c, 0.022_241_818);
    float(0x45c, f32::NAN);
    for at in [0x310, 0x312, 0x338, 0x33c, 0x390, 0x464] {
        out[at..at + 2].copy_from_slice(&int16(big_endian, at as u16));
    }
    out[0x308..0x30c].copy_from_slice(&int32(big_endian, (-6646i32) as u32));
    for (at, text) in [(0xd4, "FLIR_i7"), (0x104, "470023842"), (0x170, "FOL7")] {
        out[at..at + text.len()].copy_from_slice(text.as_bytes());
    }
    for (at, value) in values {
        out[*at..at + value.len()].copy_from_slice(value);
    }
    out
}

/// DateTimeOriginal's seconds, milliseconds (and what comes above them) and
/// minutes west of UTC.
fn date(big_endian: bool, time: u32, ms: u32, zone: i16) -> Vec<u8> {
    [
        &int32(big_endian, time)[..],
        &int32(big_endian, ms),
        &int16(big_endian, zone as u16),
    ]
    .concat()
}

#[test]
fn camera_info_matches_perl() {
    let info = |values: &[(usize, &[u8])]| jpeg(&[(0x20, camera_info(true, values))]);
    let at = |time, ms, zone| info(&[(0x384, &date(true, time, ms, zone))]);
    let float = |at, v: f32| info(&[(at, &v.to_be_bytes())]);
    let mut short = camera_info(true, &[]);
    short.truncate(0x38e);
    check(&[
        (
            "little endian.jpg",
            jpeg(&[(0x20, camera_info(false, &[(0x384, &date(false, 1, 2, 3))]))]),
            "\"APP1:PlanckO\": -6646",
        ),
        ("nan.jpg", info(&[]), "\"APP1:FocusDistance\": \"NaN m\""),
        (
            "east.jpg",
            at(1_328_966_228, 253 | 0xabcd_0000, -60),
            "\"APP1:DateTimeOriginal\": \"2012:02:11 14:17:08.253+01:00\"",
        ),
        (
            "west.jpg",
            at(1_328_966_228, 65535, 210),
            "\"2012:02:11 09:47:08.65535-03:30\"",
        ),
        (
            "no time.jpg",
            at(0, 7, 0),
            "\"APP1:DateTimeOriginal\": \"0000:00:00 00:00:00.007+00:00\"",
        ),
        (
            "before 1970.jpg",
            at(5, 7, 1),
            "\"APP1:DateTimeOriginal\": \"1969:12:31 23:59:05.007-00:01\"",
        ),
        (
            "last time.jpg",
            at(u32::MAX, 7, i16::MIN),
            "\"APP1:DateTimeOriginal\": \"2106:",
        ),
        (
            "percent.jpg",
            float(0x3c, 45.0),
            "\"APP1:RelativeHumidity\": \"45.0 %\"",
        ),
        ("zero.jpg", float(0x5c, 0.0), "\"APP1:PlanckB\": 0,"),
        (
            "infinity.jpg",
            float(0x20, f32::INFINITY),
            "\"APP1:Emissivity\": \"Inf\"",
        ),
        (
            "string.jpg",
            info(&[(0xd4, &[b'x'; 40])]),
            "\"APP1:CameraPartNumber\": \"xxxxxxxx\"",
        ),
    ]);
    // Get16s reads past the 9 bytes left
    let dir = Scratch::new();
    short.pop();
    let cause = unsupported_cause(&dir.write("a.jpg", &jpeg(&[(0x20, short)])));
    assert!(cause.contains("short FLIR DateTimeOriginal"), "{cause}");
}

/// A measurement tool: its type, parameters and label, in a record of
/// `len` bytes.
fn tool(type_: u16, params: &[u16], label: &str, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    let mut put = |at: usize, v: u16| out[at..at + 2].copy_from_slice(&v.to_le_bytes());
    put(0, len as u16);
    put(4, 2 * params.len() as u16);
    put(0x0a, type_);
    let label = label.encode_utf16();
    for (i, v) in params.iter().copied().chain(label).enumerate() {
        put(0x24 + 2 * i, v);
    }
    out
}

/// A MeasInfo record of these tools: little-endian, whatever the file is.
fn meas_info(tools: &[Vec<u8>]) -> Vec<u8> {
    [&block(12, &[(0, &[2, 0])])[..], &tools.concat()].concat()
}

// ProcessMeasInfo. The tags of a second and third tool stay in the table for
// the files after it.
#[test]
fn measurements_match_perl() {
    let info = |tools: &[Vec<u8>]| jpeg(&[(0x21, meas_info(tools))]);
    let spot = tool(1, &[120, 80], "Sp1", 0x40);
    let area = tool(2, &[1, 2, 30, 40], "Area", 0x36);
    let big_endian = block(
        12 + 0x2c,
        &[
            (0, &[0, 2]),
            (12, &[0, 0x2c]),
            (16, &[0, 4]),
            (22, &[0, 3]),
            (48, &[0, 5, 0, 6]),
        ],
    );
    check(&[
        (
            "one.jpg",
            info(std::slice::from_ref(&spot)),
            "\"APP1:Meas1Label\": \"Sp1\"",
        ),
        (
            "three.jpg",
            info(&[spot.clone(), area.clone(), tool(8, &[], "D", 0x28)]),
            "\"APP1:Meas3Type\": \"Difference\"",
        ),
        (
            "area.jpg",
            info(&[tool(9, &[7], "", 0x28), area.clone()]),
            "\"APP1:Meas2Params\": \"1 2 30 40\"",
        ),
        (
            "big endian.jpg",
            jpeg(&[(0x21, big_endian)]),
            "\"APP1:Meas1Params\": \"5 6\"",
        ),
        (
            "funny label.jpg",
            info(&[tool(1, &[1, 2], "Sp\u{e9}1", 0x40)]),
            "\"APP1:Meas1Label\": \"Sp\"",
        ),
        // the parameters end past the record, then past the data
        (
            "long parameters.jpg",
            info(&[
                block(0x28, &[(0, &[0x28, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 1])]),
                spot.clone(),
            ]),
            "\"APP1:Meas2Type\": \"Spot\"",
        ),
        (
            "parameters past the end.jpg",
            info(&[block(
                0x28,
                &[(0, &[0x28, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 1])],
            )]),
            "\"APP1:Meas1Type\": \"Spot\"",
        ),
        (
            "odd length.jpg",
            info(&[tool(1, &[1, 2], "S", 0x2b), spot.clone()]),
            "\"APP1:Meas2Label\": \"Sp1\"",
        ),
        (
            "short tool.jpg",
            info(&[tool(1, &[], "", 0x27)]),
            "APP1:Creator",
        ),
        ("no tool.jpg", info(&[]), "APP1:CreatorSoftware"),
        (
            "short.jpg",
            jpeg(&[(0x21, vec![2; 11])]),
            "APP1:CreatorSoftware",
        ),
    ]);
}

#[test]
fn palettes_match_perl() {
    let palette = |names: &[(usize, &[u8])], colors: u8, data: usize| {
        let mut out = block(0x70 + data, names);
        out[0] = colors;
        out[6..9].copy_from_slice(&[170, 128, 129]);
        jpeg(&[(0x22, out)])
    };
    check(&[
        (
            "iron.jpg",
            palette(
                &[(0x30, b"\\iron.pal\0\xff\n\0x"), (0x50, b"Iron\n")],
                224,
                672,
            ),
            "\"APP1:PaletteFileName\": \"\\\\iron.pal\"",
        ),
        (
            "no names.jpg",
            palette(&[(0x30, b"ab"), (0x50, b"abc\x80")], 0, 5),
            "\"APP1:Palette\": \"(Binary data 0 bytes",
        ),
        (
            "long names.jpg",
            palette(&[(0x30, &[b'a'; 31]), (0x50, &[b'a'; 32])], 3, 4),
            "\"APP1:Palette\": \"(Binary data 4 bytes",
        ),
        (
            "short.jpg",
            jpeg(&[(0x22, vec![5; 7])]),
            "\"APP1:PaletteColors\": 5",
        ),
    ]);
}

/// A text record: 12 bytes, then the text.
fn text(text: &[u8]) -> Vec<u8> {
    [&[0; 12][..], text].concat()
}

// ProcessFLIRText and UnescapeFLIR. The tags they add to the tables stay for
// the files after them.
#[test]
fn text_matches_perl() {
    let info = |list: &[u8]| jpeg(&[(0x23, text(list))]);
    let param = |list: &[u8]| jpeg(&[(0x2e, text(list))]);
    check(&[
        (
            "labels.jpg",
            info(
                b"x.0.label text \"Site\"\n.0.value text \"A \"quoted\" one\"\n\
                  .12.label unicode \"T\\00e9l\\20ac \\\\ \\\"\"\n.12.value text \"\\00e9\"\n",
            ),
            "\"APP1:Value0\": \"A \\\"quoted\\\" one\"",
        ),
        (
            "escapes.jpg",
            info(
                b".1.value unicode \"\\0041\\D83D\\DE00\\12\\zz\\\xe9\"\n\
                  .2.value unicode \"\\0000a\"\n.3.value unicode \"\xe9\"\n",
            ),
            "APP1:Value1",
        ),
        (
            "null.jpg",
            info(b".7.label text \"a\"\n\0.8.label text \"b\"\n"),
            "\"APP1:Label7\": \"a\"",
        ),
        (
            "repeated.jpg",
            info(b".1.label text \"a\".2.label text \"b\"\n.1.label text \"c\"\n"),
            "\"APP1:Label1\": \"c\"",
        ),
        (
            "generated.jpg",
            param(b"# Generated at 2013-03-08 15:00:27-05:00\r\n.0.param text \"p\"\n.9.param text \"\"\n"),
            "\"APP1:DateTimeGenerated\": \"2013:03:08 15:00:27:05:00\"",
        ),
        (
            "generated label.jpg",
            info(b"# Generated at 2013-03-08\n.0.param text \"p\"\n"),
            "\"APP1:Param0\": \"p\"",
        ),
        ("no end.jpg", param(b"# Generated at 2013-03-08"), "APP1:Creator"),
        ("empty.jpg", info(b""), "APP1:CreatorSoftware"),
        ("short.jpg", jpeg(&[(0x23, vec![0; 11])]), "APP1:CreatorSoftware"),
    ]);
}

#[test]
fn audio_matches_perl() {
    let audio = |data: &[u8]| jpeg(&[(0x24, data.to_vec())]);
    let warning = "\"ExifTool:Warning\": \"Unknown EmbeddedAudioFile format\"";
    check(&[
        (
            "riff.jpg",
            audio(b"RIFF\0\0\0\0WAVE"),
            "\"APP1:EmbeddedAudioFile\": \"(Binary data 12 bytes",
        ),
        (
            "header.jpg",
            audio(b"\0\n345678RIFFRIFF"),
            "\"APP1:EmbeddedAudioFile\": \"(Binary data 8 bytes",
        ),
        ("late.jpg", audio(b"12345678901234567RIFF"), warning),
        ("empty.jpg", audio(b""), warning),
    ]);
}

/// A GPSInfo record, little-endian: valid or not, with some values.
fn gps_info(valid: u32, values: &[(usize, &[u8])]) -> Vec<u8> {
    let mut out = block(
        0x68,
        &[
            (0, &valid.to_le_bytes()),
            (4, b"2200"),
            (8, b"N\0E\0"),
            (0x10, &(-37.5f64).to_le_bytes()),
            (0x18, &122.25f64.to_le_bytes()),
            (0x20, &12.5f32.to_le_bytes()),
            (0x40, &1.25f32.to_le_bytes()),
            (0x44, b"K\0T\0M\0"),
            (0x4c, &3.5f32.to_le_bytes()),
            (0x50, &181.0f32.to_le_bytes()),
            (0x54, &90.125f32.to_le_bytes()),
            (0x58, b"WGS84"),
        ],
    );
    for (at, value) in values {
        out[*at..at + value.len()].copy_from_slice(value);
    }
    out
}

#[test]
fn pip_and_gps_match_perl() {
    let pip = |values: [u16; 6]| {
        let data = [&1.5f32.to_le_bytes()[..], &u16s(&values)].concat();
        jpeg(&[(0x2a, data)])
    };
    let gps = |valid, values: &[(usize, &[u8])]| jpeg(&[(0x2b, gps_info(valid, values))]);
    check(&[
        (
            "pip.jpg",
            pip([5, 0xfff6, 1, 2, 3, 4]),
            "\"APP1:OffsetY\": -10",
        ),
        ("no offset.jpg", pip([0; 6]), "\"APP1:OffsetX\": \"+0\""),
        (
            "gps.jpg",
            gps(1, &[]),
            "\"APP1:GPSLatitude\": \"37 deg 30' 0.00\\\" S\"",
        ),
        (
            "invalid.jpg",
            gps(0, &[(4, &[0; 4]), (0x4c, &(-1f32).to_le_bytes())]),
            "\"APP1:GPSValid\": \"No\"",
        ),
        (
            "other.jpg",
            gps(
                7,
                &[
                    (4, &[2, 2, 0, 0]),
                    (8, b"X\0\0\0"),
                    (0x40, &[0; 14]),
                    (0x58, &[0; 5]),
                ],
            ),
            "\"APP1:GPSValid\": \"Unknown (7)\"",
        ),
        (
            "nan.jpg",
            gps(
                1,
                &[
                    (0x10, &f64::NAN.to_le_bytes()),
                    (0x20, &(-1f32).to_le_bytes()),
                ],
            ),
            "\"APP1:GPSAltitude\": \"-1.00 m\"",
        ),
    ]);
}

#[test]
fn meter_link_matches_perl() {
    let readings = |list: [(u8, u8, f64); 4]| {
        let mut out = vec![0; 404];
        for (i, (units, description, value)) in list.into_iter().enumerate() {
            let at = 100 * i;
            (out[at + 26], out[at + 28]) = (units, description);
            out[at + 32..at + 37].copy_from_slice(b"MO297");
            out[at + 96..at + 104].copy_from_slice(&value.to_le_bytes());
        }
        jpeg(&[(0x2c, out)])
    };
    let (c, percent, rel, g_kg) = (0x0d, 0x1b, 0x1d, 0x24);
    check(&[
        (
            "first.jpg",
            readings([
                (c, 8, 295.25),
                (percent, 0, 45.5),
                (g_kg, 0, 0.0075),
                (c, 11, 3.5),
            ]),
            "\"APP1:Reading4Value\": 3.5",
        ),
        (
            "second.jpg",
            readings([
                (g_kg, 0, 0.0125),
                (c, 7, 283.4),
                (c, 11, 1.0),
                (g_kg, 5, 1.0),
            ]),
            "\"APP1:Reading1Value\": 12.5",
        ),
        (
            "third.jpg",
            readings([(rel, 3, 13.0), (0x99, 9, 1.5), (c, 9, 300.0), (c, 0, 0.0)]),
            "\"APP1:Reading2Units\": \"Unknown (0x99)\"",
        ),
    ]);
}

// ProcessFLIR's checks of the header, the directory and the records, in APP1
// segments and in files.
#[test]
fn directories_match_perl() {
    let palette = || vec![1; 0x1c];
    let good = records(true, b"FFF", &[(0x22, palette())]);
    let dir = |big_endian, pos, num, rest: &[u8]| {
        [&header(big_endian, b"FFF", 100, pos, num)[..], rest].concat()
    };
    let at = |pos, len| {
        let entries = [entry(true, 0, 9, 9), entry(true, 0x22, pos, len)].concat();
        dir(true, 0x40, 2, &[entries, palette()].concat())
    };
    let twice = {
        let pos = 0x40 + 0x60;
        let entries = [
            entry(true, 0x22, pos, 0x1c),
            entry(true, 0x22, pos, 0x1c),
            entry(true, 0x99, 0, 4),
        ];
        dir(true, 0x40, 3, &[entries.concat(), palette()].concat())
    };
    let version = |version| {
        let mut data = good.clone();
        data[0x14..0x18].copy_from_slice(&u32::to_be_bytes(version));
        data
    };
    let truncated = "Truncated FLIR FFF directory";
    let invalid = "Invalid FLIR record";
    let unsupported = "Unsupported FLIR FFF version";
    let method = ":PaletteMethod\": 1";
    let list: Vec<(&str, Vec<u8>, &str)> = vec![
        ("good", good.clone(), method),
        (
            "little endian",
            records(false, b"FFF", &[(0x22, palette())]),
            method,
        ),
        ("version 199", version(199), method),
        ("version 200", version(200), unsupported),
        ("version 99", version(99), unsupported),
        ("no records", dir(true, 0x40, 0, b""), "CreatorSoftware"),
        (
            "no records past the end",
            dir(true, u32::MAX, 0, b""),
            "CreatorSoftware",
        ),
        ("cut directory", good[..0x5f].to_vec(), truncated),
        (
            "many records",
            dir(true, 0x40, u32::MAX, &[0; 64]),
            truncated,
        ),
        (
            "far directory",
            dir(false, u32::MAX, 1, &[0; 64]),
            truncated,
        ),
        ("record", at(0x80, 0x1c), method),
        ("empty record", at(0x80, 0), "CreatorSoftware"),
        (
            "empty record past the end",
            at(u32::MAX, 0),
            "CreatorSoftware",
        ),
        ("cut record", at(0x81, 0x1c), invalid),
        ("far record", at(u32::MAX, 0x1c), invalid),
        ("long record", at(0x80, u32::MAX), invalid),
        (
            "record twice",
            twice,
            "references previous PaletteInfo directory",
        ),
    ];
    let named: Vec<_> = list
        .iter()
        .flat_map(|(name, data, _)| {
            [
                (format!("{name}.jpg"), jpeg_with(&[chunk(0, 0, data)])),
                (format!("{name}.fff"), data.clone()),
            ]
        })
        .collect();
    let cases: Vec<Case> = named
        .iter()
        .enumerate()
        .map(|(i, (name, data))| (name.as_str(), data.clone(), list[i / 2].2))
        .collect();
    check(&cases);
    // not FFF data
    check(&[
        (
            "short.jpg",
            jpeg_with(&[chunk(0, 0, &good[..0x3f])]),
            "\"EXIF:Make\": \"Canon\"",
        ),
        (
            "other.jpg",
            jpeg_with(&[chunk(0, 0, &[b"BFF\0", &good[4..]].concat())]),
            "\"EXIF:Make\": \"Canon\"",
        ),
        (
            "aff.jpg",
            jpeg_with(&[chunk(0, 0, &[b"AFF\0", &good[4..]].concat())]),
            method,
        ),
    ]);
}

// ProcessJPEG's collection of FLIR chunks: in and out of order, repeated,
// with inconsistent counts, after the last one, and too few.
#[test]
fn chunks_match_perl() {
    let data = records(true, b"FFF", &[(0x22, vec![1; 0x1c])]);
    let (a, b) = data.split_at(50);
    let method = "\"APP1:PaletteMethod\": 1";
    let extraneous = "Invalid or extraneous FLIR chunk(s)";
    check(&[
        (
            "two.jpg",
            jpeg_with(&[chunk(0, 1, a), chunk(1, 1, b)]),
            method,
        ),
        (
            "reversed.jpg",
            jpeg_with(&[chunk(1, 1, b), chunk(0, 1, a)]),
            method,
        ),
        (
            "other numbers.jpg",
            jpeg_with(&[chunk(7, 1, a), chunk(255, 1, b)]),
            method,
        ),
        (
            "duplicate.jpg",
            jpeg_with(&[chunk(1, 1, a), chunk(1, 1, b)]),
            "Duplicate FLIR chunk number(s)",
        ),
        (
            "inconsistent.jpg",
            jpeg_with(&[chunk(0, 2, a), chunk(1, 1, b), chunk(2, 2, b"")]),
            extraneous,
        ),
        (
            "extra.jpg",
            jpeg_with(&[chunk(0, 0, &data), chunk(0, 0, &data)]),
            extraneous,
        ),
        (
            "missing.jpg",
            jpeg_with(&[chunk(0, 1, a)]),
            "[minor] Incomplete FLIR record",
        ),
        (
            "short segment.jpg",
            jpeg_with(&[(0xe1, b"FLIR\0\x01\0".to_vec())]),
            "\"EXIF:Make\": \"Canon\"",
        ),
    ]);
}

// The AFF files of FLIR's SEQ videos, and the file types ExifTool gives FFF
// and AFF data.
#[test]
fn file_types_match_perl() {
    let fff = records(true, b"FFF", &[(0x22, vec![1; 0x1c])]);
    let aff = |big_endian: bool| {
        let mark = int16(!big_endian, 2);
        let [w, h] = [640, 480].map(|v| int16(!big_endian, v));
        let five = block(0x2a, &[(0x24, &mark), (0x26, &w), (0x28, &h)]);
        let one = block(6, &[(0, &mark), (2, &w), (4, &h)]);
        records(
            big_endian,
            b"AFF",
            &[(1, one), (5, five), (0x22, vec![1; 0x1c])],
        )
    };
    check(&[
        ("a.fff", fff.clone(), "\"File:FileType\": \"FLIR\""),
        ("a.seq", fff, "\"FLIR:PaletteMethod\": 1"),
        ("b.seq", aff(true), "\"File:FileType\": \"SEQ\""),
        ("b.fff", aff(false), "\"FLIR:SensorWidth\": 640"),
    ]);
}

/// A FPF file, little- or big-endian.
fn fpf(big_endian: bool, len: usize) -> Vec<u8> {
    let mut out = block(892, &[(0, b"FPF Public Image Format"), (0x78, b"FLIR E40")]);
    let mut put32 = |at: usize, v: u32| {
        out[at..at + 4].copy_from_slice(&int32(big_endian, v));
    };
    put32(0x20, 2);
    put32(0x24, 892);
    for at in (0xd8..0xe0)
        .chain(0x1e0..0x208)
        .chain(0x2a4..0x2bc)
        .step_by(4)
    {
        put32(at, (at as f32 / 3.0).to_bits());
    }
    for (i, v) in [2013, 2, 22, 11, 19, 20, 891].into_iter().enumerate() {
        put32(0x248 + 4 * i, v);
    }
    for (at, v) in [(0x28, 1), (0x2a, 2), (0x2c, 160), (0x2e, 120)] {
        out[at..at + 2].copy_from_slice(&int16(big_endian, v));
    }
    out.resize(len, 0);
    out
}

#[test]
fn fpf_files_match_perl() {
    check(&[
        (
            "little.fpf",
            fpf(false, 900),
            "\"FLIR:DateTimeOriginal\": \"2013:02:22 11:19:20.891\"",
        ),
        (
            "big.fpf",
            fpf(true, 892),
            "\"FLIR:ImagePixelFormat\": \"4-byte float\"",
        ),
    ]);
}

// A thermal image from Parrot's Bebop-Pro.
#[test]
fn parrot_segments_match_perl() {
    let parrot = |data: &[u8]| jpeg_with(&[(0xe1, [b"PARROT\0", data].concat())]);
    check(&[
        (
            "little.jpg",
            parrot(b"II*\0\x08\0\0\0"),
            "\"APP1:RawThermalImage\": \"(Binary data 8 bytes",
        ),
        (
            "big.jpg",
            parrot(b"MM\0*"),
            "\"APP1:RawThermalImage\": \"(Bin",
        ),
        ("other.jpg", parrot(b"XX*\0"), "\"EXIF:Make\": \"Canon\""),
    ]);
}

#[test]
fn maker_notes_match_perl() {
    let entries: [Entry; 6] = [
        (1, 5, u32s(&[3080, 10])),
        (2, 5, u32s(&[(-5i32) as u32, 10])),
        (3, 5, u32s(&[95, 100])),
        (4, 5, u32s(&[238, 1])),
        (5, 5, u32s(&[1, 0])),
        (9, 7, vec![1; 8]),
    ];
    let note = |make| jpeg_from(make, "E40", &[], |start| ifd(start, &entries));
    let first = "\"MakerNotes:ImageTemperatureMin\": -0.5";
    check(&[
        ("a.jpg", note("FLIR Systems AB"), first),
        ("b.jpg", note("Teledyne FLIR"), first),
    ]);
}

// PhotoStructure's request, whose geolocation option reads GPS tags.
#[test]
fn photostructure_request_matches_perl() {
    let dir = Scratch::new();
    let info = jpeg(&[
        (0x20, camera_info(true, &[])),
        (1, image(false, 2, 0x20, [3, 2], &[1; 12])),
        (0x21, meas_info(&[tool(1, &[120, 80], "Sp1", 0x40)])),
        (0x23, text(b".12.label unicode \"\\00e9\"\n")),
    ]);
    let files = [
        dir.write("a.jpg", &info),
        dir.write("a.fff", &records(false, b"FFF", &[(0x22, vec![1; 0x1c])])),
        dir.write("a.fpf", &fpf(false, 892)),
    ];
    let commands: Vec<_> = files.iter().map(|file| photostructure(file)).collect();
    check_commands(&commands);
}

/// An MP4 with one `uuid` atom in its top-level user data.
fn mp4(id: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let uuid = atom(b"uuid", &[&id[..], data].concat());
    [ftyp(b"mp42"), atom(b"udta", &uuid)].concat()
}

// The user data of FLIR's MP4 videos.
#[test]
fn movie_user_data_matches_perl() {
    let parts = b"\x43\xc3\x99\x3b\x0f\x94\x42\x4b\x82\x05\x6b\x66\x51\x3f\x48\x5d";
    let serial = b"\x57\xf5\xb9\x3e\x51\xe4\x48\xaf\xa0\xd9\xc3\xef\x1b\x37\xf7\x12";
    let params = b"\x41\xe5\xdc\xf9\xe8\x0a\x41\xce\xad\xfe\x7f\x0c\x58\x08\x2c\x19";
    let gps = b"\x7f\x2e\x21\x00\x8b\x46\x49\x18\xaf\xb1\xde\x70\x9a\x74\xf6\xf5";
    let more = b"\x2b\x45\x2f\xdc\x74\x35\x40\x94\xba\xee\x22\xa6\xb2\x3a\x7c\xf8";
    let units = b"\xf8\xab\x72\x1e\x84\x73\x44\xa0\xb8\xc8\x1b\x04\x82\x6e\x07\x24";
    let thumb = b"\x91\xaf\x9b\x93\x45\x9b\x44\x56\x98\xd1\x5e\x76\xea\x01\x04\xac";
    let floats = |list: &[f32]| {
        list.iter()
            .flat_map(|v| v.to_be_bytes())
            .collect::<Vec<_>>()
    };
    let part = |text: &[u8]| mp4(parts, &[&[0; 4][..], text].concat());
    check(&[
        (
            "part.mp4",
            part(b"bahpver\x001.2\0T1234\0\0"),
            "\"MakerNotes:BAHPVer\": \"1.2 T1234\"",
        ),
        (
            "optics.mp4",
            part(b"optics\0FOL18\0a"),
            "\"MakerNotes:Optics\": \"FOL18 a\"",
        ),
        (
            "part number.mp4",
            part(b"T1234\0b"),
            "\"MakerNotes:PartNumber\": \"T1234 b\"",
        ),
        (
            "serial.mp4",
            mp4(serial, &block(0x90, &[(0x7e, b"49033333")])),
            "\"MakerNotes:CameraSerialNumber\": 49033333",
        ),
        (
            "params.mp4",
            mp4(
                params,
                &floats(&[0., 293.15, 294.0, 0.95, 1.0, 0.5, 0.99, 293.15, 1.0]),
            ),
            "\"MakerNotes:ObjectDistance\": \"1.00 m\"",
        ),
        (
            "gps.mp4",
            mp4(gps, &floats(&[0., -37.5, 122.25, -12.3456])),
            "\"MakerNotes:GPSAltitude\": \"-12.34 m\"",
        ),
        (
            "more.mp4",
            mp4(more, &block(20, &[(5, b"FOL18")])),
            "\"MakerNotes:LensModel\": \"FOL18\"",
        ),
        (
            "units.mp4",
            mp4(units, b"\0\0\0\0C\0m\0\0"),
            "\"FLIR:Units\": [\"C\",\"m\"]",
        ),
        (
            "no units.mp4",
            mp4(units, &[0; 4]),
            "\"File:FileType\": \"MP4\"",
        ),
        (
            "thumbnail.mp4",
            mp4(thumb, b"\0\0\0\0\xff\xd8\xff\xdb"),
            "ThumbnailImage",
        ),
    ]);
    let dir = Scratch::new();
    let cause = unsupported_cause(&dir.write("a.mp4", &mp4(units, &[0; 3])));
    assert!(cause.contains("short FLIR Units"), "{cause}");
}
