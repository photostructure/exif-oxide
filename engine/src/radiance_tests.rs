//! Radiance HDR files against vendored ExifTool. The files are made here.

use std::path::PathBuf;

use crate::icc_profile_tests::{check_commands, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::ppm_tests::{check, check_own};
use crate::quicktime_tests::{literal, photostructure};

/// A file with these header lines, the size and data that isn't text.
fn hdr(lines: &[u8]) -> Vec<u8> {
    let start: &[u8] = b"#?RADIANCE\n";
    [start, lines, b"\n-Y 480 +X 640\n\x02\x02\x02\x80"].concat()
}

#[test]
fn exiftools_radiance_image_matches_perl() {
    check_own("Radiance.hdr");
}

#[test]
fn header_lines_match_perl() {
    let long = |n: usize| format!("{}\nGAMMA=2\n", "x".repeat(n)).into_bytes();
    let long_value = |n: usize| format!("SOFTWARE={}\nGAMMA=2\n", "x".repeat(n - 9)).into_bytes();
    let width = "\"File:ImageWidth\": 640";
    check(&[
        ("none.hdr", hdr(b""), width),
        (
            "rgbe.hdr",
            b"#?RGBE\n\n-Y 4 +X 6\n\x02".to_vec(),
            "\"File:ImageWidth\": 6",
        ),
        (
            "known.hdr",
            hdr(
                b"SOFTWARE=a\nVIEW=-vtv\nFORMAT=32-bit_rle_rgbe\nEXPOSURE=1.5\nGAMMA=2.2\n\
                COLORCORR=1 1 1\nPIXASPECT=1\nPRIMARIES=0 0\n",
            ),
            "\"Radiance:ColorPrimaries\": \"0 0\"",
        ),
        (
            "lower.hdr",
            hdr(b"software=a\nGaMmA=2\n"),
            "\"Radiance:Software\": \"a\"",
        ),
        // comments and commands
        (
            "comment.hdr",
            hdr(b"# a comment\n"),
            "\"Radiance:Comment\": \"a comment\"",
        ),
        (
            "comments.hdr",
            hdr(b"#a\n#\t b \n##c\n#\n#  \n# A=1\n"),
            "\"Radiance:Comment\": \"A=1\"",
        ),
        (
            "command.hdr",
            hdr(b"rpict -x 640\n"),
            "\"Radiance:Command\": \"rpict -x 640\"",
        ),
        (
            "indented.hdr",
            hdr(b" # a\n\tb\n"),
            "\"Radiance:Command\": \"\\tb\"",
        ),
        ("return.hdr", hdr(b"#\r\n"), width),
        // white space around the equals sign, and more than one
        (
            "spaces.hdr",
            hdr(b"GAMMA= 2 \n"),
            "\"Radiance:Gamma\": \"2 \"",
        ),
        ("before.hdr", hdr(b"GAMMA =2\n"), "\"Radiance:Gamma\": 2"),
        (
            "before_many.hdr",
            hdr(b" GAMMA  = 2\n"),
            "\"Radiance:Gamma\": 2",
        ),
        ("two.hdr", hdr(b"A=B=C\n"), "\"Radiance:Ab\": \"C\""),
        (
            "two_spaces.hdr",
            hdr(b"AB = B = C\n"),
            "\"Radiance:Abb\": \"C\"",
        ),
        ("no_value.hdr", hdr(b"GAMMA=\n"), "\"Radiance:Gamma\": \"\""),
        ("no_name.hdr", hdr(b"=2\n = 3\n"), width),
        // names that aren't in the table
        ("unknown.hdr", hdr(b"MY_TAG=1\n"), "\"Radiance:My_tag\": 1"),
        (
            "words.hdr",
            hdr(b"MY own.Tag=1\n"),
            "\"Radiance:Myowntag\": 1",
        ),
        (
            "digits.hdr",
            hdr(b"12=1\n-a=2\n__=3\n"),
            "\"Radiance:Tag12\": 1",
        ),
        ("short.hdr", hdr(b"X=1\n.X.=2\n"), width),
        (
            "latin.hdr",
            hdr(b"CAF\xc9=1\nab=caf\xe9\n"),
            "\"Radiance:Caf\": 1",
        ),
        (
            "utf8.hdr",
            hdr("CAFÉ=é\n".as_bytes()),
            "\"Radiance:Caf\": \"é\"",
        ),
        // names of the table's own tags, of its other keys, and of ExifTool's
        (
            "own.hdr",
            hdr(b"_comment=a\n_Orient=-X +Y\n_command=b\n"),
            "\"Radiance:Comment\": \"a\"",
        ),
        (
            "keys.hdr",
            hdr(b"GROUPS=1\nNOTES=2\nTABLE_NAME=3\nPROCESS_PROC=4\nVARS=5\n"),
            "\"Radiance:Table_name\": 3",
        ),
        (
            "exiftool.hdr",
            hdr(b"Warning=a\nFileType=b\nDirectory=c\nSourceFile=d\nImageWidth=5\nORIENTATION=6\n"),
            "\"Radiance:Warning\": \"a\"",
        ),
        (
            "again.hdr",
            hdr(b"EXPOSURE=1\nEXPOSURE=2\nMY_TAG=3\nMY_TAG=4\n"),
            "\"Radiance:Exposure\": 2",
        ),
        (
            "nul.hdr",
            hdr(b"SOFTWARE=a\0b\n"),
            "\"Radiance:Software\": ",
        ),
        (
            "crlf.hdr",
            hdr(b"SOFTWARE=a\r\nFORMAT=b\r\n"),
            "\"Radiance:Software\": ",
        ),
        // a line of 4096 bytes ends the header, and the next is the size
        ("long.hdr", hdr(&long(4095)), "\"Radiance:Gamma\": 2"),
        ("longer.hdr", hdr(&long(4096)), "\"File:FileType\": \"HDR\""),
        (
            "long_value.hdr",
            hdr(&long_value(4095)),
            "\"Radiance:Gamma\": 2",
        ),
        (
            "longer_value.hdr",
            hdr(&long_value(4096)),
            "\"File:FileType\": \"HDR\"",
        ),
        (
            "longest.hdr",
            hdr(&long(100_000)),
            "\"File:FileType\": \"HDR\"",
        ),
        (
            "long_then_size.hdr",
            {
                let long = "x".repeat(5000);
                format!("#?RGBE\n{long}\n+X 5 -Y 7\n\x02").into_bytes()
            },
            "\"Radiance:Orientation\": \"Mirror horizontal and rotate 270 CW\"",
        ),
    ]);
}

#[test]
fn image_sizes_match_perl() {
    let size = |line: &[u8]| [b"#?RADIANCE\nGAMMA=1\n\n", line].concat();
    let all = [
        "-Y +X", "-Y -X", "+Y -X", "+Y +X", "+X -Y", "+X +Y", "-X +Y", "-X -Y", "+X +X",
    ];
    let mut cases: Vec<(String, Vec<u8>, &str)> = all
        .iter()
        .enumerate()
        .map(|(i, axes)| {
            let (a, b) = axes.split_once(' ').expect("two axes");
            let line = format!("{a} 48 {b} 64\n\x02");
            (
                format!("{i}.hdr"),
                size(line.as_bytes()),
                "\"File:ImageHeight\": 48",
            )
        })
        .collect();
    let read = "\"Radiance:Orientation\"";
    let none = "\"Radiance:Gamma\": 1";
    for (name, line, expected) in [
        ("joined", &b"-Y4+X6\n"[..], read),
        ("spaces", b"  x -Y   4 \t +X\r6 more\n", read),
        ("no_newline", b"-Y 4 +X 6", read),
        ("zeros", b"-Y 004 +X 0\n", read),
        ("large", b"-Y 99999999999999999999 +X 4294967296\n", read),
        ("decimal", b"-Y 4.5 +X 6\n", none),
        ("lower", b"-y 4 +x 6\n", none),
        ("half", b"-Y 4\n+X 6\n", none),
        ("negative", b"-Y -4 +X 6\n", none),
        ("empty", b"\n-Y 4 +X 6\n", none),
        ("missing", b"", none),
        // (the first axis may be anywhere in the line)
        ("second", b"-Y a -Y 4 +X 6\n", read),
    ] {
        cases.push((format!("{name}.hdr"), size(line), expected));
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, data, expected)| (&name[..], data.clone(), *expected))
        .collect();
    check(&cases);
}

