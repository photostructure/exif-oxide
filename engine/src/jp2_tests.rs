//! Jpeg2000.pm's files (JPEG 2000 with its codestreams, JPEG XL and JUMBF)
//! and GeoTiff.pm's keys, against vendored ExifTool: whole files built here,
//! read by both and compared.

use crate::exif_tests::{tiff_with, Entry};
use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg2000_tests::{jbox, jumb, long_box};
use crate::jpeg_tests::unsupported_cause;
use crate::png_tests::check_cases;

/// A JPEG 2000 file: the signature box, the file type box, then `boxes`.
fn jp2(brand: &[u8; 4], boxes: &[Vec<u8>]) -> Vec<u8> {
    let signature = jbox("jP  ", b"\r\n\x87\n");
    let ftyp = jbox("ftyp", &[&brand[..], b"\0\x01\x02\x03", brand].concat());
    [signature, ftyp, boxes.concat()].concat()
}

/// A JPEG XL file, as [`jp2`].
fn jxl(boxes: &[Vec<u8>]) -> Vec<u8> {
    let signature = jbox("JXL ", b"\r\n\x87\n");
    let ftyp = jbox("ftyp", b"jxl \0\0\0\0jxl ");
    [signature, ftyp, boxes.concat()].concat()
}

/// A box with `len` for its length, whatever its data.
fn raw(len: u32, type_: &str, data: &[u8]) -> Vec<u8> {
    [&len.to_be_bytes()[..], type_.as_bytes(), data].concat()
}

/// Reads each file for every tag, then all of them in one session, forwards
/// and back, with the hash of the image data.
fn check_images(cases: &[(&str, Vec<u8>, &str)], extension: &str) {
    check_cases(extension, cases);
    let dir = Scratch::new();
    let mut commands: Vec<Vec<String>> = cases
        .iter()
        .enumerate()
        .map(|(i, (_, data, _))| {
            let file = dir.write(&format!("{i}.{extension}"), data);
            let hash = "requesttags=imagedatahash";
            let file = file.to_str().expect("path");
            ["-j", "-struct", "-G", "-api", hash, "-fast", file]
                .map(String::from)
                .into()
        })
        .collect();
    commands.extend(commands.clone().into_iter().rev());
    check_commands(&commands);
}

