//! IdentifyTrailer, ProcessTrailers and the PhotoMechanic and NikonApp
//! trailers against vendored ExifTool: whole files read by both.

use crate::icc_profile_tests::{check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::samsung_tests::stmn;
use crate::sony_tests::{check_files, ifd, jpeg_from, u32s};

/// A PhotoMechanic trailer of these SoftEdit tags.
fn photo_mechanic(tags: &[(u8, i32)]) -> Vec<u8> {
    let mut data = Vec::new();
    for (tag, value) in tags {
        data.extend([0x1c, 2, *tag, 0, 4]);
        data.extend(value.to_be_bytes());
    }
    let size = u32::try_from(data.len()).unwrap().to_be_bytes();
    [&data[..], &size, b"cbipcbbl"].concat()
}

/// A NikonApp trailer of these (id, data) records.
fn nikon_app(records: &[(u32, &[u8])]) -> Vec<u8> {
    let mut data = b"NIKON APP\0".to_vec();
    data.resize(0x40, 0);
    for (id, record) in records {
        data.extend(id.to_be_bytes());
        data.extend(u32::try_from(record.len()).unwrap().to_be_bytes());
        data.extend(*record);
    }
    data.extend([0; 8]);
    let size = u32::try_from(data.len() + 20).unwrap().to_be_bytes();
    data.extend(size);
    data.extend(b"\0\0\0\0\0\0/NIKON APP");
    data
}

const XMP: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'>\
    <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
    <rdf:Description xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Rating='4'/>\
    </rdf:RDF></x:xmpmeta>";

/// A JPEG with these trailers.
fn jpeg(trailers: &[&[u8]]) -> Vec<u8> {
    [jpeg_with(&[]), trailers.concat()].concat()
}

const CANON: &str = "\"EXIF:Make\": \"Canon\"";
const COLOR: &str = "\"PhotoMechanic:ColorClass\": \"3 (Superior)\"";
const RATING: &str = "\"NikonApp:Rating\": 4";

#[test]
fn photo_mechanic_trailers_match_perl() {
    let good = photo_mechanic(&[
        (209, -65536),
        (215, 7),
        (216, 3),
        (221, 1),
        (222, 3),
        (230, 1),
        (239, 1000),
    ]);
    let size = |size: u32| {
        let at = good.len() - 12;
        let mut bad = good.clone();
        bad[at..at + 4].copy_from_slice(&size.to_be_bytes());
        jpeg(&[&bad])
    };
    check_files(&[
        ("all tags", jpeg(&[&good]), COLOR),
        (
            // (/cbipcbbl$/ allows a newline, so "\0\0\0c" is the size, 99)
            "a newline after it",
            jpeg(&[b"\x1c\x02\xde\0\x04\0\0\0\x03", &[0; 93], b"cbipcbbl\n"]),
            COLOR,
        ),
        ("empty", jpeg(&[&photo_mechanic(&[])]), CANON),
        ("not IPTC", jpeg(&[b"junk\0\0\0\x04cbipcbbl"]), CANON),
        (
            "negative size",
            size(0x8000_0010),
            "\"ExifTool:Warning\": \"Bad PhotoMechanic trailer\"",
        ),
        (
            "too long",
            size(0x7fff_ffff),
            "\"ExifTool:Warning\": \"Bad PhotoMechanic trailer\"",
        ),
        ("longer than it is", size(500), CANON),
    ]);
}

#[test]
fn nikon_app_trailers_match_perl() {
    let good = nikon_app(&[(1, XMP)]);
    let edit = |at: usize, bytes: &[u8]| {
        let mut bad = good.clone();
        bad[at..at + bytes.len()].copy_from_slice(bytes);
        jpeg(&[&bad])
    };
    let (end, size) = (good.len(), u32::try_from(good.len()).unwrap());
    let error = "\"ExifTool:Warning\": \"Error reading NikonApp trailer\"";
    check_files(&[
        ("XMP", jpeg(&[&good]), RATING),
        ("nothing", jpeg(&[&nikon_app(&[])]), CANON),
        ("not XMP", jpeg(&[&nikon_app(&[(1, b"text")])]), CANON),
        (
            "two records",
            jpeg(&[&nikon_app(&[(1, XMP), (2, b"a"), (1, XMP)])]),
            "\"NikonApp:Warning\": \"Unknown NikonApp record 2\"",
        ),
        (
            "larger than the file",
            edit(end - 20, &0x7fff_ffff_u32.to_be_bytes()),
            "\"ExifTool:Warning\": \"Bad NikonApp trailer size\"",
        ),
        ("too short", edit(end - 20, &0x3f_u32.to_be_bytes()), error),
        ("no header", edit(0, b"nikon"), error),
        (
            "size too large by 16",
            edit(end - 20, &(size + 16).to_be_bytes()),
            CANON,
        ),
        (
            "record too long",
            edit(0x44, &0x7fff_ffff_u32.to_be_bytes()),
            "\"NikonApp:Warning\": \"Truncated NikonApp record\"",
        ),
        (
            "negative record length",
            edit(0x44, &0x8000_0000_u32.to_be_bytes()),
            "\"NikonApp:Warning\": \"Invalid NikonApp record length\"",
        ),
    ]);
}

// Several trailers, read from the last to the first; data that isn't one
// ends the search, and so does a trailer that can't be read.
#[test]
fn several_trailers_match_perl() {
    let edits = photo_mechanic(&[(222, 3), (223, 5)]);
    let other = photo_mechanic(&[(222, 8), (217, 40)]);
    let app = nikon_app(&[(1, XMP)]);
    let bad = [b"\x80\0\0\0", &b"cbipcbbl"[..]].concat();
    check_files(&[
        ("PhotoMechanic, NikonApp", jpeg(&[&edits, &app]), COLOR),
        ("NikonApp, PhotoMechanic", jpeg(&[&app, &edits]), RATING),
        (
            "two of a kind",
            jpeg(&[&other, &edits]),
            "PhotoMechanic:CropLeft",
        ),
        ("three", jpeg(&[&app, &other, &edits]), RATING),
        ("junk first", jpeg(&[b"junk", &edits, &app]), COLOR),
        ("junk between", jpeg(&[&edits, b"junk", &app]), RATING),
        ("junk last", jpeg(&[&edits, &app, b"junk"]), CANON),
        (
            "a bad one last",
            jpeg(&[&edits, &bad]),
            "\"ExifTool:Warning\": \"Bad PhotoMechanic trailer\"",
        ),
    ]);
}

// Trailers after a second image: the MP image that an MPF segment points to,
// or a preview that maker notes do. And after the data of a TIFF file.
#[test]
fn trailers_after_other_data_match_perl() {
    let trailers = [photo_mechanic(&[(222, 3)]), nikon_app(&[(1, XMP)])].concat();
    let image = b"\xff\xd8\xff\xdb\0\x04\0\0\xff\xda\0\x02\0\0\xff\xd9";
    let multi_picture = |offset: usize| {
        let list = [
            u32s(&[0x2003_0000, 1000, 0, 0]),
            u32s(&[0x0002_0002, 16, offset as u32, 0]),
        ]
        .concat();
        let entries = [
            (0xb000, 7, b"0100".to_vec()),
            (0xb001, 4, u32s(&[2])),
            (0xb002, 7, list),
        ];
        let data = [b"MPF\0II*\0\x08\0\0\0", &ifd(8, &entries)[..]].concat();
        jpeg_with(&[(0xe2, data)])
    };
    // (its offsets are from after "MPF\0", which is at byte 6)
    let multi_picture = multi_picture(multi_picture(0).len() - 10);
    let preview = |offset: usize| stmn([offset as u32, 16], b"");
    let preview = preview(preview(0).len() - 12);
    check_files(&[
        (
            "MPF",
            [&multi_picture[..], image, &trailers].concat(),
            "\"MPF:MPImage2\": \"(Binary data 16 bytes",
        ),
        (
            "preview",
            [&preview[..], image, &trailers].concat(),
            "\"MakerNotes:PreviewImage\": \"(Binary data 16 bytes",
        ),
        (
            "MPF without its image",
            [&multi_picture[..], &trailers].concat(),
            RATING,
        ),
    ]);
    let tiff = &jpeg_from("Acme", "A1", &[], |_| Vec::new())[12..];
    let dir = Scratch::new();
    let file = dir.write("trailers.tif", &[tiff, &trailers].concat());
    let out = check_session(&[file], "-all");
    assert!(out.contains(COLOR) && out.contains(RATING), "{out}");
}

// Each type of trailer that needs an unported module, alone or before one
// that is read.
#[test]
fn unported_trailers_are_unsupported() {
    let edits = photo_mechanic(&[(222, 3)]);
    let dir = Scratch::new();
    for (name, end) in [
        ("AFCP", &b"AXS!\0\0\0\0\0\0\0\0"[..]),
        ("FotoStation", b"\xa1\xb2\xc3\xd4"),
        (
            "CanonVRD",
            &[&b"CANON OPTIONAL DATA\0"[..], &[0; 44]].concat(),
        ),
        ("MIE", b"~\0\x04\0zmie~\0\0\x06\0\0\0\x01\x10\x04"),
        ("Insta360", b"8db42d694ccc418790edff439fe026bf"),
        ("Vivo", b"\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1"),
        ("OnePlus", b"jxrs\0\0\0\0"),
    ] {
        for (n, trailers) in [&[end][..], &[end, &edits]].into_iter().enumerate() {
            let file = dir.write(&format!("{name}{n}.jpg"), &jpeg(trailers));
            assert_eq!(unsupported_cause(&file), format!("{name} trailer"));
        }
    }
}
