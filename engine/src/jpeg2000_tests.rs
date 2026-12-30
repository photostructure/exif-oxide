//! Jpeg2000.pm's JUMBF boxes, with CBOR.pm and JSON.pm reading what they
//! hold, against vendored ExifTool: whole files built here, read by both and
//! compared.

use std::path::{Path, PathBuf};

use crate::exif_tests::{tiff_with, Entry};
use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::png_tests::png;
use crate::quicktime_tests::ftyp;

/// A box: its length, type and data.
pub(crate) fn jbox(type_: &str, data: &[u8]) -> Vec<u8> {
    let len = (data.len() as u32 + 8).to_be_bytes();
    [&len[..], type_.as_bytes(), data].concat()
}

/// A box with a 64-bit length.
pub(crate) fn long_box(type_: &str, data: &[u8]) -> Vec<u8> {
    let len = (data.len() as u64 + 16).to_be_bytes();
    [b"\0\0\0\x01", type_.as_bytes(), &len[..], data].concat()
}

/// A description box: a UUID that starts with `type_`, the toggles, and the
/// fields they announce.
fn jumd(type_: &[u8; 4], toggles: u8, fields: &[u8]) -> Vec<u8> {
    let uuid = b"\0\x11\0\x10\x80\0\0\xaa\0\x38\x9b\x71";
    jbox("jumd", &[type_, &uuid[..], &[toggles], fields].concat())
}

/// A superbox with a label, then `boxes`.
pub(crate) fn jumb(type_: &[u8; 4], label: &str, boxes: &[Vec<u8>]) -> Vec<u8> {
    let head = jumd(type_, 3, &[label.as_bytes(), b"\0"].concat());
    jbox("jumb", &[head, boxes.concat()].concat())
}

/// A PNG file with its C2PA chunk.
fn c2pa(jumbf: &[u8]) -> Vec<u8> {
    png(2, &[("caBX", jumbf.to_vec())])
}

pub(crate) fn cbor_png(data: &[u8]) -> Vec<u8> {
    c2pa(&jumb(b"cbor", "c2pa.test", &[jbox("cbor", data)]))
}

pub(crate) fn json_png(text: &str) -> Vec<u8> {
    c2pa(&jumb(
        b"json",
        "c2pa.test",
        &[jbox("json", text.as_bytes())],
    ))
}

/// `{"a": value}`
fn cbor_a(value: &[u8]) -> Vec<u8> {
    cbor_png(&[b"\xa1\x61a", value].concat())
}

/// Reads each file in one session: every tag, then the JUMBF tags without
/// their print conversions, then the JUMBF block.
fn check_documents(cases: &[(&str, Vec<u8>, &str)], extension: &str) {
    let dir = Scratch::new();
    for tag in ["-all", "-JUMBF:*#", "-JUMBF:JUMBF"] {
        let commands: Vec<Vec<String>> = cases
            .iter()
            .enumerate()
            .map(|(i, (_, data, _))| {
                let file = dir.write(&format!("{i}.{extension}"), data);
                command(tag, &file)
            })
            .collect();
        let out = check_commands(&commands);
        if tag == "-all" {
            let outputs = cases.iter().zip(out.split("\n}]\n"));
            let failed: Vec<String> = outputs
                .filter(|((_, _, expected), out)| !out.contains(expected))
                .map(|((name, _, expected), out)| format!("{name}, {expected}: {out}"))
                .collect();
            assert!(failed.is_empty(), "{}", failed.join("\n"));
        }
    }
}

/// Reads `tag`, and a tag that every file has.
fn command(tag: &str, file: &Path) -> Vec<String> {
    let file = file.to_str().expect("path");
    ["-j", "-struct", "-G", "-File:FileType", tag, file]
        .map(String::from)
        .into()
}

