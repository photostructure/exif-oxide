//! ProcessFotoStation against vendored ExifTool: whole files with FotoStation
//! trailers.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::quicktime_tests::{literal, photostructure};
use crate::request_tests::vendored;
use crate::sony_tests::{check_files, jpeg_from};

/// A record of this tag, saying that it is `more` bytes longer than it is.
fn record(tag: u16, data: &[u8], more: i64) -> Vec<u8> {
    let size = (data.len() as i64 + 10 + more) as u32;
    let footer = [
        &tag.to_be_bytes()[..],
        &size.to_be_bytes(),
        b"\xa1\xb2\xc3\xd4",
    ];
    [data, &footer.concat()].concat()
}

/// A SoftEdit record of these numbers.
fn soft_edit(values: &[i32]) -> Vec<u8> {
    let data: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
    record(2, &data, 0)
}

const IPTC: &[u8] = b"\x1c\x02\0\0\x02\0\x02\x1c\x02\x05\0\x04name";
const EDIT: [i32; 13] = [
    640,
    480,
    3,
    72000,
    9000,
    0x1122_2211,
    1500,
    0,
    98765,
    100_000,
    0,
    -4500,
    0,
];
const CANON: &str = "\"EXIF:Make\": \"Canon\"";
const ROTATION: &str = "\"FotoStation:Rotation\": 270";

/// A JPEG with these trailers.
fn jpeg(trailers: &[Vec<u8>]) -> Vec<u8> {
    [jpeg_with(&[]), trailers.concat()].concat()
}

// Each record, in both orders and repeated; ones that the table lacks; and
// numbers of every sign.
#[test]
fn records_match_perl() {
    let iptc = record(1, IPTC, 0);
    let edit = soft_edit(&EDIT);
    let image = record(3, b"\xff\xd8\xff\xdbab", 0);
    let not_image = record(4, b"not a jpeg", 0);
    let edits = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl".to_vec();
    let color = "\"PhotoMechanic:ColorClass\"";
    check_files(&[
        (
            "iptc",
            jpeg(&[iptc.clone()]),
            "\"IPTC:ObjectName\": \"name\"",
        ),
        ("edit", jpeg(&[edit.clone()]), ROTATION),
        (
            "all",
            jpeg(&[iptc.clone(), edit.clone(), image.clone(), not_image.clone()]),
            "\"FotoStation:PreviewImage\": \"(Binary data 10 bytes",
        ),
        (
            "all reversed",
            jpeg(&[not_image, image, edit.clone(), iptc.clone()]),
            "\"FotoStation:ThumbnailImage\": \"(Binary data 6 bytes",
        ),
        (
            "negative",
            jpeg(&[soft_edit(&EDIT.map(|v| -v))]),
            "\"FotoStation:CropLeft\"",
        ),
        (
            "limits",
            jpeg(&[soft_edit(&[i32::MIN; 12])]),
            "\"FotoStation:CropTop\"",
        ),
        (
            "zeros",
            jpeg(&[soft_edit(&[0; 12])]),
            "\"FotoStation:Rotation\": 0",
        ),
        ("short", jpeg(&[soft_edit(&EDIT[..5])]), ROTATION),
        (
            "odd",
            jpeg(&[record(2, b"\0\0\0\x01\0\0", 0)]),
            "\"FotoStation:OriginalImageWidth\": 1",
        ),
        (
            "empty",
            jpeg(&[1, 2, 3, 4].map(|tag| record(tag, b"", 0))),
            "\"FotoStation:PreviewImage\"",
        ),
        (
            "unknown",
            jpeg(&[
                edit.clone(),
                record(0, b"a", 0),
                record(5, b"b", 0),
                record(0xffff, b"c", 0),
            ]),
            ROTATION,
        ),
        ("twice", jpeg(&[soft_edit(&[1, 2]), edit.clone()]), ROTATION),
        (
            "before another",
            jpeg(&[edit.clone(), edits.clone()]),
            color,
        ),
        ("after another", jpeg(&[edits, edit.clone()]), color),
        (
            "junk before",
            jpeg(&[b"junk".to_vec(), edit.clone()]),
            ROTATION,
        ),
        (
            "newline after",
            jpeg(&[edit.clone(), b"\n".to_vec()]),
            CANON,
        ),
        (
            "junk between",
            jpeg(&[edit, b"junk".to_vec(), iptc]),
            "\"IPTC:ObjectName\"",
        ),
    ]);
}

// Sizes that are too small, reach before the end of the image, or are larger
// than the file.
#[test]
fn sizes_match_perl() {
    let edit = soft_edit(&EDIT);
    let size = |size: i64| record(3, b"\xff\xd8\xff", size - 13);
    let jpeg_len = jpeg(&[]).len() as i64;
    let mut cases = Vec::new();
    for n in [0, 1, 9, 10, 11, 12, 14, 65] {
        cases.push((format!("{n}"), jpeg(&[edit.clone(), size(n)])));
    }
    for n in [
        40,
        jpeg_len + 12,
        jpeg_len + 13,
        jpeg_len + 14,
        1 << 31,
        0xffff_ffff,
    ] {
        cases.push((format!("alone {n}"), jpeg(&[size(n)])));
    }
    cases.push(("no size".into(), jpeg(&[b"\xa1\xb2\xc3\xd4".to_vec()])));
    cases.push(("only it".into(), [&b"\xff\xd8"[..], &size(13)].concat()));
    let dir = Scratch::new();
    let files: Vec<_> = cases
        .iter()
        .map(|(name, data)| dir.write(&format!("{name}.jpg"), data))
        .collect();
    check_session(&files, "-all");
}

// After TIFF data, and ExifTool's own sample, with both commands.
#[test]
fn other_files_match_perl() {
    let tiff = &jpeg_from("Acme", "A1", &[], |_| Vec::new())[12..];
    let dir = Scratch::new();
    let trailer = [record(1, IPTC, 0), soft_edit(&EDIT)].concat();
    let tiff = dir.write("a.tif", &[tiff, &trailer].concat());
    let sample = PathBuf::from(vendored("FotoStation.jpg"));
    let commands = [&tiff, &sample]
        .map(|f| [literal(f), photostructure(f)])
        .concat();
    let out = check_commands(&commands);
    assert_eq!(out.matches("\"FotoStation:Rotation\"").count(), 3, "{out}");
    check_commands(&commands.into_iter().rev().collect::<Vec<_>>());
}
