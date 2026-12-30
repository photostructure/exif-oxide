//! PNG.pm ports against vendored ExifTool: whole PNG files built here, read
//! by both and compared.

use std::path::PathBuf;

use crate::exif_tests::tiff_with;
use crate::icc_profile_tests::{check_commands, check_session, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::samsung_tests;

type Chunk = (&'static str, Vec<u8>);

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A chunk with a zero CRC, which ExifTool checks only with -v or -validate.
pub(crate) fn chunk(name: &str, data: &[u8]) -> Vec<u8> {
    let len = (data.len() as u32).to_be_bytes();
    [&len[..], name.as_bytes(), data, &[0; 4]].concat()
}

/// An IHDR chunk's data for a 3 by 2 image.
fn header(color_type: u8) -> Vec<u8> {
    vec![0, 0, 0, 3, 0, 0, 0, 2, 8, color_type, 0, 0, 0]
}

/// The signature and an IHDR chunk, then `chunks`.
fn start(color_type: u8, chunks: &[Chunk]) -> Vec<u8> {
    let mut out = [SIGNATURE, &chunk("IHDR", &header(color_type))].concat();
    for (name, data) in chunks {
        out.extend(chunk(name, data));
    }
    out
}

/// A PNG with `chunks` before its image data.
pub(crate) fn png(color_type: u8, chunks: &[Chunk]) -> Vec<u8> {
    let end = [chunk("IDAT", b"data"), chunk("IEND", b"")].concat();
    [start(color_type, chunks), end].concat()
}

/// A PNG with one tEXt chunk.
pub(crate) fn text(keyword: &str, value: &[u8]) -> Vec<u8> {
    png(2, &[("tEXt", [keyword.as_bytes(), b"\0", value].concat())])
}

/// A PNG with one iTXt chunk: the compression flag and method, the language,
/// the translated keyword and the text.
pub(crate) fn itxt(keyword: &str, method: [u8; 2], lang: &str, value: &str) -> Vec<u8> {
    png(2, &[itxt_chunk(keyword, method, lang, value)])
}

fn itxt_chunk(keyword: &str, method: [u8; 2], lang: &str, value: &str) -> Chunk {
    let fields = format!("{lang}\0translated\0{value}");
    let data = [keyword.as_bytes(), b"\0", &method, fields.as_bytes()].concat();
    ("iTXt", data)
}

fn check(cases: &[(&str, Vec<u8>, &str)]) {
    check_cases("png", cases);
}

/// Read each (name, file, expected text) in one session, and require the text
/// in ExifTool's output for that file.
pub(crate) fn check_cases(extension: &str, cases: &[(&str, Vec<u8>, &str)]) {
    let dir = Scratch::new();
    let path = |name: &str| format!("{}.{extension}", name.replace(' ', "_"));
    let files: Vec<PathBuf> = cases
        .iter()
        .map(|(name, data, _)| dir.write(&path(name), data))
        .collect();
    let out = check_session(&files, "-all");
    let outputs: Vec<&str> = out.split("}]\n").collect();
    for ((name, _, expected), out) in cases.iter().zip(outputs) {
        assert!(out.contains(expected), "{name}: {out}");
    }
}

// The chunks of PNG::Main that hold values: their conversions, with too few
// bytes too.
#[test]
fn chunk_values_match_perl() {
    let one = |color_type, name, data: &[u8]| png(color_type, &[(name, data.to_vec())]);
    let quad = |n: u32| n.to_be_bytes();
    let chromaticities: Vec<u8> = [31270u32, 32900, 64000, 33000, 30000, 60000, 15000, 6000]
        .into_iter()
        .flat_map(quad)
        .collect();
    check(&[
        ("gamma", one(2, "gAMA", &quad(45455)), "\"PNG:Gamma\": 2.2,"),
        ("gamma 0", one(2, "gAMA", &quad(0)), "\"PNG:Gamma\": "),
        (
            "gray background",
            one(0, "bKGD", &[0, 7]),
            "\"PNG:BackgroundColor\": 7",
        ),
        (
            "palette background",
            one(3, "bKGD", &[7]),
            "\"PNG:BackgroundColor\": 7",
        ),
        (
            "background",
            one(2, "bKGD", &[0, 1, 0, 2, 0, 3]),
            "\"PNG:BackgroundColor\": \"1 2 3\"",
        ),
        (
            "offset",
            one(2, "oFFs", &[0, 0, 0, 1, 0, 0, 0, 2, 1]),
            "\"PNG:ImageOffset\": \"1, 2 (microns)\"",
        ),
        (
            "offset in pixels",
            one(2, "oFFs", &[0, 0, 0, 1, 0, 0, 0, 2]),
            "\"PNG:ImageOffset\": \"1, 2 (pixels)\"",
        ),
        (
            "palette transparency",
            one(3, "tRNS", &[1, 2, 3, 4, 5]),
            "\"PNG:Transparency\": \"1 2 3 4 5\"",
        ),
        (
            "long transparency",
            one(3, "tRNS", &[1; 7]),
            "\"PNG:Transparency\": \"(Binary data 7 bytes",
        ),
        (
            "transparency",
            one(2, "tRNS", &[0, 1, 0, 2, 1, 0]),
            "\"PNG:Transparency\": \"1 2 256\"",
        ),
        (
            "short palette",
            one(3, "PLTE", &[1, 2, 3]),
            "\"PNG:Palette\": \"1 2 3\"",
        ),
        (
            "palette",
            one(3, "PLTE", &[1; 6]),
            "\"PNG:Palette\": \"(Binary data 6 bytes",
        ),
        (
            "bits",
            one(2, "sBIT", &[5, 6, 5]),
            "\"PNG:SignificantBits\": \"5 6 5\"",
        ),
        (
            "suggested palette",
            one(2, "sPLT", b"name\0\x08"),
            "\"PNG:SuggestedPalette\": ",
        ),
        (
            "sRGB",
            one(2, "sRGB", &[1]),
            "\"PNG:SRGBRendering\": \"Relative Colorimetric\"",
        ),
        (
            "time",
            one(2, "tIME", &[7, 0xe2, 2, 3, 4, 5, 6]),
            "\"PNG:ModifyDate\": \"2018:02:03 04:05:06\"",
        ),
        (
            "chromaticities",
            one(2, "cHRM", &chromaticities),
            "\"PNG:WhitePointX\": 0.3127",
        ),
        (
            "pixel size",
            one(2, "pHYs", &[0, 0, 11, 18, 0, 0, 11, 18, 1]),
            "\"PNG:PixelsPerUnitX\": 2834",
        ),
        (
            "subject scale",
            one(2, "sCAL", b"\x011.5\x002.5"),
            "\"PNG:SubjectPixelHeight\": 2.5",
        ),
        (
            "virtual page",
            one(2, "vpAg", &[0, 0, 0, 3, 0, 0, 0, 2, 0]),
            "\"PNG:VirtualImageWidth\": 3",
        ),
        (
            "stereo",
            one(2, "sTER", &[1]),
            "\"PNG:StereoMode\": \"Diverging-fuse Layout\"",
        ),
        (
            "code points",
            one(2, "cICP", &[9, 16, 0, 1]),
            "\"PNG:ColorPrimaries\": \"BT.2020, BT.2100\"",
        ),
        (
            "binary",
            one(2, "iDOT", &[1; 28]),
            "\"PNG:AppleDataOffsets\": \"(Binary data 28 bytes",
        ),
        (
            "animation",
            one(2, "acTL", &[0, 0, 0, 5, 0, 0, 0, 0]),
            "\"File:FileType\": \"APNG\"",
        ),
        ("empty chunk", one(2, "pHYs", b""), "\"PNG:Filter\""),
        ("unknown chunk", one(2, "abCD", b"1"), "\"PNG:Filter\""),
    ]);
}

// FoundPNG with text: known keywords in either case, unknown ones with white
// space, Latin and UTF-8 text, languages, and data that isn't a text.
#[test]
fn text_matches_perl() {
    check(&[
        (
            "title",
            text("Title", b"caf\xe9"),
            "\"PNG:Title\": \"café\"",
        ),
        ("lower case", text("title", b"a"), "\"PNG:Title\": \"a\""),
        ("empty", text("Title", b""), "\"PNG:Title\": \"\""),
        ("two nulls", text("Title", b"a\0b"), "\"PNG:Title\": "),
        (
            "unknown keyword",
            text("my  own key", b"1"),
            "\"PNG:MyOwnKey\": 1",
        ),
        ("again", text("my  own key", b"2"), "\"PNG:MyOwnKey\": 2"),
        ("no keyword", text("", b"1"), "\"PNG:Filter\""),
        (
            "no value",
            png(2, &[("tEXt", b"Title".to_vec())]),
            "\"PNG:Filter\"",
        ),
        ("no text", png(2, &[("tEXt", vec![])]), "\"PNG:Filter\""),
        (
            "international",
            itxt("Title", [0, 0], "", "é"),
            "\"PNG:Title\": \"é\"",
        ),
        (
            "language",
            itxt("Title", [0, 0], "EN_us", "a"),
            "\"PNG:Title-en-US\": \"a\"",
        ),
        (
            "language and country",
            itxt("title", [0, 0], "EN-us", "a"),
            "\"PNG:Title-en-US\": \"a\"",
        ),
        (
            "unknown keyword and language",
            itxt("Another key", [0, 0], "fr", "a"),
            "\"PNG:AnotherKey\": \"a\"",
        ),
        (
            "same keyword without language",
            itxt("Another key", [0, 0], "", "b"),
            "\"PNG:AnotherKey",
        ),
        (
            "short international",
            png(2, &[("iTXt", b"Title\0\0\0\0".to_vec())]),
            "\"PNG:Filter\"",
        ),
        (
            "no international value",
            png(2, &[("iTXt", b"Title\0\0\0en\0x".to_vec())]),
            "\"PNG:Filter\"",
        ),
        (
            "unknown compression",
            itxt("Title", [1, 3], "", "a"),
            "\"ExifTool:Warning\": \"Unknown compression method 3 for Title\"",
        ),
        (
            "compressed text by another method",
            png(2, &[("zTXt", b"Title\0\x01abc".to_vec())]),
            "\"PNG:Title\": \"(Binary data 3 bytes",
        ),
        (
            "profile by another method",
            png(2, &[("iCCP", b"name\0\x01abc".to_vec())]),
            "\"PNG:ProfileName\": \"name\"",
        ),
        (
            "create date",
            text("create-date", b"2018-02-03T04:05:06-08:00"),
            "\"PNG:CreateDate\": \"2018:02:03 04:05:06-08:00\"",
        ),
        (
            "odd modify date",
            text("modify-date", b"2018-02"),
            "\"PNG:ModDate\": \"2018:02\"",
        ),
        (
            "xmp",
            itxt(
                "XML:com.adobe.xmp",
                [0, 0],
                "",
                "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
                 xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
                 xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Label='a'/></rdf:RDF></x:xmpmeta>",
            ),
            "\"XMP:Label\": \"a\"",
        ),
        (
            "not xmp",
            text("XML:com.adobe.xmp", b"abc"),
            "\"PNG:Filter\"",
        ),
    ]);
}

// ConvertPNGDate: RFC 1123 dates, their variations, and other text.
#[test]
fn creation_times_match_perl() {
    let dates: &[(&str, &str)] = &[
        ("Mon, 1 Jan 2018 12:10:22 EST", "2018:01:01 12:10:22-05:00"),
        ("01 jAN 18 1:10 z", "2018:01:01 01:10:00+00:00"),
        ("1Feb71 12:10:22", "1971:02:01 12:10:22"),
        ("1 Feb 70 12:10:22 -0530", "2070:02:01 12:10:22-05:30"),
        ("1 Feb 100 12:10:22 +5:30x", "0100:02:01 12:10:22+5:30"),
        ("1 Feb 2018 123:10:22 0", "2018:02:01 123:10:22"),
        ("1 Feb 2018 12:10:22 +5", "1 Feb 2018 12:10:22 +5"),
        ("1 Feb 2018 12:10:22 CEST", "1 Feb 2018 12:10:22 CEST"),
        ("2018-02-01T12:10:22Z", "2018-02-01T12:10:22Z"),
        ("99999999999999999999 Feb 1 1:10", "2001:02:"),
        ("", ""),
    ];
    let cases: Vec<(String, Vec<u8>, String)> = dates
        .iter()
        .enumerate()
        .map(|(i, (date, expected))| {
            let file = text("Creation Time", date.as_bytes());
            let expected = format!("\"PNG:CreationTime\": \"{expected}");
            (format!("date {i}"), file, expected)
        })
        .collect();
    let cases: Vec<(&str, Vec<u8>, &str)> = cases
        .iter()
        .map(|(name, file, expected)| (&name[..], file.clone(), &expected[..]))
        .collect();
    check(&cases);
}

fn tiff() -> Vec<u8> {
    tiff_with("MM", &[(0x10e, 2, 5, b"text\0")], &[])
}

// ProcessPNG_eXIf, and the chunk names that changed.
#[test]
fn exif_chunks_match_perl() {
    let exif = "\"EXIF:ImageDescription\": \"text\"";
    let headed = [b"Exif\0\0", &tiff()[..]].concat();
    let one = |name, data: Vec<u8>| png(2, &[(name, data)]);
    check(&[
        ("exif", one("eXIf", tiff()), exif),
        ("header", one("eXIf", headed.clone()), exif),
        (
            "only a header",
            one("eXIf", headed[..6].to_vec()),
            "Improper \\\"Exif00\\\" header in EXIF chunk",
        ),
        (
            "old name",
            one("exIf", tiff()),
            "\"[minor] exIf chunk should be eXIf\"",
        ),
        ("zxif", one("zXIf", tiff()), exif),
        (
            "not exif",
            one("eXIf", b"abc".to_vec()),
            "\"ExifTool:Warning\": \"Invalid eXIf chunk\"",
        ),
        ("only II", one("eXIf", b"II".to_vec()), "\"PNG:Filter\""),
        ("empty", one("eXIf", vec![]), "Invalid eXIf chunk"),
        ("twice", png(2, &[("eXIf", tiff()), ("eXIf", tiff())]), exif),
        (
            "after the image",
            [
                start(2, &[("IDAT", vec![0; 9]), ("eXIf", tiff())]),
                chunk("IEND", b""),
            ]
            .concat(),
            "Text/EXIF chunk(s) found after PNG IDAT",
        ),
    ]);
}

/// ImageMagick's hexadecimal form of a profile.
fn raw_profile(type_: &str, size: usize, data: &[u8]) -> Vec<u8> {
    let mut out = format!("\n{type_}\n{size:8}\n").into_bytes();
    for line in data.chunks(36) {
        for byte in line {
            out.extend(format!("{byte:02x}").bytes());
        }
        out.push(b'\n');
    }
    out
}

// ProcessProfile: each profile's type, a wrong size, and text that isn't one.
#[test]
fn raw_profiles_match_perl() {
    let one = |key: &str, type_: &str, data: &[u8]| {
        text(
            &format!("Raw profile type {key}"),
            &raw_profile(type_, data.len(), data),
        )
    };
    let exif = "\"EXIF:ImageDescription\": \"text\"";
    let headed = [b"Exif\0\0", &tiff()[..]].concat();
    let xmp = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
        xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
        xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Label='a'/></rdf:RDF></x:xmpmeta>";
    let app1_xmp = [b"http://ns.adobe.com/xap/1.0/\0", &xmp[..]].concat();
    let iptc = b"\x1c\x02\x05\0\x04name";
    let resource = [b"8BIM\x04\x04\0\0\0\0\0\x09", &iptc[..], b"\0"].concat();
    let label = "\"XMP:Label\": \"a\"";
    let name = "\"IPTC:ObjectName\": \"name\"";
    check(&[
        ("exif", one("exif", "exif", &headed), exif),
        ("tiff", one("exif", "exif", &tiff()), exif),
        ("app1", one("APP1", "generic profile", &headed), exif),
        ("app1 xmp", one("APP1", "generic profile", &app1_xmp), label),
        ("xmp", one("xmp", "xmp", xmp), label),
        ("iptc", one("iptc", "IPTC profile", iptc), name),
        (
            "iptc resource",
            one("iptc", "IPTC profile", &resource),
            name,
        ),
        ("8bim", one("8bim", "8bim", &resource), name),
        ("icc", one("icc", "ICC Profile", &[0; 40]), "\"PNG:Filter\""),
        (
            "wrong size",
            text("Raw profile type exif", &raw_profile("exif", 9, &headed)),
            "EXIF_Profile is wrong size (should be 9 bytes but is ",
        ),
        (
            "unknown",
            one("APP1", "a\x01bé", b"abc"),
            "\"ExifTool:Warning\": \"Unknown raw profile 'a.b..'\"",
        ),
        (
            "not a profile",
            text("Raw profile type exif", b"abc"),
            "\"PNG:EXIF_Profile\": \"(Binary data 3 bytes",
        ),
        (
            "unknown profile type",
            one("other", "other", b"abc"),
            "\"PNG:RawProfileTypeOther\": \"(Binary data ",
        ),
    ]);
}

// ProcessPNG's loop: chunks missing, cut short, too long, and data after the
// end.
#[test]
fn broken_files_match_perl() {
    let whole = png(2, &[]);
    let after = |data: &[u8]| [&whole[..], data].concat();
    let sized = |len: u32| [&start(2, &[])[..], &len.to_be_bytes(), b"tEXtTitle\0a"].concat();
    let samsung = samsung_tests::trailer(&[(0x0aa1, "MCC_Data", b"310")]);
    check(&[
        ("signature", SIGNATURE.to_vec(), "Truncated PNG image"),
        (
            "no header",
            [SIGNATURE, &chunk("IDAT", b""), &chunk("IEND", b"")].concat(),
            "PNG image did not start with IHDR",
        ),
        (
            "iPhone",
            [SIGNATURE, &chunk("CgBI", b"abcd"), &whole[8..]].concat(),
            "Non-standard PNG image (Apple iPhone format)",
        ),
        (
            "cut short",
            whole[..60].to_vec(),
            "Truncated PNG IEND chunk",
        ),
        (
            "cut in a header",
            whole[..36].to_vec(),
            "Truncated PNG image",
        ),
        ("no end", start(2, &[]), "Truncated PNG image"),
        ("long chunk", sized(1000), "Corrupted PNG image"),
        ("longest chunk", sized(0x7fff_ffff), "Corrupted PNG image"),
        ("invalid size", sized(0x8000_0000), "Invalid PNG chunk size"),
        ("largest size", sized(u32::MAX), "Invalid PNG chunk size"),
        (
            "short trailer",
            after(b"abc"),
            "[minor] Trailer data after PNG IEND chunk",
        ),
        ("trailer", after(b"abcdefghijkl"), "Trailer data after PNG"),
        (
            "chunks after the end",
            after(&[chunk("tEXt", b"Title\0a"), chunk("IEND", b"")].concat()),
            "\"PNG:Title\": \"a\"",
        ),
        (
            "samsung trailer",
            after(&samsung),
            "\"MakerNotes:MCCData\": \"United States / Guam (310)\"",
        ),
        (
            "repeated",
            png(
                2,
                &[
                    ("tEXt", b"Title\0a".to_vec()),
                    ("tEXt", b"Title\0b".to_vec()),
                    ("IHDR", header(3)),
                ],
            ),
            "\"PNG:Title\": \"b\"",
        ),
    ]);
}

// FoundPNG adds unknown keywords to its table, and ColorType stays set, for
// the rest of a session: the same files in both orders.
#[test]
fn sessions_match_perl_in_both_orders() {
    let dir = Scratch::new();
    let without_header = |chunks: &[Chunk]| {
        let mut file = png(2, chunks);
        file.drain(8..8 + 25);
        file
    };
    let transparent: Chunk = ("tRNS", vec![0, 1]);
    let mut files: Vec<PathBuf> = [
        without_header(std::slice::from_ref(&transparent)),
        png(3, std::slice::from_ref(&transparent)),
        without_header(&[transparent]),
        itxt("some key", [0, 0], "fr", "a"),
        text("some key", b"b"),
        itxt("some key", [0, 0], "de", "c"),
        text("Some key", b"d"),
        itxt("XML:com.adobe.xmp", [0, 0], "fr", "e"),
        itxt("XML:com.adobe.xmp", [0, 0], "", "f"),
    ]
    .iter()
    .enumerate()
    .map(|(i, file)| dir.write(&format!("{i}.png"), file))
    .collect();
    check_session(&files, "-all");
    files.reverse();
    check_session(&files, "-all");
}

// Data to inflate stops the read, wherever its chunk is.
#[test]
fn compressed_chunks_are_unsupported() {
    let dir = Scratch::new();
    for (i, chunk) in [
        ("iCCP", b"name\0\0abc".to_vec()),
        ("zTXt", b"Title\0\0abc".to_vec()),
        itxt_chunk("Title", [1, 0], "", "abc"),
        ("eXIf", b"\0\0\0\0\x01abc".to_vec()),
        ("zxIf", b"\0\0\0\0\x01abc".to_vec()),
    ]
    .into_iter()
    .enumerate()
    {
        let file = dir.write(&format!("{i}.png"), &png(2, &[chunk]));
        assert_eq!(unsupported_cause(&file), "compressed PNG chunk");
    }
}

// ImageDataHash adds up the data chunks, whole or cut short.
#[test]
fn image_data_hash_matches_perl() {
    let dir = Scratch::new();
    let title = || ("tEXt", b"Title\0a".to_vec());
    let end = chunk("IEND", b"");
    let two = [
        start(
            2,
            &[("IDAT", vec![1; 70_000]), ("IDAT", vec![2; 5]), title()],
        ),
        end.clone(),
    ]
    .concat();
    let empty = [start(2, &[("IDAT", vec![])]), end].concat();
    let cut = start(2, &[("IDAT", vec![1; 70_000])]);
    let files = [
        dir.write("two.png", &two),
        dir.write("empty.png", &empty),
        dir.write("no_crc.png", &cut[..cut.len() - 2]),
        dir.write("cut.png", &cut[..cut.len() - 1000]),
    ];
    let commands: Vec<Vec<String>> = files
        .iter()
        .flat_map(|file| {
            [
                "",
                "-fast ",
                "-api requesttags=imagedatahash ",
                "-fast -api requesttags=imagedatahash ",
            ]
            .map(|options| {
                let args = format!("-j -struct -G -all {options}{}", file.display());
                args.split(' ').map(String::from).collect()
            })
        })
        .collect();
    let out = check_commands(&commands);
    assert!(out.contains("\"File:ImageDataHash\": "), "{out}");
    assert!(out.contains("Truncated data"), "{out}");
}