// A document number for each superbox inside another, and none for the boxes
// after one that ends.
#[test]
fn nested_documents_match_perl() {
    let one = jbox("cbor", b"\xa1\x61a\x01");
    let inner = jumb(b"cbor", "inner", std::slice::from_ref(&one));
    let outer = jumb(b"c2pa", "outer", &[inner.clone(), inner, one.clone()]);
    let deep = jumb(b"c2pa", "deep", &[outer, one]);
    let file = c2pa(&[&deep[..], &deep].concat());
    let dir = Scratch::new();
    let file = dir.write("deep.png", &file);
    let tag_a = "\"JUMBF:TagA\": 1";
    for (tag, expected) in [
        ("-Doc1:all", "\"JUMBF:JUMDLabel\": \"deep\""),
        ("-Doc1-1:all", "\"JUMBF:JUMDLabel\": \"outer\""),
        ("-Doc1-2:all", "\"File:FileType\": \"PNG\""),
        ("-Doc1-1-2:all", tag_a),
        ("-Doc2-1-1:all", tag_a),
        ("-Main:all", tag_a),
        ("-JUMBF:JUMBF", "\"JUMBF:JUMBF\": \"(Binary data"),
    ] {
        let out = check_commands(&[command(tag, &file)]);
        assert!(out.contains(expected), "{tag}: {out}");
    }
}

// Perl warns on stderr at the 100th ProcessDirectory call that is running.
#[test]
fn deeply_nested_boxes_match_perl() {
    let nested = |levels: usize| {
        c2pa(&(0..levels).fold(jbox("c2sh", b"x"), |inner, _| jbox("jumb", &inner)))
    };
    let dir = Scratch::new();
    check_session(&[dir.write("98.png", &nested(98))], "-all");
    for levels in [99, 8000] {
        let cause = unsupported_cause(&dir.write("deep.png", &nested(levels)));
        assert!(cause.contains("deep recursion"), "{levels}: {cause}");
    }
}

// The tag of a TIFF file, and the atom of an MP4 file.
#[test]
fn jumbf_in_other_files_matches_perl() {
    let head = jumd(b"c2pa", 7, b"label\0\0\0\x01\x02");
    let boxes = jbox("jumb", &[head, jbox("cbor", b"\xa1\x61a\x01")].concat());
    let tiff = |order: &str| tiff_with(order, &[(0xcd41, 7, boxes.len() as u32, &boxes)], &[]);
    let id = ":JUMDID\": 258";
    check_documents(
        &[
            ("little-endian", tiff("II"), id),
            ("big-endian", tiff("MM"), id),
        ],
        "tif",
    );
    let uuid = b"\xd8\xfe\xc3\xd6\x1b\x0e\x48\x3c\x92\x97\x58\x28\x87\x7e\xc4\x81";
    let atom = |kind: &[u8], data: &[u8]| {
        let atom = jbox("uuid", &[&uuid[..], &[0; 4], kind, data].concat());
        [ftyp(b"mp42"), atom].concat()
    };
    let manifest = [&[0; 8][..], &boxes].concat();
    check_documents(
        &[
            ("manifest", atom(b"manifest\0", &manifest), id),
            ("merkle", atom(b"merkle\0", b"\xa1\x61b\x02"), ":FileType\""),
        ],
        "mp4",
    );
}

// Binary data gets the name of its superbox's label, which is cleaned up.
#[test]
fn labels_name_binary_data_like_perl() {
    let boxes = [
        jbox("bfdb", b"\0image/jpeg\0name.jpg\0\0"),
        jbox("bidb", b"\xff\xd8data"),
        jbox("c2sh", b"salt"),
        jbox("jp2c", b"preview"),
        jbox("free", b"not a tag"),
        jbox("nope", b"not a tag either"),
    ];
    let labelled = |label: &str| c2pa(&jumb(b"bidb", label, &boxes));
    check_documents(
        &[
            (
                "thumbnail",
                labelled("c2pa.thumbnail.claim.jpeg"),
                ":C2PAThumbnailClaimJpegType\": \"image/jpeg, name.jpg\"",
            ),
            ("underlines", labelled("c2pa__a__b.1x"), "C2PA_a__b1xType"),
            ("no letters", labelled("..."), ":TagType\""),
            ("one letter", labelled("x"), ":TagXType\""),
            ("empty", labelled(""), ":TagType\""),
            ("inside", labelled("my c2pa"), ":MyC2PAType\""),
            (
                "no label",
                c2pa(&jbox(
                    "jumb",
                    &[jumd(b"bidb", 0, b""), boxes.concat()].concat(),
                )),
                ":BinaryDataType\": \"image/jpeg, name.jpg\"",
            ),
            (
                "type alone",
                c2pa(&jumb(b"bidb", "a", &[jbox("bfdb", b"\0")])),
                ":TagAType\": \"\"",
            ),
        ],
        "png",
    );
}