#[test]
fn headers_cut_short_match_perl() {
    let whole = hdr(b"# a\nMY_TAG=1\nrpict\n");
    let start = b"#?RADIANCE\n".len();
    let dir = Scratch::new();
    let files: Vec<PathBuf> = (start..whole.len())
        .map(|len| dir.write(&format!("{len}.hdr"), &whole[..len]))
        .collect();
    for request in [literal, photostructure] {
        check_commands(&files.iter().map(|f| request(f)).collect::<Vec<_>>());
    }
}

#[test]
fn files_like_a_radiance_image_match_perl() {
    let one = |start: &[u8]| [start, b"\n-Y 4 +X 6\n\x02"].concat();
    let error = "\"File format error\"";
    check(&[
        ("crlf.hdr", one(b"#?RADIANCE\r\n"), error),
        ("lower.hdr", one(b"#?radiance\n"), error),
        ("space.hdr", one(b"#?RADIANCE \n"), error),
        ("longer.hdr", one(b"#?RGBEE\n"), error),
        ("xyze.hdr", one(b"#?XYZE\n"), error),
        // the extension is another type's, or there is none
        (
            "image.jpg",
            one(b"#?RADIANCE\n"),
            "\"File:FileType\": \"HDR\"",
        ),
        ("image.pic", one(b"#?RGBE\n"), "\"File:FileType\": \"HDR\""),
        ("image", one(b"#?RGBE\n"), "\"File:FileType\": \"HDR\""),
    ]);
    let dir = Scratch::new();
    for text in [
        &b"#?RADIANCE"[..],
        b"#?RADIANCE\r\n\r\n-Y 4 +X 6\r\n",
        b"#?RAD\n",
    ] {
        assert_eq!(unsupported_cause(&dir.write("a.hdr", text)), "text file");
    }
}