#[test]
fn jpeg2000_files_match_perl() {
    let header = |bits: u8, more: &[Vec<u8>]| {
        let size = [&b"\0\0\0\x10\0\0\0\x20\0\x03"[..], &[bits], b"\x07\0\0"].concat();
        jbox("jp2h", &[jbox("ihdr", &size), more.concat()].concat())
    };
    let colr = |data: &[u8]| vec![header(7, &[jbox("colr", data)])];
    let image = jbox("jp2c", b"image data");
    let with = |boxes: &[Vec<u8>]| jp2(b"jp2 ", &[boxes, std::slice::from_ref(&image)].concat());
    let brand = |brand: &[u8; 4]| jp2(brand, std::slice::from_ref(&image));
    let after = |data: Vec<u8>| [with(&[]), data].concat();
    let mut second = with(&[header(7, &[])]);
    second[6..8].copy_from_slice(b"\x1a\x1a");
    let resolution = |type_: &str| {
        let boxes = jbox("res ", &jbox(type_, b"\0\x48\0\x01\0\x48\0\x01\x02\xfe"));
        with(&[header(7, &[boxes])])
    };
    let exif = |id: &[u8]| {
        let tiff = tiff_with("II", &[(0x0112, 3, 1, b"\x06\0")], &[]);
        with(&[jbox("uuid", &[id, &tiff].concat())])
    };
    let cut = "Truncated JPEG 2000 box";
    let is_jp2 = ":FileType\": \"JP2\"";
    let size = ":ImageHeight\": 16";
    let orientation = "\"EXIF:Orientation\"";
    let cases = [
        ("header", with(&[header(7, &[])]), "\"8 Bits, Unsigned\""),
        ("signed", with(&[header(0x87, &[])]), "\"8 Bits, Signed\""),
        ("variable", with(&[header(0xff, &[])]), "\"Variable\""),
        ("the other signature", second, size),
        ("jpx", brand(b"jpx "), ":FileType\": \"JPX\""),
        ("jpm", brand(b"jpm "), ":FileType\": \"JPM\""),
        ("jph", brand(b"jph "), ":FileType\": \"JPH\""),
        ("another brand", brand(b"a\0bc"), is_jp2),
        ("no brand", jbox("jP  ", b"\r\n\x87\n"), is_jp2),
        ("sRGB", with(&colr(b"\x01\0\0\0\0\0\x10")), "\"sRGB\""),
        ("vendor", with(&colr(b"\x04\xff\x01data")), "Vendor Color"),
        ("no colour", with(&colr(b"\x01")), "\"Enumerated\""),
        ("capture resolution", resolution("resc"), size),
        ("display resolution", resolution("resd"), size),
        ("EXIF", exif(b"JpgTiffExif->JP2"), orientation),
        (
            "EXIF of Digikam",
            exif(b"JpgTiffExif->JP2Exif\0\0"),
            "Reading non-standard UUID-EXIF_bad box",
        ),
        ("cut EXIF", exif(b"JpgTiffExif->JP2II"), "Bad IFD0"),
        (
            "XML",
            with(&[jbox("xml ", b"<a><b>1</b></a>")]),
            "\"XML:AB\": 1",
        ),
        (
            "JUMBF",
            with(&[jumb(b"cbor", "x", &[jbox("cbor", b"\xa1\x61a\x01")])]),
            "\"JUMBF:TagA\": 1",
        ),
        ("a cut header", after(b"1234567".to_vec()), cut),
        ("a cut box", after(raw(9, "url ", b"")), cut),
        (
            "a cut image",
            jp2(b"jp2 ", &[raw(99, "jp2c", b"data")]),
            cut,
        ),
        (
            "an unknown box past the end",
            after(raw(0xffff_ffff, "nope", b"")),
            is_jp2,
        ),
        (
            "the longest box",
            after(raw(0xffff_ffff, "url ", b"abc")),
            cut,
        ),
        (
            "an image to the end",
            jp2(b"jp2 ", &[raw(0, "jp2c", b"more image data")]),
            is_jp2,
        ),
        (
            "a box to the end",
            jp2(b"jp2 ", &[raw(0, "url ", b"never read")]),
            is_jp2,
        ),
        (
            "64 bits",
            jp2(b"jp2 ", &[long_box("jp2c", b"image"), jbox("url ", b"x")]),
            ":URL\": \"x\"",
        ),
        ("64 bits cut", jp2(b"jp2 ", &[raw(1, "jp2c", b"1234")]), cut),
        (
            "too short",
            jp2(b"jp2 ", &[raw(7, "jp2c", b"")]),
            "Invalid JPEG 2000 box length",
        ),
    ];
    check_images(&cases, "jp2");
}

/// A TIFF file with a GeoTiff directory of `keys`, and its parameters.
fn geotiff(order: &str, keys: &[u16], doubles: &[u8], text: &[u8]) -> Vec<u8> {
    let keys: Vec<u8> = keys
        .iter()
        .flat_map(|k| match order {
            "II" => k.to_le_bytes(),
            _ => k.to_be_bytes(),
        })
        .collect();
    let ifd0: [Entry; 3] = [
        (0x87af, 3, keys.len() as u32 / 2, &keys),
        (0x87b0, 12, doubles.len() as u32 / 8, doubles),
        (0x87b1, 2, text.len() as u32, text),
    ];
    let used = ifd0.iter().filter(|e| e.2 > 0).copied();
    tiff_with(order, &used.collect::<Vec<_>>(), &[])
}