#[test]
fn description_boxes_match_perl() {
    let alone = |jumd: Vec<u8>| c2pa(&jbox("jumb", &jumd));
    let with = |toggles: u8, fields: &[u8]| alone(jumd(b"c2pa", toggles, fields));
    let sig = [7u8; 32];
    check_documents(
        &[
            (
                "every field",
                with(15, &[b"label\0\0\0\x01\x02", &sig[..]].concat()),
                ":JUMDID\": 258",
            ),
            (
                "a type that isn't text",
                alone(jbox("jumd", &[0xe9; 17])),
                ":JUMDType\": \"e9e9e9e9-e9e9-e9e9-e9e9e9e9e9e9e9e9\"",
            ),
            ("cut", alone(jbox("jumd", &[1; 16])), "Truncated JUMD"),
            ("empty", alone(jbox("jumd", b"")), "Truncated JPEG 2000 box"),
            (
                "no end of label",
                with(3, b"label"),
                "Missing JUMD label terminator",
            ),
            (
                "end of label in the next box",
                alone([jumd(b"c2pa", 3, b"label"), jbox("free", b"")].concat()),
                ":JUMDLabel\": \"label\"",
            ),
            ("no ID", with(4, b"\0\0\0"), "Missing JUMD ID"),
            (
                "no signature",
                with(8, &sig[..31]),
                "Missing JUMD signature",
            ),
            (
                "a private box",
                with(3, &[&b"label\0"[..], &jbox("c2sh", b"salt")].concat()),
                ":LabelSalt\": \"73616c74\"",
            ),
            (
                "extra data",
                with(3, b"label\0abc"),
                "[minor] Extra data in JUMD box 3 bytes)",
            ),
            (
                "8 extra bytes",
                with(3, b"label\x0012345678"),
                "Truncated JPEG 2000 box",
            ),
        ],
        "png",
    );
}

#[test]
fn box_sizes_match_perl() {
    let head = jumd(b"c2pa", 3, b"label\0");
    let superbox = |boxes: &[u8]| c2pa(&jbox("jumb", &[&head[..], boxes].concat()));
    let sized =
        |len: u32, data: &[u8]| superbox(&[&len.to_be_bytes(), &b"c2sh"[..], data].concat());
    let cut = "Truncated JPEG 2000 box";
    let invalid = "Invalid JPEG 2000 box length";
    let salt = ":LabelSalt\": \"73616c74\"";
    let mut huge = long_box("c2sh", b"salt");
    huge[11] = 1;
    let mut short = long_box("c2sh", b"salt");
    short[15] = 15;
    let unknown = [&100u32.to_be_bytes()[..], b"nope", b"data5678"].concat();
    check_documents(
        &[
            ("to the end", sized(0, b"salt"), salt),
            ("empty at the end", sized(8, b""), cut),
            (
                "empty",
                superbox(&[jbox("c2sh", b""), jbox("free", b"1")].concat()),
                ":LabelSalt\": \"\"",
            ),
            ("less than its header", sized(7, b"salt"), invalid),
            ("past the end", sized(13, b"salt"), cut),
            ("the longest", sized(u32::MAX, b"salt"), cut),
            ("64 bits", superbox(&long_box("c2sh", b"salt")), salt),
            ("over 4 GB", superbox(&huge), "boxes > 4 GB"),
            ("64 bits, too short", superbox(&short), invalid),
            ("64 bits, cut", sized(1, b"1234567"), cut),
            ("unknown, past the end", superbox(&unknown), cut),
            ("not a box", superbox(b"1234567"), cut),
            ("no superbox", c2pa(&jbox("c2sh", b"salt")), "C2PASaltHash"),
            ("nothing", c2pa(b""), "\"PNG:Interlace\""),
            (
                "a preview outside a superbox",
                c2pa(&jbox("jp2c", b"data")),
                "\"PNG:Interlace\"",
            ),
        ],
        "png",
    );
}

