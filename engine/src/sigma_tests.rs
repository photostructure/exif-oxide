//! Sigma.pm's tables against vendored ExifTool: whole JPEG files whose maker
//! notes hold the values corpus files don't, read by both and compared.

use crate::sony_tests::{check_files, ifd, jpeg_from, u16s, u32s, Entry};

/// A Sigma JPEG with these Sigma::Main entries and version of the notes.
fn sigma(model: &str, version: u8, entries: &[Entry]) -> Vec<u8> {
    jpeg_from("SIGMA", model, &[], |start| {
        [
            &b"SIGMA\0\0\0\x01"[..],
            &[version],
            &ifd(start + 10, entries),
        ]
        .concat()
    })
}

fn text(tag: u16, text: &str) -> Entry {
    (tag, 2, [text.as_bytes(), b"\0"].concat())
}

// The strings Sigma Photo Pro writes, and the rationals of some cameras.
#[test]
fn settings_match_perl() {
    let settings = [
        (0xc, "Expo:+0.5", "ExposureCompensation"),
        (0xd, "Cont: -1.0", "Contrast"),
        (0xe, "Shad:+0.2", "Shadow"),
        (0xf, "High:-0.3", "Highlight"),
        (0x10, "Satu:+0.4", "Saturation"),
        (0x11, "Shar:0.0", "Sharpness"),
        (0x12, "Fill:+0.6", "X3FillLight"),
        (0x14, "CC:10", "ColorAdjustment"),
        (0x16, "Qual:12", "Quality"),
        (0x19, "2of3", "AutoBracket"),
        (0x1a, "Chro:+0.7", "ChrominanceNoiseReduction"),
        (0x1b, "Luma:-0.8", "LuminanceNoiseReduction"),
    ];
    let entries: Vec<Entry> = settings.iter().map(|(tag, s, _)| text(*tag, s)).collect();
    let bare: Vec<Entry> = settings.iter().map(|(tag, ..)| text(*tag, "1.0")).collect();
    let rationals: Vec<Entry> = [0xc, 0xd, 0xe, 0xf, 0x10, 0x11, 0x12]
        .map(|tag| (tag, 10, u32s(&[(-3i32) as u32, 10])))
        .to_vec();
    let written = sigma("SIGMA SD14", 1, &entries);
    let mut files: Vec<(&str, Vec<u8>, String)> = settings
        .iter()
        .map(|(_, _, name)| (*name, written.clone(), format!("\"MakerNotes:{name}\": ")))
        .collect();
    let value = |name: &str, value: &str| format!("\"MakerNotes:{name}\": {value}");
    files.push(("bracket", written, value("AutoBracket", "\"2 of 3\"")));
    files.push(("bare", sigma("SIGMA SD14", 1, &bare), {
        value("Contrast", "1.0")
    }));
    files.push(("rationals", sigma("SIGMA SD14", 1, &rationals), {
        value("Contrast", "-0.3")
    }));
    let files: Vec<(&str, Vec<u8>, &str)> = files
        .iter()
        .map(|(name, file, expected)| (*name, file.clone(), &expected[..]))
        .collect();
    check_files(&files);
}

