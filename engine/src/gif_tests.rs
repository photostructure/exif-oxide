//! GIF.pm and BMP.pm ports against vendored ExifTool: whole files built here,
//! and ExifTool's own, read by both and compared.

use crate::icc_profile_tests::{check_commands, check_session, profile, Scratch};
use crate::png_tests::check_cases;
use crate::replay::tests::repo;
use crate::sony_tests::u32s;

/// A GIF89a header for a 3 by 2 image, with `flags`, then `blocks`.
fn gif_with(flags: u8, blocks: &[&[u8]]) -> Vec<u8> {
    let header = [b"GIF89a\x03\0\x02\0", &[flags, 1, 0][..]].concat();
    [&header[..], &blocks.concat()].concat()
}

fn gif(blocks: &[&[u8]]) -> Vec<u8> {
    gif_with(0, &[blocks, &[b";"]].concat())
}

/// `data` in blocks of up to 255 bytes, and the empty block after them.
fn sub_blocks(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in data.chunks(255) {
        out.push(part.len() as u8);
        out.extend_from_slice(part);
    }
    out.push(0);
    out
}

fn comment(text: &[u8]) -> Vec<u8> {
    [b"!\xfe", &sub_blocks(text)[..]].concat()
}

/// An application extension with an 11-byte name.
fn application(name: &[u8], data: &[u8]) -> Vec<u8> {
    [b"!\xff\x0b", name, data].concat()
}

/// A graphic control extension.
fn control(flags: u8, delay: u16, color: u8) -> Vec<u8> {
    let [a, b] = delay.to_le_bytes();
    vec![b'!', 0xf9, 4, flags, a, b, color, 0]
}

const FRAME: &[u8] = b",\0\0\0\0\x03\0\x02\0\0\x02\x02ab\0";
const XMP: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
    xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
    xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Label='a'/></rdf:RDF></x:xmpmeta>";

/// The bytes after XMP in a GIF, which make its reader skip to the end.
fn landing_zone() -> Vec<u8> {
    let mut out = vec![1];
    out.extend((0..=255).rev());
    out.push(0);
    out
}

#[test]
fn gif_blocks_match_perl() {
    let xmp = |data: &[u8]| {
        let data = [data, &landing_zone()].concat();
        gif(&[&application(b"XMP DataXMP", &data)])
    };
    let packet = [XMP, b"<?xpacket end='w'?>"].concat();
    let table = |flags, size: usize| gif_with(flags, &[&vec![9; size], FRAME, b";"]);
    let frame_with_table = [&FRAME[..9], b"\x81", &[9; 12], &FRAME[10..]].concat();
    let long = "a".repeat(600);
    let icc = profile(&[(b"cprt", b"text\0\0\0\0free\0".to_vec())]);
    check_cases(
        "gif",
        &[
            ("one frame", gif(&[FRAME]), "\"GIF:GIFVersion\": \"89a\""),
            (
                "old version",
                [b"GIF87a", &gif(&[FRAME])[6..]].concat(),
                "\"GIF:GIFVersion\": \"87a\"",
            ),
            (
                "color table",
                table(0xf7, 768),
                "\"GIF:HasColorMap\": \"Yes\"",
            ),
            (
                "small color table",
                table(0x80, 6),
                "\"GIF:BitsPerPixel\": 1",
            ),
            (
                "frame with a table",
                gif(&[&frame_with_table, &comment(b"after")]),
                "\"File:Comment\": \"after\"",
            ),
            (
                "animation",
                gif(&[
                    &application(b"NETSCAPE2.0", b"\x03\x01\0\0\0"),
                    &control(1, 50, 7),
                    FRAME,
                    &control(0, 75, 0),
                    FRAME,
                ]),
                "\"GIF:Duration\": \"1.25 s\"",
            ),
            (
                "loops",
                gif(&[&application(b"NETSCAPE2.0", b"\x03\x01\x05\0\0"), FRAME]),
                "\"GIF:AnimationIterations\": 5",
            ),
            (
                "transparent",
                gif(&[&control(1, 0, 7), FRAME]),
                "\"GIF:TransparentColor\": 7",
            ),
            (
                "comments",
                gif(&[&comment(b"first"), &comment(b"second")]),
                "\"File:Comment\": \"first\"",
            ),
            (
                "long comment",
                gif(&[&comment(long.as_bytes())]),
                &format!("\"File:Comment\": \"{long}\""),
            ),
            (
                "empty comments",
                gif(&[&comment(b""), &comment(b"0"), &comment(b"\xe9\0")]),
                "\"File:Comment\"",
            ),
            (
                "text",
                gif(&[&[&b"!\x01\x0c123456789012"[..], &sub_blocks(long.as_bytes())].concat()]),
                "\"GIF:Text\": \"aaa",
            ),
            ("xmp", xmp(XMP), "\"XMP:Label\": \"a\""),
            ("xmp packet", xmp(&packet), "\"XMP:Label\": \"a\""),
            (
                "icc",
                gif(&[&application(b"ICCRGBG1012", &sub_blocks(&icc))]),
                "\"ICC_Profile:ProfileCopyright\": \"free\"",
            ),
            (
                "midi control",
                gif(&[&application(
                    b"MIDICTRLJon",
                    &sub_blocks(&[1, 2, 3, 4, 5, 6, 50, 0]),
                )]),
                "\"GIF:DelayTime\": \"0.5 s\"",
            ),
            (
                "midi song",
                gif(&[&application(b"MIDISONGDm7", &sub_blocks(b"song"))]),
                "\"GIF:MIDISong\": \"(Binary data 4 bytes",
            ),
            (
                "unknown application",
                gif(&[&application(b"SOMETHING01", &sub_blocks(b"data"))]),
                "\"GIF:ImageWidth\": 3",
            ),
            (
                "unknown extension",
                gif(&[b"!\x77\x03abc\x02de\0", &comment(b"after")]),
                "\"File:Comment\": \"after\"",
            ),
        ],
    );
}