#[test]
fn other_boxes_match_perl() {
    let xmp = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
               xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
               rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:format>text\
               </dc:format></rdf:Description></rdf:RDF></x:xmpmeta>";
    let one = |type_: &str, data: &[u8]| c2pa(&jumb(b"json", "label", &[jbox(type_, data)]));
    let uuid = |id: &[u8], data: &[u8]| one("uuid", &[id, data].concat());
    let xmp_id = b"\xbe\x7a\xcf\xcb\x97\xa9\x42\xe8\x9c\x71\x99\x94\x91\xe3\xaf\xac";
    let tail = b"\0\x11\0\x10\x80\0\0\xaa\0\x38\x9b\x71";
    check_documents(
        &[
            ("XML", one("xml ", b"<a><b>1</b></a>"), ":AB\": 1"),
            ("XMP", uuid(xmp_id, xmp.as_bytes()), ":Format\": \"text\""),
            ("URL", one("url ", b"http://example.com/\0"), "example.com"),
            ("text label", one("lbl ", b"text"), ":Label\": \"text\""),
            (
                "claim signature",
                uuid(&[&b"c2cs"[..], tail].concat(), b"\xa1\x61a\x05"),
                ":TagA\": 5",
            ),
            (
                "signature",
                uuid(&[&b"casg"[..], tail].concat(), b"text"),
                ":Label\"",
            ),
            ("unknown UUID", uuid(&[1; 16], b"data"), ":JUMDLabel\""),
            ("a UUID cut", uuid(&xmp_id[..9], b""), ":JUMDLabel\""),
        ],
        "png",
    );
    let brotli = c2pa(&jbox("brob", b"xml \x0b\x02\x80data\x03"));
    let file = Scratch::new();
    let file = file.write("brotli.png", &brotli);
    assert!(unsupported_cause(&file).contains("ProcessBrotli"));
}

