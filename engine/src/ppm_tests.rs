//! Portable images against vendored ExifTool: PPM, PGM and PBM files
//! (PPM.pm) and Portable FloatMaps (Other.pm). The files are made here.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::{literal, photostructure};
use crate::request_tests::{check_every_way, vendored};

/// Read each (name, file, expected text) alone and in one session, in both
/// orders, with both requests. ExifTool's answer must have the text.
pub(crate) fn check(cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let files: Vec<PathBuf> = cases
        .iter()
        .map(|(name, data, _)| dir.write(name, data))
        .collect();
    let out = check_session(&files, "-all");
    for ((name, _, expected), out) in cases.iter().zip(out.split("}]\n")) {
        assert!(out.contains(expected), "{name}: no {expected} in {out}");
    }
    check_every_way(files.iter().map(|f| literal(f)).collect());
    check_every_way(files.iter().map(|f| photostructure(f)).collect());
}

/// Read ExifTool's own image with both requests.
pub(crate) fn check_own(name: &str) {
    let file = PathBuf::from(vendored(name));
    check_commands(&[literal(&file), photostructure(&file)]);
}

#[test]
fn exiftools_portable_images_match_perl() {
    check_own("PPM.ppm");
    check_own("PFM.pfm");
}

const FORMAT_ERROR: &str = "\"File format error\"";

#[test]
fn portable_image_headers_match_perl() {
    // (data that isn't text: ExifTool reads a refused header as a text file)
    let one = |header: &[u8]| [header, b"\x01\x02\xff\0"].concat();
    let ppm = "\"File:FileType\": \"PPM\"";
    check(&[
        ("p1.pbm", one(b"P1\n3 2\n"), "\"File:FileType\": \"PBM\""),
        (
            "p2.pgm",
            one(b"P2\n3 2\n15\n"),
            "\"File:FileType\": \"PGM\"",
        ),
        ("p3.ppm", one(b"P3\n3 2\n15\n"), ppm),
        ("p4.pbm", one(b"P4\n3 2\n"), "\"File:FileType\": \"PBM\""),
        ("p5.pgm", one(b"P5\n3 2\n255\n"), "\"File:MaxVal\": 255"),
        ("p6.ppm", one(b"P6\n3 2\n255\n"), ppm),
        ("p7.ppm", one(b"P7\n3 2\n255\n"), FORMAT_ERROR),
        ("p0.ppm", one(b"P0\n3 2\n255\n"), FORMAT_ERROR),
        // the extension is another of the three types, or none of them
        ("p5.ppm", one(b"P5 3 2 255 "), "\"File:FileType\": \"PGM\""),
        ("p6.pgm", one(b"P6 3 2 255 "), "\"File:FileType\": \"PGM\""),
        ("p6.pbm", one(b"P6 3 2 255 "), "\"File:FileType\": \"PBM\""),
        ("p6.jpg", one(b"P6 3 2 255 "), ppm),
        ("p6", one(b"P6 3 2 255 "), ppm),
        // white space of every kind
        ("cr.ppm", one(b"P6\r3\r2\r255\r"), "\"File:ImageWidth\": 3"),
        (
            "crlf.ppm",
            one(b"P6\r\n3 2\r\n255\r\n"),
            "\"File:MaxVal\": 255",
        ),
        (
            "tabs.ppm",
            one(b"P6\t\x0b\x0c3\t2 \n 255\t"),
            "\"File:MaxVal\": 255",
        ),
        ("nul.ppm", one(b"P6\x003 2 255\n"), FORMAT_ERROR),
        ("nbsp.ppm", one(b"P6\xa03 2 255\n"), FORMAT_ERROR),
        // numbers
        (
            "zeros.ppm",
            one(b"P6 0003 02 0\n"),
            "\"File:ImageWidth\": \"0003\"",
        ),
        ("sign.ppm", one(b"P6 +3 2 255\n"), FORMAT_ERROR),
        ("minus.ppm", one(b"P6 3 -2 255\n"), FORMAT_ERROR),
        ("decimal.ppm", one(b"P6 3 2 255.0\n"), FORMAT_ERROR),
        ("letters.ppm", one(b"P6 3 2 ff\n"), FORMAT_ERROR),
        (
            "large.ppm",
            one(b"P6 99999999999999999999 4294967296 255\n"),
            "99999999999999999999",
        ),
        // the header is cut short, or ends with the file
        ("header.ppm", b"P6\n3 2\n255\n".to_vec(), ppm),
        (
            "bitmap.pbm",
            b"P4\n3 2\n".to_vec(),
            "\"File:FileType\": \"PBM\"",
        ),
        // text that is an image
        (
            "numbers.foo",
            b"P1 10 20\n".to_vec(),
            "\"File:FileType\": \"PBM\"",
        ),
        ("space.ppm", one(b" P6 3 2 255\n"), FORMAT_ERROR),
    ]);
}