// Tags whose names and values depend on the version of the notes.
#[test]
fn versions_match_perl() {
    let entries = [
        (0x1a, 4, u32s(&[1000])),
        (0x1b, 4, u32s(&[2000])),
        (0x1c, 3, u16s(&[320, 240])),
        (0x1d, 7, b"0100".to_vec()),
        (0x1e, 3, u16s(&[640, 480])),
        (0x1f, 2, b"Center\0".to_vec()),
        text(0x22, "JPG"),
        text(0x24, "0.9"),
        text(0x26, "X3F"),
        text(0x27, "1006"),
        (0x2a, 5, u32s(&[17, 1, 70, 1])),
        (0x2b, 5, u32s(&[28, 10, 45, 10])),
        text(0x30, "2.8-22"),
        (0x31, 5, u32s(&[28, 10])),
        (0x32, 5, u32s(&[1, 250])),
        text(0x33, "4000"),
        (0x35, 10, u32s(&[7, 10])),
        text(0x39, "26"),
        text(0x48, "2.8-22"),
        (0x49, 5, u32s(&[40, 10])),
        (0x4a, 5, u32s(&[1, 60])),
        text(0x4b, "16000"),
        (0x4d, 10, u32s(&[(-7i32) as u32, 10])),
        text(0x55, "27.5"),
        text(0x57, "1.02"),
    ];
    let old = |model| sigma(model, 1, &entries);
    let new = |model| sigma(model, 3, &entries);
    let lens = |value: &str| sigma("SIGMA dp2 Quattro", 4, &[text(0x27, value)]);
    let one = |entry: Entry| sigma("SIGMA fp", 3, &[entry, (0x86, 3, u16s(&[100]))]);
    check_files(&[
        (
            "old",
            old("SIGMA DP2"),
            "\"MakerNotes:PreviewImageSize\": \"320x240\"",
        ),
        (
            "old exposure",
            old("SIGMA DP2"),
            "\"MakerNotes:ExposureCompensation\": \"+0.7\"",
        ),
        (
            "old temperature",
            old("SIGMA DP2"),
            "\"MakerNotes:SensorTemperature\": \"26 C\"",
        ),
        ("SD15", old("SIGMA SD15"), "\"MakerNotes:FNumber\": 2.8"),
        (
            "new",
            new("SIGMA SD1"),
            "\"MakerNotes:PreviewImageSize\": \"640x480\"",
        ),
        (
            "new range",
            new("SIGMA DP2 Merrill"),
            "\"MakerNotes:LensFocalRange\": \"17 to 70\"",
        ),
        (
            "new temperature",
            new("SIGMA dp3 Quattro"),
            "\"MakerNotes:SensorTemperature\": 27.5",
        ),
        (
            "exposure time",
            new("SIGMA dp3 Quattro"),
            "\"MakerNotes:ExposureTime2\": \"1/63\"",
        ),
        ("lens", lens("1006"), "\"MakerNotes:LensType\": \""),
        (
            "unknown lens",
            lens("fff"),
            "\"MakerNotes:LensType\": \"Unknown (0xfff)\"",
        ),
        (
            "lens that isn't a number",
            lens("none"),
            "\"MakerNotes:LensType\": \"Unknown (none)\"",
        ),
        (
            "lens number",
            one((0x27, 3, u16s(&[0x1006]))),
            "\"MakerNotes:LensType\": \"",
        ),
        (
            "positive exposure",
            one((0x4d, 10, u32s(&[3, 10]))),
            "\"MakerNotes:ExposureCompensation\": \"+0.3\"",
        ),
        (
            "no exposure",
            one((0x4d, 10, u32s(&[0, 10]))),
            "\"MakerNotes:ExposureCompensation\": 0",
        ),
        (
            "color mode",
            one((0x2c, 4, u32s(&[1]))),
            "\"MakerNotes:ColorMode\": \"",
        ),
    ]);
}

// Sigma::WBSettings of the fp, and notes without a version.
#[test]
fn other_notes_match_perl() {
    let floats: Vec<u8> = (0..30u8)
        .flat_map(|i| (1.0 + f32::from(i) / 8.0).to_le_bytes())
        .collect();
    let levels = sigma(
        "SIGMA fp",
        3,
        &[
            (0x11f, 11, floats[..36].to_vec()),
            (0x120, 7, floats.clone()),
            (0x121, 7, floats),
        ],
    );
    check_files(&[
        (
            "levels",
            levels,
            "\"MakerNotes:WB_RGBLevelsAuto\": \"1 1.125 1.25\"",
        ),
        (
            "FOVEON",
            jpeg_from("FOVEON", "SIGMA SD9", &[], |start| {
                [b"FOVEON\0\0\x01\0", &ifd(start + 10, &[text(8, "A")])[..]].concat()
            }),
            "\"MakerNotes:ExposureMode\": \"Aperture-priority AE\"",
        ),
        (
            "invalid",
            jpeg_from("SIGMA", "BF", &[], |_| vec![1; 40]),
            "Invalid MakerNoteSigma data",
        ),
    ]);
}