#[test]
fn cbor_values_match_perl() {
    let text = |s: &str| [&[0x78, s.len() as u8], s.as_bytes()].concat();
    let tagged = |tag: u8, value: &[u8]| cbor_a(&[&[0xc0 | tag], value].concat());
    let nested = [vec![0x81; 97], vec![1]].concat();
    let cases = [
        // (first, because the session's first value of a tag decides whether it
        // is a list)
        ("list", cbor_a(b"\x83\x01\x02\x82\x03\x04"), "[1,2,3,4]"),
        ("integer", cbor_a(b"\x17"), ":TagA\": 23"),
        ("8 bits", cbor_a(b"\x18\xff"), ":TagA\": 255"),
        ("16 bits", cbor_a(b"\x19\x01\x02"), ":TagA\": 258"),
        ("32 bits", cbor_a(b"\x1a\xff\xff\xff\xff"), "4294967295"),
        (
            "64 bits",
            cbor_a(&[&[0x1b][..], &[0xff; 8]].concat()),
            "18446744073709551615",
        ),
        ("negative", cbor_a(b"\x29"), ":TagA\": -9"),
        (
            "negative 64 bits",
            cbor_a(&[&[0x3b][..], &[0xff; 8]].concat()),
            "e+19",
        ),
        ("negative zero", cbor_a(b"\x20"), ":TagA\": 0"),
        ("no count", cbor_a(b"\x1f"), ":TagA\": -1"),
        ("bytes", cbor_a(b"\x43abc"), "(Binary data 3 bytes"),
        (
            "text",
            cbor_a("\u{78}\u{5}caf\u{e9}".as_bytes()),
            "caf\u{e9}",
        ),
        ("empty text", cbor_a(b"\x60"), ":TagA\": \"\""),
        (
            "text in parts",
            cbor_a(b"\x7f\x62ab\x61c\x05\xff"),
            "\"abc5\"",
        ),
        ("no parts", cbor_a(b"\x5f\xff"), ":TagA\": \"\""),
        ("empty list", cbor_a(b"\x80"), ":JUMDLabel\""),
        ("list to a break", cbor_a(b"\x9f\x01\x02\xff"), "[1,2]"),
        (
            "structure",
            cbor_a(b"\xa3\x61z\x01\x61b\x82\xa1\x61c\x02\x41x\x61z\x03"),
            "\"z\": 3",
        ),
        ("empty structure", cbor_a(b"\xa0"), ":TagA\": {"),
        (
            "structure to a break",
            cbor_a(b"\xbf\x61z\x01\x61y\xff"),
            "\"z\": 1",
        ),
        (
            "list of structures",
            cbor_a(b"\x82\xa1\x61b\x01\xa1\x61b\x02"),
            "[{",
        ),
        (
            "simple values",
            cbor_a(b"\x84\xf4\xf5\xf6\xf7"),
            "[false,true",
        ),
        ("float", cbor_a(b"\xfa\x3f\xc0\0\0"), ":TagA\": 1.5"),
        (
            "double",
            cbor_a(b"\xfb\x3f\xf8\0\0\0\0\0\0"),
            ":TagA\": 1.5",
        ),
        ("infinite", cbor_a(b"\xfa\x7f\x80\0\0"), "\"Inf\""),
        ("half zero", cbor_a(b"\xf9\0\0"), "\"Inf\""),
        ("half negative zero", cbor_a(b"\xf9\x80\0"), "\"-Inf\""),
        ("half small", cbor_a(b"\xf9\0\x01"), ":TagA\": 1"),
        (
            "half small and negative",
            cbor_a(b"\xf9\x80\x02"),
            ":TagA\": -5.9",
        ),
        (
            "date",
            tagged(0, &text("2024-01-02T03:04:05Z")),
            "2024:01:02 03:04:05Z",
        ),
        ("no date", tagged(0, &text("today")), "\"today\""),
        ("date in a number", tagged(0, b"\x05"), ":TagA\": 5"),
        ("date in bytes", tagged(0, b"\x41a"), "(Binary data 1 bytes"),
        ("time", tagged(1, b"\x1a\x5f\0\0\0"), "2020:07:0"),
        ("time zero", tagged(1, b"\0"), "0000:00:00 00:00:00"),
        (
            "time with a fraction",
            tagged(1, b"\xfb\x41\xd7\xc0\0\0\x20\0\0"),
            ".500000",
        ),
        ("time in text", tagged(1, b"\x631,5"), ":01.500000"),
        ("time that isn't one", tagged(1, b"\x61x"), ":TagA\": \"x\""),
        (
            "big",
            tagged(2, b"\x4a\x01\x02\x03\x04\x05\x06\x07\x08\x09\x10"),
            "e+21",
        ),
        (
            "big and negative",
            tagged(3, b"\x42\x01\0"),
            ":TagA\": -256",
        ),
        ("big zero", tagged(3, b"\x40"), ":TagA\": 0"),
        ("big in text", tagged(2, b"\x61a"), ":TagA\": \"a\""),
        ("decimal", tagged(4, b"\x82\x22\x19\x01\0"), ":TagA\": 2.56"),
        ("big float", tagged(5, b"\x82\x03\x05"), ":TagA\": 40"),
        ("decimal of text", tagged(4, b"\x82\x61a\x05"), "[\"a\",5]"),
        (
            "decimal of three",
            tagged(4, b"\x83\x01\x02\x03"),
            "[1,2,3]",
        ),
        ("another tag", tagged(0x12, b"\x05"), ":TagA\": 5"),
        ("tags", cbor_a(b"\xd9\x01\0\xc1\0"), "0000:00:00"),
        ("97 lists", cbor_a(&nested), ":TagA\": 1"),
    ];
    check_documents(&cases, "png");
}