#[test]
fn portable_image_comments_match_perl() {
    let one = |header: &[u8]| [header, b"\x01\x02\xff\0"].concat();
    let long = "x".repeat(3000);
    let line = |n: usize| format!("P6\n# {}\n3 2\n255\n", "y".repeat(n)).into_bytes();
    let many = |lines: usize| {
        let lines: String = (0..lines).map(|i| format!("# line {i}\n")).collect();
        format!("P5\n{lines}3 2\n# last\n255\n").into_bytes()
    };
    check(&[
        (
            "one.ppm",
            one(b"P6\n# a comment\n3 2\n255\n"),
            "\"File:Comment\": \"a comment\"",
        ),
        (
            "bare.ppm",
            one(b"P6\n#a\n3 2\n255\n"),
            "\"File:Comment\": \"a\"",
        ),
        (
            "empty.ppm",
            one(b"P6\n#\n3 2\n255\n"),
            "\"File:Comment\": \"\"",
        ),
        (
            "spaces.ppm",
            one(b"P6\n#   a  \n3 2\n255\n"),
            "\"File:Comment\": \"  a  \"",
        ),
        (
            "lines.ppm",
            one(b"P6\n# a\n#b\n#\n# c\n3 2\n255\n"),
            "\"File:Comment\": \"a\\nb\\n\\nc\"",
        ),
        (
            "blank.ppm",
            one(b"P6\n# a\n\n\n# b\n3 2\n255\n"),
            "\"File:Comment\": \"a\\n\\n\\nb\"",
        ),
        (
            "crlf.ppm",
            one(b"P6\r\n# a\r\n# b\r\n3 2\r\n255\r\n"),
            "\"File:Comment\": \"a\\r\\nb\"",
        ),
        (
            // (`.` matches a carriage return, so the comment never ends)
            "cr.ppm",
            one(b"P6\r# a\r3 2\r255\r"),
            FORMAT_ERROR,
        ),
        (
            "same_line.ppm",
            one(b"P6 # a\n3 2\n255\n"),
            "\"File:Comment\": \"a\"",
        ),
        // before the maximum value, and in both places
        (
            "second.ppm",
            one(b"P6\n3 2\n# a\n255\n"),
            "\"File:Comment\": \"a\"",
        ),
        (
            "both.ppm",
            one(b"P6\n# a\n3 2\n# b\n# c\n255\n"),
            "\"File:Comment\": \"a\\nb\\nc\"",
        ),
        (
            "after_size.pbm",
            one(b"P4\n3 2\n# a\n"),
            "\"File:FileType\": \"PBM\"",
        ),
        (
            "after_all.ppm",
            one(b"P6\n3 2\n255\n# a\n"),
            "\"File:MaxVal\": 255",
        ),
        // a comment between the width and the height isn't one, nor one after
        // an indented line
        ("between.ppm", one(b"P6\n3\n# a\n2\n255\n"), FORMAT_ERROR),
        (
            "indented.ppm",
            one(b"P6\n# a\n  # b\n3 2\n255\n"),
            FORMAT_ERROR,
        ),
        (
            "indented_second.ppm",
            one(b"P6\n3 2\n# a\n # b\n255\n"),
            FORMAT_ERROR,
        ),
        ("word.ppm", one(b"P6\n3#a 2\n255\n"), FORMAT_ERROR),
        // text that isn't UTF-8, and HTML
        (
            "latin.ppm",
            one(b"P6\n# caf\xe9\n3 2\n255\n"),
            "\"File:Comment\": \"caf",
        ),
        (
            "utf8.ppm",
            one("P6\n# café <b>&\n3 2\n255\n".as_bytes()),
            "\"File:Comment\": \"café",
        ),
        (
            "nul.ppm",
            one(b"P6\n# a\0b\n3 2\n255\n"),
            "\"File:Comment\": \"a",
        ),
        // the header is longer than one read of 1024 bytes, or just as long
        (
            "long.ppm",
            one(format!("P6\n# {long}\n3 2\n255\n").as_bytes()),
            "\"File:MaxVal\": 255",
        ),
        ("many.pgm", one(&many(500)), "line 499\\nlast\""),
        ("exact.ppm", line(1010), "\"File:MaxVal\": 255"),
    ]);
}