// A GIF cut anywhere: ProcessGIF gives 0 unless it came to a comment or the
// end.
#[test]
fn cut_gif_files_match_perl() {
    let start = gif_with(
        0x80,
        &[
            &[9; 6],
            &application(b"NETSCAPE2.0", b"\x03\x01\0\0\0"),
            &control(1, 50, 7),
            FRAME,
            &comment(b"text"),
        ],
    );
    let rest = [
        &[&b"!\x01\x0c123456789012"[..], &sub_blocks(b"text")].concat()[..],
        &application(b"NETSCAPE2.0", b"\x03\x01\0\0\0"),
        &control(1, 50, 7),
        b"!\x77\x03abc\x02de\0",
        FRAME,
        b";",
    ];
    let whole = [&start[..], &rest.concat()].concat();
    let names: Vec<String> = (0..=whole.len()).map(|n| format!("{n}")).collect();
    let cases: Vec<(&str, Vec<u8>, &str)> = names
        .iter()
        .enumerate()
        .skip(start.len())
        .map(|(n, name)| (&name[..], whole[..n].to_vec(), "\"File:Comment\": \"text\""))
        .collect();
    check_cases("gif", &cases);
    // (ExifTool goes on to the other types, and none is right, except text for
    // the first 6 bytes alone)
    let names: Vec<String> = (7..start.len()).map(|n| format!("{n}")).collect();
    let cases: Vec<(&str, Vec<u8>, &str)> = names
        .iter()
        .zip(7..)
        .map(|(name, n)| (&name[..], whole[..n].to_vec(), "\"File format error\""))
        .collect();
    check_cases("gif", &cases);
}

#[test]
fn fast_gif_reads_match_perl() {
    let dir = Scratch::new();
    let file = gif(&[&comment(b"first"), &comment(b"second"), FRAME, FRAME]);
    let file = dir.write("comments.gif", &file);
    let commands = ["-fast", "-fast -api requesttags=imagedatahash"].map(|options| {
        let args = format!("-j -struct -G -all {options} {}", file.display());
        args.split(' ').map(String::from).collect()
    });
    let out = check_commands(&commands);
    assert!(out.contains("\"File:Comment\": \"first\""), "{out}");
}

/// A BMP: its 14-byte file header, the DIB header, then `rest`.
fn bmp(header: &[u8], rest: &[u8]) -> Vec<u8> {
    let start = [b"BM", &u32s(&[1000, 0, 200])[..]].concat();
    [&start, header, rest].concat()
}

/// The first 40 bytes of a DIB header of `size` bytes, then `rest`.
fn dib(size: u32, compression: u32, length: u32, rest: &[u8]) -> Vec<u8> {
    let height = (-2i32) as u32;
    let numbers = [
        size,
        3,
        height,
        0x0018_0001,
        compression,
        length,
        2835,
        0,
        0,
        0,
    ];
    let mut out = [&u32s(&numbers)[..], rest].concat();
    out.resize(size as usize, 0);
    out
}

/// A version 5 header with a color space and a profile's place.
fn v5(space: &[u8; 4], offset: u32, size: u32) -> Vec<u8> {
    let mut rest = u32s(&[0xff0000, 0xff00, 0xff, 0]);
    rest.extend(space);
    rest.extend(u32s(&[0x4000_0000, 0x2000_0000, 1, 0, 0, 0, 0, 0, 0]));
    rest.extend(u32s(&[0x18000, 0x10000, 0x8000, 4, offset, size, 0]));
    dib(124, 0, 0, &rest)
}