#[test]
fn cbor_boxes_match_perl() {
    let cut = "Truncated CBOR data";
    let cases = [
        ("nothing", cbor_png(b""), ":JUMDLabel\""),
        ("a list", cbor_png(b"\x82\x01\xa1\x61b\x02"), ":Item0\": 1"),
        (
            "two maps",
            cbor_png(b"\xa1\x61a\x01\xa1\x61b\x02"),
            ":TagB\": 2",
        ),
        (
            "padding",
            cbor_png(b"\xa1\x61a\x01\0\xa1\x61b\x02"),
            ":TagA\": 1",
        ),
        (
            "a zero in text",
            cbor_png(b"\x610\xa1\x61b\x02"),
            "JUMDLabel",
        ),
        (
            "a value alone",
            cbor_png(b"\x05\xa1\x61b\x02"),
            ":TagB\": 2",
        ),
        (
            "keys of a table",
            cbor_png(
                b"\xa5\x68dc:title\x61t\x6cdocumentID\x20\x20\x61d\x66GROUPS\x01\
                  \x6cc2pa.actions\x02\x01\x03",
            ),
            ":Title\": \"t\"",
        ),
        (
            "ON1 settings",
            cbor_png(b"\xa1\x78\x38settings12345678-1234-1234-1234-123456789012MetadataName\x61n"),
            "ON1_SettingsMetadataName",
        ),
        (
            "a key twice",
            cbor_png(b"\xa2\x61a\x01\x61a\x02"),
            ":TagA\": 2",
        ),
        ("cut", cbor_png(b"\xa1\x61a"), cut),
        (
            "a longer map",
            cbor_png(&[&[0xbb][..], &[0xff; 8]].concat()),
            cut,
        ),
        ("a longer list", cbor_png(b"\x9a\xff\xff\xff\xff\x01"), cut),
        (
            "cut integer",
            cbor_a(b"\x1a\0\0\0"),
            "Truncated CBOR integer value",
        ),
        ("cut text", cbor_a(b"\x62a"), "Truncated CBOR string value"),
        (
            "longest text",
            cbor_a(&[&[0x7b][..], &[0xff; 8]].concat()),
            "string value",
        ),
        ("reserved", cbor_a(b"\x1c"), "Invalid CBOR integer type 28"),
        (
            "simple value",
            cbor_a(b"\xf8\x20"),
            "Invalid CBOR type 7 variant 32",
        ),
        (
            "a break in a list",
            cbor_a(b"\x82\x01\xff"),
            "Unexpected list terminator",
        ),
    ];
    check_documents(&cases, "png");
}

// Where Perl warns on stderr, or prints the address of a reference.
#[test]
fn cbor_perl_warns_about_is_unsupported() {
    let dir = Scratch::new();
    let nested = [vec![0x81; 98], vec![1]].concat();
    for (name, file, cause) in [
        ("half float", cbor_a(b"\xf9\x3c\0"), "half-precision"),
        ("simple value 0", cbor_a(b"\xe0"), "simple value"),
        ("break", cbor_png(b"\xff"), "break"),
        ("date of a break", cbor_a(b"\xc0\xff"), "break"),
        ("bytes in parts", cbor_a(b"\x5f\x41a\xff"), "address"),
        ("bytes as a key", cbor_png(b"\xa1\x41a\x01"), "address"),
        (
            "ordered keys",
            cbor_png(b"\xa1\x6e_ordered_keys_\x01"),
            "_ordered_keys_",
        ),
        ("98 lists", cbor_a(&nested), "deep recursion"),
    ] {
        let found = unsupported_cause(&dir.write("a.png", &file));
        assert!(found.contains(cause), "{name}: {found}");
    }
}