// Every header above, with each byte of the header as the last of a read: the
// data that a later read adds must not change what the earlier one found.
#[test]
fn headers_across_reads_match_perl() {
    let dir = Scratch::new();
    let header = b"P5\n# a\n#b\n 30 20\n# c\n#d\n 255\n\x01";
    let mut files = Vec::new();
    for at in 3..header.len() {
        // (white space in place of the first newline, to move the rest)
        let pad = vec![b' '; 1024 - at];
        let data = [b"P5", &pad[..], &header[2..]].concat();
        files.push(dir.write(&format!("{at}.pgm"), &data));
    }
    let out = check_commands(&files.iter().map(|f| literal(f)).collect::<Vec<_>>());
    assert_eq!(
        out.matches("\"File:Comment\": \"a\\nb\\nc\\nd\"").count(),
        files.len()
    );
}

#[test]
fn seal_comments_are_unsupported() {
    let dir = Scratch::new();
    let file = dir.write(
        "a.ppm",
        b"P6\n# <seal seal=1 d=\"example.com\"/>\n3 2\n255\n\x01",
    );
    let cause = "process proc Image::ExifTool::XMP::ProcessSEAL";
    assert_eq!(unsupported_cause(&file), cause);
    check(&[(
        "not_seal.ppm",
        b"P6\n# <seal  seal=1/>\n3 2\n255\n\x01".to_vec(),
        "\"File:Comment\": \"<seal  seal=1/>\"",
    )]);
}