#[test]
fn geotiff_keys_match_perl() {
    let double = [1.5f64.to_be_bytes(), (-2.0f64).to_be_bytes()].concat();
    let text = b"one|two|\0";
    // (version, revision, minor revision and number of keys, then for each
    //  key its ID, place, count and offset)
    let good = [
        [1, 1, 0, 6],
        [1024, 0, 1, 1],
        [1026, 0x87b1, 4, 0],
        [2049, 0x87b1, 4, 4],
        [2057, 0x87b0, 1, 0],
        [2059, 0x87b0, 2, 0],
        [9999, 0, 1, 7],
    ]
    .concat();
    let one = |key: [u16; 4]| geotiff("MM", &[[1, 1, 0, 1], key].concat(), &double, text);
    let alone = |keys: &[u16]| geotiff("MM", keys, &[], b"");
    let citation = ":GTCitation\": \"one\"";
    let bad = "Bad GeoTIFF directory";
    let cases = [
        ("good", geotiff("MM", &good, &double, text), citation),
        (
            "little endian",
            geotiff("II", &good, &double, text),
            citation,
        ),
        (
            "after the directory",
            alone(&[1, 1, 0, 1, 1024, 0x87af, 1, 8, 2]),
            ":GTModelType\"",
        ),
        ("past the text", one([1026, 0x87b1, 9, 1]), "Missing string"),
        (
            "past the doubles",
            one([2057, 0x87b0, 1, 2]),
            "Missing double",
        ),
        ("no count", one([1026, 0x87b1, 0, 0]), ":GeoTiffVersion\""),
        (
            "another place",
            one([1026, 7, 1, 0]),
            "Unknown GeoTiff location",
        ),
        (
            "no doubles",
            alone(&[1, 1, 0, 1, 2057, 0x87b0, 1, 0]),
            "Missing double",
        ),
        (
            "more keys than data",
            alone(&[1, 1, 0, 2, 1024, 0, 1, 1]),
            bad,
        ),
        ("short", alone(&[1, 1, 0]), ":FileType\""),
        ("shorter", alone(&[1, 1]), bad),
    ];
    check_cases("tif", &cases);
    let id = b"\xb1\x4b\xf8\xbd\x08\x3d\x4b\x43\xa5\xae\x8c\xd7\xd5\xa6\xce\x03";
    let tiff = geotiff("MM", &good, &double, text);
    let file = jp2(b"jp2 ", &[jbox("uuid", &[&id[..], &tiff].concat())]);
    check_images(&[("GeoJP2", file, citation)], "jp2");
}

#[test]
fn jxl_files_match_perl() {
    // codestream headers of every form, from pseudo-random bytes
    let mut state = 1u32;
    let mut codestreams: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..60 {
        let mut data = b"\xff\x0a".to_vec();
        for _ in 0..(i % 20 + 1) {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            data.push((state >> 16) as u8);
        }
        codestreams.push((i.to_string(), data));
    }
    let width = ":ImageWidth\"";
    let part = |data: &[u8]| jbox("jxlp", &[b"\0\0\0\0", data].concat());
    let streams = codestreams.iter().map(|(name, data)| (&name[..], data));
    // (ProcessJXL reads 12 bytes of a codestream first)
    let whole: Vec<_> = streams
        .clone()
        .filter(|(_, data)| data.len() >= 12)
        .map(|(name, data)| (name, data.clone(), width))
        .collect();
    check_images(&whole, "jxl");
    let boxes: Vec<_> = streams
        .clone()
        .map(|(name, data)| (name, jxl(&[jbox("jxlc", data)]), width))
        .collect();
    check_images(&boxes, "jxl");
    let parts: Vec<_> = streams
        .map(|(name, data)| (name, jxl(&[part(data)]), width))
        .collect();
    check_images(&parts, "jxl");

    let exif = |start: u32, data: &[u8]| jbox("Exif", &[&start.to_be_bytes(), data].concat());
    let tiff = tiff_with("II", &[(0x0112, 3, 1, b"\x06\0")], &[]);
    let orientation = "\"EXIF:Orientation\"";
    let is_jxl = ":FileType\": \"JXL\"";
    let cases = [
        ("EXIF", jxl(&[exif(0, &tiff)]), orientation),
        (
            "EXIF after a gap",
            jxl(&[exif(3, &[&b"abc"[..], &tiff].concat())]),
            orientation,
        ),
        ("EXIF too far", jxl(&[exif(999, &tiff)]), is_jxl),
        ("empty EXIF", jxl(&[jbox("Exif", b"")]), is_jxl),
        (
            "two parts",
            jxl(&[part(b"\xff\x0a\x03\x03\x03"), part(b"\xff\x0a\x08")]),
            width,
        ),
        (
            "not a codestream",
            jxl(&[jbox("jxlc", b"data"), jbox("jbrd", b"more")]),
            is_jxl,
        ),
        (
            "gain map",
            jxl(&[jbox("hrgm", b"data")]),
            ":GainMapImage\": \"(Binary data 4",
        ),
    ];
    check_images(&cases, "jxl");
    let dir = Scratch::new();
    for type_ in [b"xml ", b"Exif", b"jumb"] {
        let data = [&type_[..], b"\x0b\x02\x80data\x03"].concat();
        let file = dir.write("brotli.jxl", &jxl(&[jbox("brob", &data)]));
        assert!(unsupported_cause(&file).contains("ProcessBrotli"));
    }
}