#[test]
fn json_values_match_perl() {
    let deep = format!("{{\"a\":{}1{}}}", "[".repeat(97), "]".repeat(97));
    // (a buffer's last byte is the number)
    let longer = |n: u8| format!("{{\"a\":\"{}\\\"b\",\"c\":{n}}}", "x".repeat(65520));
    let odd = format!("{{\"a\":\"{}\",\"b\" : 12}}", "x".repeat(65524));
    let bad = "Unrecognized C2PATest box";
    let cases = [
        (
            "values",
            json_png(r#"{"a":1,"b":"x","c":true,"d":null,"e":-1.50,"f":""}"#),
            ":TagE\": -1.50",
        ),
        ("a list", json_png(r#"{"a":[1,"2",[3]],"b":[]}"#), "[1,2,3]"),
        (
            "a structure",
            json_png(r#"{"c2pa:a":{"b":1,"@c":{"2d":[{"e":1}]}},"d":{}}"#),
            "\"@c\": {",
        ),
        (
            "escapes",
            json_png(r#"{"a":"\u00e9\n\"\\\/\q\u20ACx"}"#),
            "\u{20ac}x",
        ),
        (
            "base64",
            json_png(r#"{"a":"base64:YWJj","b":"base64:YWI"}"#),
            ":TagA\": \"abc\"",
        ),
        (
            "white space",
            json_png(" \r\n{ \"a\" : 1 , \"b\" : [ 2 ] } \n"),
            ":TagB\": 2",
        ),
        (
            "byte order mark",
            json_png("\u{feff}{\"a\":1}"),
            ":TagA\": 1",
        ),
        (
            "two objects",
            json_png(r#"[{"a":1},2,{"b":3}]"#),
            ":TagB\": 3",
        ),
        (
            "source files",
            json_png(r#"[{"SourceFile":"b","a":1},{"sourcefile":"a","b":3}]"#),
            ":TagB\": 3",
        ),
        (
            "a source file",
            json_png(r#"{"SourceFile":"x"}"#),
            ":SourceFile\"",
        ),
        ("empty object", json_png("{}"), ":JUMDLabel\""),
        ("no value", json_png(r#"{"a":}"#), bad),
        ("no colon", json_png(r#"{"a" 1}"#), bad),
        ("no comma", json_png(r#"{"a":1 "b":2}"#), bad),
        ("no comma in a list", json_png(r#"{"a":[1 2]}"#), bad),
        ("no end", json_png(r#"{"a":1,"b":{"c":2"#), ":JUMDLabel\""),
        ("no end of text", json_png(r#"{"a":"1"#), bad),
        ("a number", json_png("12 "), bad),
        ("nothing", json_png(" "), bad),
        ("a list of numbers", json_png("[1,2]"), bad),
        ("more than a buffer", json_png(&longer(1)), ":TagC\": 1"),
        // (a token that is false in Perl is read again)
        ("0 at the end of a buffer", json_png(&longer(0)), bad),
        (
            "a key at the end of a buffer",
            json_png(&odd),
            ":TagB\": 12",
        ),
        ("97 lists", json_png(&deep), ":TagA\": 1"),
        (
            "keys of a table",
            json_png(r#"{"ON1_SettingsMetadataUsage":"u","NOTES":"n","a b":1,"1":2}"#),
            ":ON1_SettingsMetadataUsage\": \"u\"",
        ),
    ];
    check_documents(&cases, "png");
    let dir = Scratch::new();
    let deep = format!("{{\"a\":{}1{}}}", "[".repeat(98), "]".repeat(98));
    for (name, text, cause) in [
        ("98 lists", &deep[..], "deep recursion"),
        ("an object as a key", r#"{{"a":1}:2}"#, "address"),
        ("ordered keys", r#"{"_ordered_keys_":1}"#, "_ordered_keys_"),
        // (GetValue takes the object for a Composite tag's required tags, by
        // array index)
        (
            "an object with a conversion",
            r#"{"adjustmentsSettingsStatisticsLightMap":{"99999999999999":"x"}}"#,
            "a structure in a tag with a conversion",
        ),
        (
            "two source files",
            r#"{"sourcefile":1,"SOURCEFILE":2}"#,
            "SourceFile",
        ),
    ] {
        let found = unsupported_cause(&dir.write("a.png", &json_png(text)));
        assert!(found.contains(cause), "{name}: {found}");
    }
}

// JSON.pm forgets the tags it added when the next JSON box starts; CBOR.pm
// keeps them, with the flags of the first value.
#[test]
fn tags_added_by_an_earlier_file_match_perl() {
    let dir = Scratch::new();
    let mut files: Vec<PathBuf> = [
        ("json1", json_png(r#"{"k":{"x":1},"l":[1]}"#)),
        ("json2", json_png(r#"{"k":2,"l":{"y":[1,2]}}"#)),
        ("cbor1", cbor_png(b"\xa2\x61k\xa1\x61x\x01\x61l\x81\x01")),
        (
            "cbor2",
            cbor_png(b"\xa2\x61k\x82\x01\x02\x61l\xa1\x61y\x02"),
        ),
    ]
    .iter()
    .map(|(name, data)| dir.write(&format!("{name}.png"), data))
    .collect();
    check_session(&files, "-all");
    files.reverse();
    check_session(&files, "-all");
}

/// An APP11 segment: the box instance number, the sequence number, and the
/// part of the box after them.
fn app11(seq: u32, part: &[u8]) -> (u8, Vec<u8>) {
    (0xeb, [b"JP\0\x01", &seq.to_be_bytes()[..], part].concat())
}

#[test]
fn jpeg_segments_match_perl() {
    let jumbf = jumb(b"cbor", "c2pa.test", &[jbox("cbor", b"\xa1\x61a\x01")]);
    let (head, data) = jumbf.split_at(8);
    // each segment repeats the box's header
    let part = |seq: u32, from: usize, to: usize| app11(seq, &[head, &data[from..to]].concat());
    let len = data.len();
    let mut swapped = jumbf.clone();
    swapped[..4].reverse();
    swapped[4..8].reverse();
    let typed = |type_: &[u8; 4]| [&jumbf[..4], type_, data].concat();
    let ok = "\"JUMBF:TagA\": 1";
    let missing = "Invalid JUMBF size or missing JUMBF chunk";
    let zero = "Incorrect JUMBF sequence numbering (should start from 0, not 1)";
    let file = |segments: &[(u8, Vec<u8>)]| jpeg_with(segments);
    let cases = [
        ("one", file(&[app11(1, &jumbf)]), ok),
        ("two", file(&[part(1, 0, 20), part(2, 20, len)]), ok),
        (
            "two, swapped",
            file(&[part(2, 20, len), part(1, 0, 20)]),
            ok,
        ),
        ("from zero", file(&[part(0, 0, 20), part(1, 20, len)]), zero),
        ("one twice", file(&[app11(1, &jumbf), app11(1, &jumbf)]), ok),
        ("a gap", file(&[part(1, 0, 20), part(3, 20, len)]), missing),
        (
            "a duplicate",
            file(&[part(1, 0, 20), part(1, 20, len)]),
            "Duplicate JUMBF",
        ),
        ("the last number", file(&[part(9_999_999, 0, len)]), missing),
        ("a part missing", file(&[part(1, 0, 20)]), missing),
        (
            "too much",
            file(&[app11(1, &[&jumbf[..], b"x"].concat())]),
            missing,
        ),
        ("empty parts", file(&[part(1, 0, 0), part(1, 0, len)]), ok),
        (
            "wrong byte order",
            file(&[app11(1, &swapped)]),
            "Wrong byte order in C2PA",
        ),
        (
            "length 7",
            file(&[app11(1, b"\0\0\0\x07jumb")]),
            "Invalid JUMBF segment",
        ),
        (
            "length 1",
            file(&[app11(1, b"\0\0\0\x01jumb1234567")]),
            "Invalid JUMBF segment",
        ),
        (
            "length 8",
            file(&[app11(1, b"\0\0\0\x08jumb")]),
            "Truncated JPEG 2000 box",
        ),
        (
            "another box",
            file(&[app11(1, &typed(b"nope"))]),
            ":FileType\"",
        ),
        (
            "two types",
            file(&[part(1, 0, 20), app11(1, &typed(b"free"))]),
            missing,
        ),
        (
            "no type",
            file(&[app11(1, b"\0\0\0\x08jum")]),
            ":FileType\"",
        ),
    ];
    check_documents(&cases, "jpg");
    let long = app11(1, &long_box("jumb", data));
    let dir = Scratch::new();
    let file = dir.write("long.jpg", &jpeg_with(&[long]));
    assert!(unsupported_cause(&file).contains("64-bit length"));
}

// A nested document's number is the index of an array where a Composite tag
// is made for each document, which Perl warns about.
#[test]
fn composite_tags_from_nested_documents_are_unsupported() {
    let latitude = [0, 0, 0, 10, 0, 0, 0, 1].repeat(3);
    let gps: [Entry; 2] = [(1, 2, 2, b"N\0"), (2, 5, 3, &latitude)];
    let tiff = tiff_with("MM", &[], &[(0x8825, &gps)]);
    let uuid = jbox("uuid", &[b"JpgTiffExif->JP2", &tiff[..]].concat());
    let inner = jumb(b"json", "gps", &[uuid]);
    let dir = Scratch::new();
    let nested = c2pa(&jumb(b"c2pa", "outer", std::slice::from_ref(&inner)));
    let cause = unsupported_cause(&dir.write("nested.png", &nested));
    assert!(cause.contains("nested document"), "{cause}");
    let top = "\"Composite:GPSLatitude\"";
    check_documents(&[("top", c2pa(&inner), top)], "png");
}