#[test]
fn float_maps_match_perl() {
    let one = |header: &[u8]| [header, b"\0\0\x80\x3f"].concat();
    let color = "\"File:ColorSpace\": \"RGB\"";
    // (256 bytes, which is as much as ExifTool reads)
    let wide = |digits: usize| format!("PF\n1 {}\n1\n", "2".repeat(digits)).into_bytes();
    check(&[
        (
            "little.pfm",
            one(b"PF\n12 5\n-1.0\n"),
            "\"File:ByteOrder\": \"Little-endian\"",
        ),
        (
            "big.pfm",
            one(b"Pf\n12 5\n1.0\n"),
            "\"File:ByteOrder\": \"Big-endian\"",
        ),
        (
            "zero.pfm",
            one(b"PF\n0 05\n0\n"),
            "\"File:ByteOrder\": \"Little-endian\"",
        ),
        (
            "plus.pfm",
            one(b"PF\n12 5\n+.5\n"),
            "\"File:ByteOrder\": \"Big-endian\"",
        ),
        (
            "large.pfm",
            one(b"PF\n99999999999999999999 4294967296\n1\n"),
            color,
        ),
        // the extension is another type's, or there is none
        (
            "map.jpg",
            one(b"PF\n12 5\n-1.0\n"),
            "\"File:MIMEType\": \"image/x-pfm\"",
        ),
        (
            "map.ppm",
            one(b"PF\n12 5\n-1.0\n"),
            "\"File:FileType\": \"PFM\"",
        ),
        (
            "map.pfb",
            one(b"PF\n12 5\n-1.0\n"),
            "\"File:FileType\": \"PFM\"",
        ),
        (
            "map",
            one(b"PF\n12 5\n-1.0\n"),
            "\"File:FileType\": \"PFM\"",
        ),
        ("whole.pfm", wide(248), color),
        // headers that aren't one
        ("crlf.pfm", one(b"PF\r\n12 5\r\n-1.0\r\n"), FORMAT_ERROR),
        ("lines.pfm", one(b"PF\n12\n5\n-1.0\n"), FORMAT_ERROR),
        ("two_spaces.pfm", one(b"PF\n12  5\n-1.0\n"), FORMAT_ERROR),
        ("comment.pfm", one(b"PF\n# a\n12 5\n-1.0\n"), FORMAT_ERROR),
        ("exponent.pfm", one(b"PF\n12 5\n1e3\n"), FORMAT_ERROR),
        ("sign.pfm", one(b"PF\n-12 5\n1\n"), FORMAT_ERROR),
        ("header.pfm", b"PF\n12 5\n-1.0\n".to_vec(), color),
    ]);
}

// Perl warns about a scale that isn't a number, which GetValue makes a
// Warning.
#[test]
fn odd_float_map_scales_match_perl() {
    let dir = Scratch::new();
    let files: Vec<PathBuf> = ["1.0.0", "-", "+-1", ".", "1-", "--1", "0.0.1"]
        .iter()
        .enumerate()
        .map(|(i, scale)| {
            let data = format!("PF\n12 5\n{scale}\n\x01");
            dir.write(&format!("{i}.pfm"), data.as_bytes())
        })
        .collect();
    check_every_way(files.iter().map(|f| literal(f)).collect());
    check_every_way(files.iter().map(|f| photostructure(f)).collect());
}

// ExifTool reads a refused header as a text file, which the engine leaves to
// it, unless a byte in it isn't text.
#[test]
fn text_like_a_header_is_a_text_file() {
    let wide = |digits: usize| format!("PF\n1 {}\n1\n", "2".repeat(digits)).into_bytes();
    let long = "x".repeat(3000);
    let line = |n: usize| format!("P6\n# {}\n3 2\n255\n", "y".repeat(n)).into_bytes();
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (name, mut data) in [
        ("type.ppm", b"P6".to_vec()),
        ("only_type.ppm", b"P6\n".to_vec()),
        ("width.ppm", b"P6\n3".to_vec()),
        ("size.ppm", b"P6\n3 2".to_vec()),
        ("size_line.ppm", b"P6\n3 2\n".to_vec()),
        ("no_newline.ppm", b"P6\n3 2\n255".to_vec()),
        ("bitmap_cut.pbm", b"P4\n3 2".to_vec()),
        ("words.txt", b"P6 is the name of a line of text\n".to_vec()),
        ("words.ppm", b"P1 a b\n".to_vec()),
        ("long_cut.ppm", format!("P6\n# {long}").into_bytes()),
        ("exact_cut.ppm", line(1010)[..1023].to_vec()),
        ("cut.pfm", wide(249)),
        ("no_newline.pfm", b"PF\n12 5\n-1.0".to_vec()),
    ] {
        assert_eq!(unsupported_cause(&dir.write(name, &data)), "text file");
        data.push(1);
        files.push(dir.write(&format!("1{name}"), &data));
    }
    let out = check_commands(&files.iter().map(|f| literal(f)).collect::<Vec<_>>());
    assert_eq!(out.matches(FORMAT_ERROR).count(), files.len(), "{out}");
    check_commands(&files.iter().map(|f| photostructure(f)).collect::<Vec<_>>());
}