#[test]
fn bmp_headers_match_perl() {
    let os2 = |size: u32| {
        let mut out = [&u32s(&[size])[..], &[3, 0, 2, 0, 1, 0, 8, 0]].concat();
        out.resize(size as usize, 0);
        out
    };
    let profile = |space: &[u8; 4], size, data: &[u8]| bmp(&v5(space, 124, size), data);
    check_cases(
        "bmp",
        &[
            (
                "v3",
                bmp(&dib(40, 0, 18, &[]), &[0; 18]),
                "\"File:BMPVersion\": \"Windows V3\"",
            ),
            (
                "negative height",
                bmp(&dib(40, 1, 0, &[]), &[]),
                "\"File:ImageHeight\": 2",
            ),
            (
                "codec",
                bmp(&dib(40, u32::from_le_bytes(*b"MJPG"), 0, &[]), &[]),
                "\"File:Compression\": \"MJPG\"",
            ),
            (
                "odd codec",
                bmp(
                    &dib(40, u32::from_le_bytes([1, 0xff, b'a', b'b']), 0, &[]),
                    &[],
                ),
                r#""File:Compression": "\\x01\\xffab""#,
            ),
            (
                "unknown compression",
                bmp(&dib(40, 200, 0, &[]), &[]),
                "\"File:Compression\": 200",
            ),
            (
                "embedded jpeg",
                bmp(&dib(40, 4, 10, &[]), &[1; 10]),
                "\"File:EmbeddedJPG\": \"(Binary data 10 bytes",
            ),
            (
                "embedded png",
                bmp(&dib(40, 5, 10, &[]), &[1; 3]),
                "\"File:EmbeddedPNG\": \"(Binary data 10 bytes",
            ),
            (
                "os2 v1",
                bmp(&os2(12), &[0; 9]),
                "\"File:BMPVersion\": \"OS/2 V1\"",
            ),
            (
                "os2 16",
                bmp(&os2(16), &[]),
                "\"File:BMPVersion\": \"Unknown (16)\"",
            ),
            (
                "os2 v2",
                bmp(&os2(64), &[]),
                "\"File:BMPVersion\": \"OS/2 V2\"",
            ),
            (
                "52 bytes",
                bmp(&dib(52, 3, 0, &[1; 12]), &[]),
                "\"File:RedMask\": \"0x01010101\"",
            ),
            (
                "v4",
                bmp(&v5(&[0; 4], 0, 0)[..], &[]),
                "\"File:RedEndpoint\": \"1.000000 0.500000 0.000000\"",
            ),
            (
                "srgb",
                profile(b"BGRs", 0, &[]),
                "\"File:ColorSpace\": \"sRGB\"",
            ),
            (
                "windows",
                profile(b" niW", 0, &[]),
                "\"File:ColorSpace\": \"Windows Color Space\"",
            ),
            (
                "linked",
                profile(b"KNIL", 9, b"caf\xe9.icm\0"),
                "\"File:LinkedProfileName\": \"caf\u{e9}.icm\"",
            ),
            (
                "embedded profile",
                profile(b"DEBM", 40, &[0; 40]),
                "\"File:ProfileSize\": 40",
            ),
            (
                "long profile",
                profile(b"DEBM", 41, &[0; 40]),
                "[minor] Error loading profile data",
            ),
            (
                "longest profile",
                profile(b"KNIL", u32::MAX, &[0; 40]),
                "[minor] Error loading profile data",
            ),
            (
                "no profile",
                profile(b"KNIL", 0, &[]),
                "\"File:ProfileSize\": 0",
            ),
        ],
    );
    // (ExifTool goes on to the other types, and none is right)
    let error = "\"File format error\"";
    check_cases(
        "bmp",
        &[
            ("header of 20", bmp(&dib(20, 0, 0, &[]), &[0; 90]), error),
            ("cut", bmp(&dib(40, 0, 0, &[])[..30], &[]), error),
            ("longest header", bmp(&[0xff; 8], &[]), error),
        ],
    );
}

#[test]
fn exiftool_test_images_match_perl() {
    let images = repo().join("third-party/exiftool/t/images");
    let files = ["GIF.gif", "BMP.bmp"].map(|name| images.join(name));
    check_session(&files, "-all");
}

#[test]
fn c2pa_in_a_gif_matches_perl() {
    let jumd = b"\0\0\0\x1cjumdc2pa\0\x11\0\x10\x80\0\0\xaa\0\x38\x9b\x71\x03c2\0";
    let jumbf = [b"\0\0\0\x24jumb", &jumd[..]].concat();
    let file = |data: &[u8]| gif(&[&application(b"C2PA_GIF\x01\0\0", &sub_blocks(data))]);
    check_cases(
        "gif",
        &[
            ("c2pa", file(&jumbf), "\"JUMBF:JUMDLabel\""),
            ("cut", file(b"123456789"), "Truncated JPEG 2000 box"),
        ],
    );
}
