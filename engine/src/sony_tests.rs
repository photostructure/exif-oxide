//! Sony.pm ports against vendored ExifTool: whole JPEG files whose maker
//! notes hold the values corpus files don't, read by both and compared.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::perl::PerlError;

/// (tag, format code, value) for an IFD entry.
pub(crate) type Entry = (u16, u16, Vec<u8>);

/// A little-endian IFD at `start` with its longer values after it, at
/// offsets from the start of the TIFF data.
pub(crate) fn ifd(start: usize, entries: &[Entry]) -> Vec<u8> {
    let mut dir = u16::try_from(entries.len()).unwrap().to_le_bytes().to_vec();
    let mut data: Vec<u8> = Vec::new();
    let data_start = start + 2 + 12 * entries.len() + 4;
    for (tag, format, value) in entries {
        let size = [0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8, 4][*format as usize];
        dir.extend(tag.to_le_bytes());
        dir.extend(format.to_le_bytes());
        dir.extend(((value.len() / size) as u32).to_le_bytes());
        if value.len() <= 4 {
            let mut inline = value.clone();
            inline.resize(4, 0);
            dir.extend(inline);
        } else {
            dir.extend(((data_start + data.len()) as u32).to_le_bytes());
            data.extend(value);
        }
    }
    dir.extend([0; 4]);
    dir.extend(data);
    dir
}

/// A JPEG with only an Exif segment: `make`, `model`, `exif` in the
/// ExifIFD, and the maker note `note` makes from its offset.
pub(crate) fn jpeg_from(
    make: &str,
    model: &str,
    exif: &[Entry],
    note: impl Fn(usize) -> Vec<u8>,
) -> Vec<u8> {
    let ascii = |s: &str| [s.as_bytes(), b"\0"].concat();
    let ifd0 = |exif_start: usize| {
        let entries = [
            (0x10f, 2, ascii(make)),
            (0x110, 2, ascii(model)),
            (0x8769, 4, (exif_start as u32).to_le_bytes().to_vec()),
        ];
        ifd(8, &entries)
    };
    let exif_start = 8 + ifd0(0).len();
    let exif_ifd = |note: Vec<u8>| {
        let mut entries = vec![(0x927c, 7, note)];
        entries.extend_from_slice(exif);
        entries.sort_by_key(|e| e.0);
        ifd(exif_start, &entries)
    };
    // the maker note's data comes after the data of the tags before it
    let before: usize = exif
        .iter()
        .filter(|e| e.0 < 0x927c && e.2.len() > 4)
        .map(|e| e.2.len())
        .sum();
    let note_start = exif_start + 2 + 12 * (exif.len() + 1) + 4 + before;
    let tiff = [
        b"II*\0\x08\0\0\0",
        &ifd0(exif_start)[..],
        &exif_ifd(note(note_start)),
    ]
    .concat();
    let len = u16::try_from(2 + 6 + tiff.len()).unwrap().to_be_bytes();
    [
        b"\xff\xd8\xff\xe1",
        &len[..],
        b"Exif\0\0",
        &tiff,
        b"\xff\xda\0\x02\xff\xd9",
    ]
    .concat()
}

/// `jpeg_from` a Sony camera.
fn jpeg(model: &str, exif: &[Entry], note: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    jpeg_from("SONY", model, exif, note)
}

/// A MakerNoteSony JPEG with these Sony::Main entries.
fn sony_jpeg(model: &str, exif: &[Entry], entries: &[Entry]) -> Vec<u8> {
    jpeg(model, exif, |start| {
        [b"SONY DSC \0\0\0", &ifd(start + 12, entries)[..]].concat()
    })
}