#[test]
fn jumbf_files_match_perl() {
    let one = [jbox("cbor", b"\xa1\x61a\x01")];
    let c2pa = jumb(b"c2pa", "x", &one);
    let json = jumb(b"json", "x", &one);
    // (a .c2pa file keeps that type whatever its boxes hold)
    let is_c2pa = "\"File:FileType\": \"C2PA\"";
    for (extension, file_type) in [("c2pa", is_c2pa), ("jumbf", "\"File:FileType\": \"JUMBF\"")] {
        let cases = [
            ("C2PA", c2pa.clone(), is_c2pa),
            ("JUMBF", json.clone(), file_type),
            ("two", [&c2pa[..], &json].concat(), "\"JUMBF:TagA\": 1"),
        ];
        check_cases(extension, &cases);
    }
}

/// A JPEG 2000 codestream: `segments` (marker, data) after its start, the
/// start of its data, then `tail`.
fn j2c(segments: &[(u8, &[u8])], tail: &[u8]) -> Vec<u8> {
    let mut out = b"\xff\x4f".to_vec();
    for (marker, data) in segments {
        out.extend([0xff, *marker]);
        out.extend((data.len() as u16 + 2).to_be_bytes());
        out.extend_from_slice(data);
    }
    [&out[..], b"\xff\x93", tail].concat()
}

/// The data of a SIZ segment: 32 by 16.
fn siz() -> Vec<u8> {
    [&b"\0\0\0\0\0\x20\0\0\0\x10"[..], &[0; 26]].concat()
}

#[test]
fn codestreams_match_perl() {
    let siz = siz();
    let siz: (u8, &[u8]) = (0x51, &siz);
    let with = |segments: &[(u8, &[u8])]| j2c(&[&[siz], segments].concat(), b"image\xff\xd9");
    let start = &with(&[])[..42];
    let four = [start, b"\xff\x74\0\0\0\x08data\xff\x93image"].concat();
    let width = "\"File:ImageWidth\": 32";
    let cases = [
        ("size", with(&[]), width),
        ("two sizes", with(&[siz]), width),
        (
            "text",
            with(&[(0x64, b"\0\x01caf\xe9"), (0x52, b"style")]),
            "\"File:Comment\": \"caf\u{e9}\"",
        ),
        (
            "binary comment",
            with(&[(0x64, b"\0\0data")]),
            "\"File:Comment\": \"(Binary data 4",
        ),
        ("other comment", with(&[(0x64, b"\0\x02ab")]), "\"ab\""),
        (
            "an extension",
            with(&[(0x64, b"\xff\xffab")]),
            "(Binary data 2",
        ),
        ("empty comment", with(&[(0x64, b"\0\x01")]), width),
        ("four-byte length", four, width),
        ("no end", start.to_vec(), "JPEG format error"),
    ];
    check_images(&cases, "j2c");
    check_cases("jp2", &cases);
}

// A codestream gives the JPEG reader more marker names for the rest of the
// session.
#[test]
fn marker_names_of_a_codestream_match_perl() {
    let dir = Scratch::new();
    let skipped = |marker: u8| {
        let mut file = jpeg_with(&[(marker, b"data".to_vec()), (0xfe, b"text".to_vec())]);
        file.splice(10..10, *b"junk"); // after the first segment
        file
    };
    let jpeg = dir.write("a.jpg", &skipped(0x52));
    let other = dir.write("b.jpg", &skipped(0x59));
    let stream = dir.write("a.j2c", &j2c(&[(0x51, &siz())], b"image"));
    let files = [jpeg.clone(), other.clone(), stream, jpeg, other];
    let out = check_session(&files, "-all");
    assert!(out.contains("bytes after JPEG COD segment"), "{out}");
}
