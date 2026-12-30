//! MinoltaRaw.pm's ProcessMRW against vendored ExifTool: whole MRW files, and
//! original ARW files of the Sony DSLR-A100, which hold an MRW block, read by
//! both and compared.

use crate::exif_tests::{tiff_with, Entry};
use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::replay::tests::repo;
use crate::sony_tests::{ifd, mrw, u16s, u32s};

/// The options of a read of every tag with the image data hash.
const HASH: &str = "-j -struct -G -all -api requesttags=imagedatahash";

/// Read each (name, file, expected text) in one session with `options`, and
/// require the text in ExifTool's output for that file; then read them all
/// again in the reverse order without the image data hash.
fn check(extension: &str, options: &str, cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let command = |options: &str, (name, data, _): &(&str, Vec<u8>, &str)| -> Vec<String> {
        let file = dir.write(&format!("{}.{extension}", name.replace(' ', "_")), data);
        let args = options.split(' ').map(String::from);
        args.chain([file.to_str().expect("path").into()]).collect()
    };
    let mut commands: Vec<_> = cases.iter().map(|case| command(options, case)).collect();
    let rest = cases.iter().rev();
    commands.extend(rest.map(|case| command("-j -struct -G -fast -all", case)));
    let out = check_commands(&commands);
    for ((name, _, expected), out) in cases.iter().zip(out.split("}]\n")) {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

/// The TIFF information of an MRW file from this model.
fn ttw(model: &str, more: &[Entry]) -> Vec<u8> {
    let model = [model.as_bytes(), b"\0"].concat();
    let mut entries: Vec<Entry> = vec![
        (0x10f, 2, 21, b"Minolta Co., Ltd.\0\0\0\0"),
        (0x110, 2, model.len() as u32, &model),
    ];
    entries.extend(more);
    tiff_with("MM", &entries, &[(0x8769, &[(0x8827, 3, 1, b"\0\x64")])])
}

fn prd() -> Vec<u8> {
    let sizes: Vec<u8> = [2456u16, 3272, 2448, 3264]
        .iter()
        .flat_map(|n| n.to_be_bytes())
        .collect();
    let rest = [12, 12, 89, 0, 0, 0, 0, 1];
    [b"27200001", &sizes[..], &rest].concat()
}

/// Requested image format settings: small numbers, and `mode` as the color
/// mode.
fn rif(mode: u8) -> Vec<u8> {
    let mut data: Vec<u8> = (0..90).map(|i| i % 7).collect();
    data[4] = 0x82;
    data[6] = 64;
    data[7] = mode;
    data
}

const WBG: [u8; 12] = [2, 2, 2, 2, 1, 144, 1, 0, 1, 0, 1, 144];

// The segments of files from a Minolta, a DiMAGE A200, which has other tags,
// and a camera without PRD, and the image data after them.
#[test]
fn mrw_files_match_perl() {
    let file = |order, segments: &[(&[u8; 4], Vec<u8>)]| {
        [mrw(order, None, segments), vec![7; 70_000]].concat()
    };
    let segments = |ttw: Vec<u8>| {
        vec![
            (b"\0PRD", prd()),
            (b"\0TTW", ttw),
            (b"\0WBG", WBG.to_vec()),
            (b"\0RIF", rif(4)),
            (b"\0CSA", vec![0; 12]),
        ]
    };
    let a2 = segments(ttw("DiMAGE A2", &[]));
    let no_prd: Vec<_> = a2[1..].to_vec();
    let mut backwards = a2.clone();
    backwards.reverse();
    // (the A200's thumbnail offset counts from the start of the file, plus
    // that of the TIFF information: a 16-byte header and segment header, the
    // 24 bytes of PRD, and another segment header)
    let a200 = |strips: &[u8]| {
        let thumbnail = (16 + 24 + 8 + 100u32).to_be_bytes();
        let more: [Entry; 4] = [
            (0x111, 4, strips.len() as u32 / 4, strips),
            (0x117, 4, strips.len() as u32 / 4, strips),
            (0x201, 4, 1, &thumbnail),
            (0x202, 4, 1, b"\0\0\0\x20"),
        ];
        file(b"M", &segments(ttw("DiMAGE A200", &more)))
    };
    check(
        "mrw",
        HASH,
        &[
            (
                "A2",
                file(b"M", &a2),
                "\"MakerNotes:ColorMode\": \"Adobe RGB\"",
            ),
            ("A2 hash", file(b"M", &a2), "\"File:ImageDataHash\": \""),
            (
                "no PRD",
                file(b"M", &no_prd),
                "\"MakerNotes:WB_RGGBLevels\": \"400 256 256 400\"",
            ),
            (
                "backwards",
                file(b"M", &backwards),
                "\"MakerNotes:FirmwareID\": 27200001",
            ),
            (
                "A200",
                a200(b"\0\x10\0\0"),
                "\"MakerNotes:WB_GBRGLevels\": \"400 256 256 400\"",
            ),
            (
                "A200 thumbnail",
                a200(b"\0\x10\0\0"),
                "\"EXIF:ThumbnailOffset\": 100",
            ),
            (
                "A200 strips",
                a200(b"\0\x10\0\0\0\0\0\x01"),
                // ("4096 16777216")
                "\"EXIF:StripOffsets\": \"(Binary data 13 bytes",
            ),
            (
                "little endian",
                file(b"I", &a2),
                "\"MakerNotes:SensorHeight\": 38921",
            ),
            (
                "not a TIFF",
                file(b"M", &segments(b"not a TIFF".to_vec())),
                "\"MakerNotes:WBScale\": \"2 2 2 2\"",
            ),
            (
                "empty segments",
                file(
                    b"M",
                    &[(b"\0TTW", vec![]), (b"\0PRD", vec![]), (b"\0RIF", vec![])],
                ),
                "\"File:FileType\": \"MRW\"",
            ),
        ],
    );
}

// Lengths that don't add up, or that go past the end of the file.
#[test]
fn bad_mrw_files_match_perl() {
    let parts = [(b"\0PRD", prd()), (b"\0CSA", vec![0; 12])];
    let good = mrw(b"M", None, &parts);
    let edit = |at: usize, word: u32| {
        let mut file = [&good[..], b"image data"].concat();
        file[at..at + 4].copy_from_slice(&word.to_be_bytes());
        file
    };
    let bad = "MRW format error";
    // (the lengths of the header, of PRD at 12, and of CSA at 44)
    check(
        "mrw",
        HASH,
        &[
            ("good", edit(4, 52), "\"File:ImageDataHash\": \""),
            ("no segments", edit(4, 0), "\"File:ImageDataHash\": \""),
            ("one segment", edit(4, 32), "\"File:ImageDataHash\": \""),
            ("ends in a header", edit(4, 36), bad),
            ("ends in a segment", edit(4, 20), bad),
            ("ends past the end", edit(4, u32::MAX), bad),
            ("long PRD", edit(12, 100), bad),
            ("longest PRD", edit(12, u32::MAX), bad),
            ("short PRD", edit(12, 9), bad),
            ("long skip", edit(44, 40), bad),
            ("longest skip", edit(44, u32::MAX), bad),
            ("cut", good[..30].to_vec(), bad),
            ("cut after the header", good[..8].to_vec(), bad),
            ("empty", mrw(b"M", None, &[]), "\"File:FileType\": \"MRW\""),
        ],
    );
}

#[test]
fn own_file_matches_perl() {
    let file = repo().join("third-party/exiftool/t/images/Minolta.mrw");
    let file = std::fs::read(file).expect("Minolta.mrw");
    let model = "\"EXIF:Model\": \"DiMAGE A2\"";
    let preview = "\"MakerNotes:PreviewImage\": \"(Binary data 26 bytes";
    check(
        "mrw",
        HASH,
        &[("first", file.clone(), model), ("again", file, preview)],
    );
}

/// A DSLR-A100's ARW whose IFD0 has `data` (format and value) as its tag
/// 0x14a and the offset `private` as its SR2Private, then `rest`.
fn a100(data: (u16, &[u8]), private: u32, rest: &[u8]) -> Vec<u8> {
    let count = data.1.len() as u32 / if data.0 == 3 { 2 } else { 4 };
    let tiff = tiff_with(
        "II",
        &[
            (0xfe, 4, 1, b"\x01\0\0\0"),
            (0x103, 3, 1, b"\x06\0"),
            (0x10f, 2, 5, b"SONY\0"),
            (0x110, 2, 10, b"DSLR-A100\0"),
            (0x14a, data.0, count, data.1),
            (0xc634, 4, 1, &private.to_le_bytes()),
        ],
        &[],
    );
    [&tiff, rest].concat()
}

// Original files: an MRW block up to the raw data, which A100DataOffset gives.
// And files that an editor changed, or whose offsets are wrong.
#[test]
fn a100_files_match_perl() {
    let start = a100((4, &[0; 4]), 0, &[]).len() as u32;
    let block = mrw(
        b"I",
        None,
        &[
            (b"\0PRD", prd()),
            (b"\0WBG", WBG.to_vec()),
            (b"\0RIF", rif(4)),
        ],
    );
    let end = start + block.len() as u32;
    let raw = vec![0xff; 70_000];
    let whole = [&block[..], &raw].concat();
    let file = |data: u32| a100((4, &data.to_le_bytes()), start, &whole);
    let sub_ifd = |entries: &[crate::sony_tests::Entry]| {
        let rest = [&block[..], &ifd(end as usize, entries)].concat();
        a100((4, &end.to_le_bytes()), start, &rest)
    };
    let out_of_order = [(0x101, 3, u16s(&[48])), (0x100, 3, u16s(&[64]))];
    let edited = [&ifd(start as usize, &[(0x7201, 4, u32s(&[8]))])[..], &raw].concat();
    let missing = "A100DataOffset tag is missing from A100 ARW image";
    check(
        "arw",
        HASH,
        &[
            ("original", file(end), "\"MakerNotes:RawDataLength\": "),
            ("original hash", file(end), "\"File:ImageDataHash\": \""),
            (
                "offset",
                file(end),
                &format!("\"EXIF:A100DataOffset\": {end}"),
            ),
            (
                "raw data past the end",
                file(end + 70_001),
                "Error reading MRW directory",
            ),
            (
                "raw data after the end of the block",
                file(end + 100),
                "\"MakerNotes:RawDataLength\": ",
            ),
            ("raw data in the block", file(end - 100), "MRW format error"),
            (
                "raw data at the block",
                file(start),
                "Error reading MRW directory",
            ),
            (
                "raw data before the block",
                file(8 + 1),
                "Error reading MRW directory",
            ),
            ("offset 0", file(0), missing),
            ("a SubIFD", sub_ifd(&out_of_order), missing),
            (
                "one entry",
                sub_ifd(&out_of_order[..1]),
                "\"MakerNotes:SensorWidth\": ",
            ),
            (
                "an entry without a format",
                {
                    let mut file = sub_ifd(&out_of_order);
                    let at = end as usize + 2 + 12 + 2;
                    file[at..at + 2].fill(0);
                    file
                },
                "\"MakerNotes:SensorWidth\": ",
            ),
            (
                "an entry without values",
                {
                    let mut file = sub_ifd(&out_of_order);
                    let at = end as usize + 2 + 4;
                    file[at..at + 4].fill(0);
                    file
                },
                "\"MakerNotes:SensorWidth\": ",
            ),
            (
                "a directory in place of the block",
                a100((4, &end.to_le_bytes()), start, &edited),
                "Unexpected A100DataOffset tag",
            ),
        ],
    );
}

// A thumbnail offset 0x10000 too low, corrected when the image is read and
// there is a JPEG there.
#[test]
fn a100_thumbnails_match_perl() {
    let start = a100((4, &[0; 4]), 0, &[]).len();
    let file = |offset: u32, at: usize| {
        let ifd1 = ifd(
            start,
            &[(0x201, 4, u32s(&[offset])), (0x202, 4, u32s(&[8]))],
        );
        let mut file = a100((4, b"\x09\0\0\0"), 0, &ifd1);
        // (IFD0 has 6 entries, and then its pointer to IFD1)
        let next = 8 + 2 + 6 * 12;
        file[next..next + 4].copy_from_slice(&(start as u32).to_le_bytes());
        // (a tag ExifTool doesn't know in place of SR2Private, whose warning
        // would come first)
        file[next - 12..next - 10].fill(0xfe);
        file.resize(0x30000, 1);
        file[at..at + 8].copy_from_slice(b"\xff\xd8\xff\xdbabcd");
        file
    };
    let options = "-j -struct -G -all -api requesttags=ThumbnailImage";
    let warning = "Adjusted incorrect A100 ThumbnailOffset";
    let invalid = "ThumbnailImage is not a valid JPEG image";
    check(
        "arw",
        options,
        &[
            (
                "right",
                file(0x8000, 0x8000),
                "\"EXIF:ThumbnailOffset\": 32768",
            ),
            ("wrong", file(0x8000, 0x18000), warning),
            (
                "wrong offset",
                file(0x8000, 0x18000),
                "\"EXIF:ThumbnailOffset\": 98304",
            ),
            ("nothing there", file(0x8000, 0x20000), invalid),
            ("too high", file(0x10000, 0x20000), invalid),
        ],
    );
}

// Two numbers in place of the offset, which Perl warns about on stderr.
#[test]
fn other_a100_files_are_unsupported() {
    let start = a100((3, &[0; 4]), 0, &[]).len() as u32;
    let block = mrw(b"I", None, &[(b"\0PRD", prd())]);
    let file = a100((3, &[0xff, 0xff, 1, 0]), start, &block);
    let dir = Scratch::new();
    let why = unsupported_cause(&dir.write("two.arw", &file));
    assert!(why.contains("A100DataOffset that isn't a number"), "{why}");
}