pub(crate) fn u16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub(crate) fn u32s(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Read each (name, JPEG, expected text) in one session, and require the
/// text in ExifTool's output for that file.
pub(crate) fn check_files(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let files: Vec<PathBuf> = cases
        .iter()
        .map(|(name, data, _)| dir.write(&format!("{}.jpg", name.replace(' ', "_")), data))
        .collect();
    let out = check_session(&files, "-all");
    let outputs: Vec<&str> = out.split("}]\n").collect();
    for ((name, _, expected), out) in cases.iter().zip(outputs) {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// Sony::Main tags whose conversions are hand ports, or whose Conditions
// read the value (Get16u).
#[test]
fn main_tags_match_perl() {
    let pixel_shift = |a: u32, b: u8, c: u8| [&a.to_le_bytes()[..], &[b, c]].concat();
    let main = |entries: &[Entry]| sony_jpeg("ILCE-7RM4", &[(0x920a, 5, u32s(&[50, 1]))], entries);
    check_files(&[
        (
            "single shot",
            main(&[(0x202f, 7, vec![0; 6])]),
            "\"MakerNotes:PixelShiftInfo\": \"n/a\"",
        ),
        (
            "second shot of 16",
            main(&[(0x202f, 7, pixel_shift(0x1234_5678, 2, 16))]),
            ", Shot 2/16 (0x48)\"",
        ),
        (
            "composed of 4",
            main(&[(0x202f, 7, pixel_shift(0x0001_2345, 0, 4))]),
            ", Composed 4-shot (0x0)\"",
        ),
        (
            "focus frame",
            main(&[
                (0x2026, 9, u32s(&[1500, (-250i32) as u32])),
                (0x2037, 3, u16s(&[105, 98, 257])),
                (0xb000, 1, vec![0, 0, 0, 2]),
            ]),
            "\"MakerNotes:FocusFrameSize\": \"105x 98\"",
        ),
        (
            "no focus frame",
            main(&[(0x2037, 3, u16s(&[105, 98, 0]))]),
            "\"MakerNotes:FocusFrameSize\": \"n/a\"",
        ),
        (
            "serial number",
            main(&[(0x2031, 2, b"01020304\0".to_vec())]),
            "\"MakerNotes:SerialNumber\": \"04030201\"",
        ),
        (
            "other strings",
            main(&[
                (0xb020, 2, b"Other style\0".to_vec()),
                (0xb04a, 3, u16s(&[17])),
            ]),
            "\"MakerNotes:CreativeStyle\": \"Other style\"",
        ),
        (
            "image size",
            main(&[(0xb02b, 4, u32s(&[3000, 4000]))]),
            "\"MakerNotes:FullImageSize\": \"4000x3000\"",
        ),
    ]);
}

// ProcessExif on a maker note whose entry count runs past the data: it reads
// the entries there is room for.
#[test]
fn maker_note_with_a_bad_entry_count_matches_perl() {
    let entries = [(0x0102, 4, u32s(&[2])), (0xb041, 3, u16s(&[6]))];
    let note = |start: usize| {
        let mut dir = ifd(start + 12, &entries);
        dir[..2].copy_from_slice(&u16s(&[100]));
        [b"SONY DSC \0\0\0", &dir[..]].concat()
    };
    check_files(&[(
        "bad count",
        jpeg("DSC-H200", &[], note),
        "Bad MakerNotes directory",
    )]);
    check_files(&[(
        "read anyway",
        jpeg("DSC-H200", &[], note),
        "\"MakerNotes:Quality\": \"Fine\"",
    )]);
}

/// Bytes as Sony stores them: Sony.pm `Decipher` with a true second argument.
fn encipher(data: &[u8]) -> Vec<u8> {
    let mut table = [0; 256];
    for c in 0..=255u8 {
        let mut b = [c];
        crate::sony::decipher(&mut b);
        table[usize::from(b[0])] = c;
    }
    data.iter().map(|&b| table[usize::from(b)]).collect()
}

/// `len` enciphered bytes whose first are `start` as stored.
fn block(start: &[u8], byte: impl Fn(usize) -> u8, len: usize) -> Vec<u8> {
    let data: Vec<u8> = (start.len()..len).map(byte).collect();
    [start, &encipher(&data)].concat()
}

// Every enciphered block, for models that choose different variants of it,
// alone in a file.
#[test]
fn enciphered_blocks_match_perl() {
    let models = [
        "DSC-HX9V",
        "DSC-RX100",
        "DSC-RX100M3",
        "DSC-RX100M7",
        "ILCA-99M2",
        "ILCE-1",
        "ILCE-6700",
        "ILCE-7M2",
        "ILCE-7M4",
        "ILCE-7M5",
        "ILCE-7RM2",
        "ILCE-7RM3",
        "ILCE-7SM3",
        "ILCE-9",
        "ILME-FX2",
        "NEX-5N",
        "SLT-A77V",
        "Stellar",
    ];
    // (the Ver9401 that has its ISOInfo at 0x03e2)
    let iso_info = encipher(&[181]);
    // the first bytes each variant's Condition takes
    let blocks: [(u16, &[u8], usize); 23] = [
        (0x2010, b"", 7000),
        (0x202a, b"\x01", 0x400),
        (0x900b, b"\xae", 0x100),
        (0x9050, b"\0\0\0\0\0", 0x400),
        (0x9400, b"\x07", 0x100),
        (0x9400, b"\x0c", 0x100),
        (0x9400, b"\x23", 0x100),
        (0x9401, b"", 0x800),
        (0x9401, &iso_info, 0x800),
        (0x9402, b"", 0x100),
        (0x9402, b"\x01\x01\xff", 0x100),
        (0x9403, b"", 0x100),
        (0x9404, b"\x40\0\0\x01", 0x100),
        (0x9404, b"\xe7\0\0\x08", 0x100),
        (0x9404, b"\xb6\0\0\x01", 0x100),
        (0x9405, b"\x1b", 0x800),
        (0x9405, b"\x3a", 0x800),
        (0x9406, b"\x01\0\x08", 0x100),
        (0x9406, b"\x40", 0x100),
        (0x940a, b"", 0x100),
        (0x940c, b"", 0x200),
        (0x940e, b"", 0x2480),
        (0x9416, b"", 0x1000),
    ];
    let dir = Scratch::new();
    let mut files = Vec::new();
    for model in models {
        for (i, (tag, start, len)) in blocks.iter().enumerate() {
            for (j, step) in [0, 7].into_iter().enumerate() {
                let data = block(start, |n| (n * step + step) as u8, *len);
                let name = format!("{model}-{tag:x}-{i}-{j}.jpg");
                files.push(dir.write(&name, &sony_jpeg(model, &[], &[(*tag, 7, data)])));
            }
        }
    }
    let out = check_session(&files, "-all");
    for tag in [
        "AFMicroAdj",
        "AmbientTemperature",
        "BatteryLevelGrip2",
        "CameraTemperature",
        "FocalPlaneAFPointsUsed",
        "ISOAutoMax",
        "LensMount",
        "LensSpecFeatures",
        "ShutterCount",
        "SonyDateTime2",
        "SonyTimeMinSec",
        "TiffMeteringImage",
    ] {
        assert!(out.contains(&format!("\"MakerNotes:{tag}\"")), "{tag}");
    }
}

/// An ARW of `model` whose SR2Private IFD holds `private(start)`, int32u
/// values, and which ends with `block`, at `start`.
fn arw(model: &str, private: impl Fn(u32) -> Vec<(u16, Vec<u32>)>, block: &[u8]) -> Vec<u8> {
    let model = [model.as_bytes(), b"\0"].concat();
    let tiff = |start: usize| {
        let private: Vec<(u16, Vec<u8>)> = private(start as u32)
            .into_iter()
            .map(|(tag, values)| (tag, u32s(&values)))
            .collect();
        let private: Vec<crate::exif_tests::Entry> = private
            .iter()
            .map(|(tag, value)| (*tag, 4, value.len() as u32 / 4, &value[..]))
            .collect();
        crate::exif_tests::tiff_with(
            "II",
            &[
                (0xfe, 4, 1, b"\x01\0\0\0"),
                (0x103, 3, 1, b"\x06\0"),
                (0x10f, 2, 5, b"SONY\0"),
                (0x110, 2, model.len() as u32, &model),
            ],
            &[(0x14a, &[(0x100, 3, 1, b"\x40\0")]), (0xc634, &private)],
        )
    };
    let start = tiff(0).len();
    [&tiff(start)[..], block].concat()
}

// SetARW and ProcessSR2: the file type, the encrypted SubIFDs with an
// SR2DataIFD, and SR2SubIFD pointers that can't be followed.
#[test]
fn arw_private_data_matches_perl() {
    const KEY: u32 = 0x4433_2211;
    // the offsets in the encrypted block are file offsets
    let start = arw("ILCE-7M3", |s| sr2(s, 0), b"").len();
    fn sr2(start: u32, len: usize) -> Vec<(u16, Vec<u32>)> {
        let second = start + if len > 0 { SECOND } else { 0 };
        vec![
            (0x7200, vec![start, second]),
            (0x7201, vec![len as u32]),
            (0x7221, vec![KEY]),
        ]
    }
    const SECOND: u32 = 0x60;
    let levels = u16s(&[2876, 1024, 1024, 1296]);
    let first = ifd(
        start,
        &[
            (0x7313, 8, levels),
            (0x74c0, 4, u32s(&[start as u32 + 0x40])),
        ],
    );
    let data_ifd = ifd(start + 0x40, &[(0x7770, 3, u16s(&[2]))]);
    let second = ifd(start + SECOND as usize, &[(0x7480, 8, u16s(&[1, 2, 3, 4]))]);
    let mut block = first;
    block.resize(0x40, 0);
    block.extend(data_ifd);
    block.resize(SECOND as usize, 0);
    block.extend(second);
    block.resize(block.len().next_multiple_of(4), 0);
    let len = block.len();
    crate::sony::decrypt(&mut block, len, KEY);

    let whole = arw("ILCE-7M3", |s| sr2(s, len), &block);
    let no_key = arw(
        "ILCE-7M3",
        |s| {
            let mut private = sr2(s, len);
            private.pop();
            private
        },
        &block,
    );
    let too_long = arw("ILCE-7M3", |s| sr2(s, len + 1), &block);
    let dir = Scratch::new();
    for (name, data, expected) in [
        (
            "levels.arw",
            &whole,
            "\"MakerNotes:WB_RGGBLevels\": \"2876 1024 1024 1296\"",
        ),
        ("data.arw", &whole, "\"MakerNotes:ColorMode\": 2"),
        (
            "second.arw",
            &whole,
            "\"MakerNotes:WB_RGBLevelsDaylight\": \"1 2 3 4\"",
        ),
        ("type.tif", &whole, "\"File:FileType\": \"ARW\""),
        ("no_key.arw", &no_key, "\"MakerNotes:SR2SubIFDLength\""),
        ("too_long.arw", &too_long, "Error reading SR2 data"),
    ] {
        let out = check_session(&[dir.write(name, data)], "-all");
        assert!(out.contains(expected), "{name}: {out}");
    }
    // the A100's raw data pointer and MRW block
    let mrw = arw("ILCE-7M3", |_| vec![], b"");
    let at = mrw.windows(4).rposition(|w| w == [0; 4]).unwrap();
    let mut mrw = mrw;
    mrw[at - 2..at + 2].copy_from_slice(b"\0MRI");
    for (name, data, expected) in [
        (
            "a100.arw",
            arw("DSLR-A100", |s| sr2(s, len), &block),
            "Unexpected A100DataOffset tag",
        ),
        ("mrw.arw", mrw, "A100DataOffset tag is missing"),
    ] {
        let out = check_session(&[dir.write(name, &data)], "-all");
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// SR2SubIFD offsets and lengths that no int32u tag holds, stored as text or
// as int32s. A negative length can't be decrypted.
#[test]
fn sr2_offsets_and_lengths_outside_32_bits_are_unsupported() {
    let private = |s| {
        vec![
            (0x7200, vec![s, s]),
            (0x7201, vec![8]),
            (0x7221, vec![0x4433_2211]),
        ]
    };
    let start = arw("ILCE-7M3", private, b"").len() as u32;
    let text = |digits: &[u8]| {
        let entry = [
            &2u16.to_le_bytes()[..],
            &(digits.len() as u32).to_le_bytes(),
            &start.to_le_bytes(),
        ];
        (entry.concat(), digits.to_vec())
    };
    let negative = [
        &9u16.to_le_bytes()[..],
        &1u32.to_le_bytes(),
        &(-4i32).to_le_bytes(),
    ];
    let dir = Scratch::new();
    for (name, tag, (entry, block)) in [
        ("offset", 0x7200u16, text(b"4294967296\0")),
        ("next", 0x7200, text(b"8 -4294967296\0")),
        ("length", 0x7201, text(b"4294967296\0")),
        ("negative", 0x7201, (negative.concat(), vec![0; 16])),
    ] {
        let mut file = arw("ILCE-7M3", private, &block);
        let int32u = [&tag.to_le_bytes()[..], &4u16.to_le_bytes()].concat();
        let at = file.windows(4).position(|w| w == int32u).unwrap();
        file[at + 2..at + 12].copy_from_slice(&entry);
        if name == "negative" {
            // offsets inside the data already read
            file[start as usize - 8..start as usize].copy_from_slice(&u32s(&[8, 8]));
        }
        let file = dir.write(&format!("{name}.arw"), &file);
        let file = file.to_str().unwrap().as_bytes();
        let answer = crate::json::exiftool_main(&[b"-j", b"-struct", b"-G", b"-all", file]);
        assert!(
            matches!(&answer, Err(PerlError::Unsupported(why)) if why.contains("32 bits")),
            "{name}"
        );
    }
}

/// An MRW block: "\0MRI" or "\0MRM", `length` for its segments, and the
/// segments, each a tag and its data.
pub(crate) fn mrw(
    order: &[u8; 1],
    length: Option<u32>,
    segments: &[(&[u8; 4], Vec<u8>)],
) -> Vec<u8> {
    let int32 = |n: u32| match order {
        b"I" => n.to_le_bytes(),
        _ => n.to_be_bytes(),
    };
    let body: Vec<u8> = segments
        .iter()
        .flat_map(|(tag, data)| [&tag[..], &int32(data.len() as u32), data].concat())
        .collect();
    let length = length.unwrap_or(body.len() as u32);
    [b"\0MR", &order[..], &int32(length), &body].concat()
}

// ProcessMRW on an ARW's MRWInfo, in both byte orders, with a segment
// ExifTool doesn't know, one that runs past the end, and a wrong length; the
// image data hash takes in what follows the segments. And an IDC directory.
#[test]
fn arw_mrw_and_idc_data_match_perl() {
    let prd = [
        b"21870002".to_vec(),
        u16s(&[2656, 4000, 2640, 3984]),
        vec![12, 12, 82, 0, 0, 0, 0, 1],
    ]
    .concat();
    let wbg = [vec![2; 4], u16s(&[600, 256, 256, 500])].concat();
    let rif = |iso: u8| {
        let mut data = vec![0u8, 1, 0xff, 2, 0x82, 1, iso, 0];
        data.resize(90, 3);
        data
    };
    let padding = (b"\0CSA", vec![0; 12]);
    let whole = |order, iso| {
        let segments = [
            (b"\0PRD", prd.clone()),
            (b"\0WBG", wbg.clone()),
            padding.clone(),
            (b"\0RIF", rif(iso)),
        ];
        mrw(order, None, &segments)
    };
    let short = mrw(b"I", Some(200), &[(b"\0PRD", prd.clone())]);
    let mut cut = whole(b"I", 72);
    cut.truncate(cut.len() - 30);
    let trailing = [whole(b"I", 72), b"left over".to_vec()].concat();
    let other = b"not an MRW block".to_vec();
    let mut commands = Vec::new();
    let dir = Scratch::new();
    for (name, block) in [
        ("little", whole(b"I", 72)),
        ("big", whole(b"M", 60)),
        ("auto_iso", whole(b"I", 255)),
        ("short", short),
        ("cut", cut),
        ("trailing", trailing),
        ("other", other),
    ] {
        // MRWInfo is an undef value of the private IFD
        let start = arw("DSLR-A200", |_| vec![(0x7250, vec![0; 2])], b"").len();
        let mut file = arw("DSLR-A200", |s| vec![(0x7250, vec![s, 0])], &block);
        // its entry: 12 bytes, then the next IFD pointer and the 8-byte value
        let entry = start - 8 - 4 - 12;
        file[entry + 2..entry + 12].copy_from_slice(
            &[
                &7u16.to_le_bytes()[..],
                &(block.len() as u32).to_le_bytes(),
                &(start as u32).to_le_bytes(),
            ]
            .concat(),
        );
        let path = dir.write(&format!("{name}.arw"), &file);
        let path = path.to_str().unwrap().to_string();
        for args in ["-all", "-all -api requesttags=imagedatahash"] {
            let mut command: Vec<String> = ["-j", "-struct", "-G"].map(String::from).into();
            command.extend(args.split(' ').map(String::from));
            command.push(path.clone());
            commands.push(command);
        }
    }
    let idc = arw(
        "DSLR-A900",
        |s| vec![(0x7240, vec![s])],
        &ifd(
            arw("DSLR-A900", |_| vec![(0x7240, vec![0])], b"").len(),
            &[
                (0x8000, 4, u32s(&[4])),
                (0x8002, 4, u32s(&[13])),
                (0x8018, 9, u32s(&[150])),
            ],
        ),
    );
    let path = dir.write("idc.arw", &idc);
    commands.push(
        ["-j", "-struct", "-G", "-all", path.to_str().unwrap()]
            .map(String::from)
            .into(),
    );
    let out = check_commands(&commands);
    for expected in [
        "\"MakerNotes:SensorWidth\": 4000",
        "\"MakerNotes:StorageMethod\": \"Padded\"",
        "\"MakerNotes:WB_RGGBLevels\": \"600 256 256 500\"",
        "\"MakerNotes:WBMode\": \"Cloudy (0)\"",
        "\"MakerNotes:ISOSetting\": 800",
        "\"MakerNotes:ISOSetting\": 283",
        "MRW format error",
        "\"File:ImageDataHash\"",
        "\"MakerNotes:PresetWhiteBalance\": \"Auto\"",
        "\"MakerNotes:BrightnessAdj\": 0.50",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
}

// ProcessEnciphered on a block ExifTool 9.04 to 9.10 enciphered twice.
#[test]
fn double_enciphered_block_matches_perl() {
    let data = encipher(&block(b"\x07", |_| 1, 0x100));
    let file = sony_jpeg("SLT-A77V", &[], &[(0x9400, 7, data)]);
    check_files(&[
        (
            "warning",
            file.clone(),
            "Some Sony metadata is double-enciphered. Write any tag to fix",
        ),
        ("value", file, "\"MakerNotes:ReleaseMode2\": \"Continuous"),
    ]);
}

// Sony::Main PreviewImage: no preview, a preview after its 32-byte header,
// data that isn't one, a long run of text, and a preview outside the EXIF
// data (undef and int8u, whose bytes come from the placeholder text).
#[test]
fn preview_images_match_perl() {
    let header = [0u8; 0x20];
    let main = |value: Vec<u8>| sony_jpeg("ILCE-7RM4", &[], &[(0x2001, 7, value)]);
    let outside = |format: u16, size: u32| {
        jpeg("ILCE-7RM4", &[], |start| {
            let mut dir = ifd(start + 12, &[(0x2001, format, vec![0; 8])]);
            dir[6..14].copy_from_slice(&u32s(&[size, 60000]));
            [b"SONY DSC \0\0\0", &dir[..]].concat()
        })
    };
    check_files(&[
        (
            "outside",
            outside(7, 5000),
            "PreviewImage\": \"(Binary data 5000 bytes",
        ),
        ("outside int8u", outside(1, 8), "\"EXIF:Model\""),
        ("none", main(b"none".to_vec()), "\"EXIF:Model\""),
        (
            "jpeg",
            main([&header[..], b"\0\xd8\xff\xdb", &[7; 60]].concat()),
            "PreviewImage\": \"(Binary data 64 bytes",
        ),
        (
            "app1",
            main([&header[..], b"\0\xd8\xff\xe1", &[7; 60]].concat()),
            "PreviewImage\": \"(Binary data 64 bytes",
        ),
        ("junk", main(vec![9; 80]), "\"EXIF:Model\""),
        (
            "text",
            main(b"Binary data".to_vec()),
            "PreviewImage\": \"(Binary data 11 bytes",
        ),
    ]);
}

// LensType and LensSpec, and the Composite LensID made from them.
#[test]
fn lenses_match_perl() {
    let lens = |model: &str, lens_type: u32, spec: [u8; 8]| {
        sony_jpeg(
            model,
            &[(0x829d, 5, u32s(&[56, 10])), (0x920a, 5, u32s(&[50, 1]))],
            &[(0xb027, 4, u32s(&[lens_type])), (0xb02a, 1, spec.to_vec())],
        )
    };
    let e_zoom = [0x02, 0x00, 0x24, 0x00, 0x70, 0x40, 0x40, 0x08];
    let none = [0; 8];
    check_files(&[
        (
            "E mount",
            lens("ILCE-7M2", 65535, e_zoom),
            "\"MakerNotes:LensSpec\": \"FE 24-70mm F4 G\"",
        ),
        (
            "E mount without a spec",
            lens("ILCE-7M2", 65535, none),
            "\"Composite:LensID\"",
        ),
        (
            "A mount shared LensType",
            lens(
                "SLT-A99V",
                128,
                [0x01, 0x00, 0x18, 0x02, 0x00, 0x35, 0x63, 0x00],
            ),
            "\"Composite:LensID\"",
        ),
        (
            "metabones",
            lens("ILCE-7M2", 0xef00 + 176, none),
            " + Canon EF Adapter\"",
        ),
        (
            "metabones with a two-byte lens type",
            lens("ILCE-7M2", 0x7800 + 0x70, none),
            "Metabones Speed Booster\"",
        ),
        (
            "speed booster ultra",
            lens("ILCE-7M2", 0xbc00 + 176, none),
            " + Metabones Speed Booster Ultra\"",
        ),
        (
            "unknown metabones lens",
            lens("ILCE-7M2", 0xef00 + 90, none),
            "\"MakerNotes:LensType\": \"Unknown (",
        ),
        (
            "unknown lens",
            lens("SLT-A99V", 0x4800, none),
            "\"MakerNotes:LensType\": \"Unknown (",
        ),
    ]);
}

/// MoreInfo data: the index, then the blocks at `offsets` (from the start),
/// `len` bytes in all, with `total` in the header's length field.
fn more_info(blocks: &[(u16, u16)], total: u16, len: usize) -> Vec<u8> {
    let mut data = u16s(&[blocks.len() as u16, total]);
    for &(tag, offset) in blocks {
        data.extend(u16s(&[tag, offset]));
    }
    let filler = data.len()..len;
    data.extend(filler.map(|i| (i % 7) as u8));
    data
}

// ProcessMoreInfo: blocks in and out of order, sharing an offset, outside
// the data, and each of its warnings.
#[test]
fn more_info_matches_perl() {
    let main = |model: &str, data: Vec<u8>| sony_jpeg(model, &[], &[(0x20, 7, data)]);
    let blocks = [(0x0001, 0x40), (0x0002, 0x180), (0x0201, 0x280)];
    let reversed = [(0x0201, 0x280), (0x0002, 0x180), (0x0001, 0x40)];
    let shared = [(0x0001, 0x40), (0x0002, 0x180), (0x0201, 0x180)];
    let outside = [(0x0001, 0x40), (0x0002, 0x180), (0x0201, 0x7000)];
    let (a580, a500) = ("DSLR-A580", "DSLR-A500");
    check_files(&[
        (
            "in order",
            main(a580, more_info(&blocks, 0x400, 0x400)),
            "\"MakerNotes:FacesDetected\"",
        ),
        (
            "A500",
            main(a500, more_info(&blocks, 0x400, 0x400)),
            "\"MakerNotes:FacesDetected\"",
        ),
        (
            "out of order",
            main(a580, more_info(&reversed, 0x400, 0x400)),
            "\"MakerNotes:FacesDetected\"",
        ),
        (
            "shared offset",
            main(a580, more_info(&shared, 0x400, 0x400)),
            "\"EXIF:Model\"",
        ),
        (
            "block outside",
            main(a580, more_info(&outside, 0x400, 0x400)),
            "\"MakerNotes:FacesDetected\"",
        ),
        (
            "too large",
            main(a580, more_info(&blocks, 0x500, 0x400)),
            "MoreInfo data length too large",
        ),
        (
            "too small",
            main(a580, more_info(&blocks, 0x200, 0x400)),
            "MoreInfo data length too small",
        ),
        (
            "truncated",
            main(a580, more_info(&blocks, 0x400, 0x400)[..14].to_vec()),
            "Truncated MoreInfo data",
        ),
        (
            "corrupted",
            main(a580, more_info(&[(1, 0x200); 51], 0x400, 0x400)),
            "Possibly corrupted MoreInfo data",
        ),
        (
            "metering image",
            main(a580, more_info(&[(0x0107, 0x10)], 0x1c30, 0x1c30)),
            "TiffMeteringImage\": \"(Binary data 7404 bytes",
        ),
    ]);
}

// The three layouts of TiffMeteringImage, which ExifTool makes a TIFF image of
// only with -b, with data above the 13 or 10 bits that cameras write too.
#[test]
fn metering_images_read_like_perl() {
    let data = |start: &[u8], len: usize| {
        let mut data: Vec<u8> = (0..len).map(|i| ((i * 7919) >> 5) as u8).collect();
        data[..start.len()].copy_from_slice(start);
        data
    };
    let more_info_header = more_info(&[(0x0107, 0x10)], 0x1c30, 0);
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (model, tag, data) in [
        ("DSLR-A200", 0x20, data(b"", 19154)),
        ("DSLR-A580", 0x20, data(&more_info_header, 0x1c30)),
        ("ILCE-6300", 0x940e, data(b"", 0x2480)),
    ] {
        let file = dir.write(
            &format!("{model}.jpg"),
            &sony_jpeg(model, &[], &[(tag, 7, data)]),
        );
        let file = file.to_str().expect("path").to_owned();
        for option in ["-b", "-s3"] {
            commands.push(vec![
                option.to_owned(),
                "-TiffMeteringImage".to_owned(),
                file.clone(),
            ]);
        }
    }
    let out = check_commands(&commands);
    assert_eq!(out.matches("II*\0").count(), 3);
    assert_eq!(out.matches("(Binary data").count(), 3);
}

// ProcessSonyPIC: text blocks, with and without the tags in them, and an
// IFD at offset 12 in either byte order.
#[test]
fn sony_pic_matches_perl() {
    let pic = |fill: &dyn Fn(usize) -> Vec<u8>| {
        jpeg("DSC-H200", &[], |start| {
            [b"SONY PIC\0\0\0\0", &fill(start)[..]].concat()
        })
    };
    let text = b"BarCode:0123456789ABCDEF, FWVer:1.05 Temp:-3 Temp:Clbt:31;Capt: 40\r\n";
    let short = b"Temp:12 only thirty-two bytes...";
    assert_eq!(short.len(), 32);
    check_files(&[
        (
            "text",
            pic(&|_| {
                [
                    &[0; 20],
                    &text[..],
                    &[0],
                    b"AFLOG and a second block of text here\0",
                ]
                .concat()
            }),
            "\"MakerNotes:TextInfo2\": \"(Binary data 37 bytes",
        ),
        (
            "too short",
            pic(&|_| [&[0; 20], &short[..], &[0]].concat()),
            "\"EXIF:Model\"",
        ),
        (
            "third block",
            pic(&|_| [&[0; 20], &text[..], &[0], &text[..], &[0], &text[..], &[0]].concat()),
            "\"MakerNotes:TextInfo3\"",
        ),
        (
            "H200 barcode",
            pic(&|_| {
                [
                    &[0; 20],
                    &b"BC:123456IP1xyz VR Enable C:1 and more text\0"[..],
                ]
                .concat()
            }),
            "\"MakerNotes:Barcode\": 123456",
        ),
        (
            "IFD",
            pic(&|start| {
                let entries = [(0x0102, 4, u32s(&[2])), (0xb041, 3, u16s(&[6]))];
                [&ifd(start + 12, &entries)[..], &[0; 8], &text[..], &[0]].concat()
            }),
            "\"MakerNotes:Quality\": \"Fine\"",
        ),
        (
            "IFD in the other byte order",
            pic(&|_| {
                // (a single entry's count is 256 in the other byte order,
                //  which ProcessSonyPIC takes for neither)
                let quality = b"\x01\x02\0\x04\0\0\0\x01\0\0\0\x02";
                let exposure_mode = b"\xb0\x41\0\x03\0\0\0\x01\0\x06\0\0";
                [
                    b"\0\x02",
                    &quality[..],
                    exposure_mode,
                    &[0; 12],
                    &text[..],
                    &[0],
                ]
                .concat()
            }),
            "\"MakerNotes:Quality\": \"Fine\"",
        ),
    ]);
}
