//! ProcessOnePlus against vendored ExifTool. ExifTool has no sample with this
//! trailer: these are made after the Perl sub, and read by both.

use crate::icc_profile_tests::{check_commands, check_session, jpeg_with, Scratch};
use crate::jpeg_tests::unsupported_cause;
use crate::quicktime_tests::{literal, photostructure};
use crate::request_tests::{command, vendored};
use crate::sony_tests::{check_files, jpeg_from};

const CANON: &str = "\"EXIF:Make\": \"Canon\"";
const DEVICE: &str = "\"Trailer:Device\": \"0x0102030405 Phone X\"";
const INFO: &str = "\"Trailer:JSONInfo\": \"[{\\\"name\\\":\\\"watermark.device\\\"";
const ERROR: &str = "\"ExifTool:Warning\": \"Error parsing OnePlus JSON information\"";

const VALUE: &[u8] = b"\x01\x02\x03\x04\x05Phone X\0";
/// PhotoMechanic and AFCP trailers, as in vivo_tests.rs, and a Vivo trailer.
const EDITS: &[u8] = b"\x1c\x02\xde\0\x04\0\0\0\x03\0\0\0\x09cbipcbbl";
const AFCP: &[u8] = b"AXS!\0\x01\0\0\0\0\0\0AXS!\0\0\0\x01\0\0\0\0";
const VIVO: &[u8] = b"vivo{\"a\":1}\0\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1";
const COLOR: &str = "\"PhotoMechanic:ColorClass\"";

/// `data`, then this JSON and the footer that says how long the JSON is, wrong
/// by `wrong`.
fn with_json(data: &[u8], json: &[u8], wrong: i64) -> Vec<u8> {
    let len = (json.len() as i64 + 8 + wrong) as u32;
    [data, json, b"jxrs", &len.to_le_bytes()].concat()
}

/// A JSON object for a record of this name, `offset` bytes before the JSON.
fn entry(name: &str, offset: usize, length: usize) -> String {
    format!("{{\"name\":\"{name}\",\"length\":{length},\"offset\":{offset},\"version\":1}}")
}

/// A trailer of these records.
fn one_plus(records: &[(&str, &[u8])]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut offset: usize = records.iter().map(|(_, value)| value.len()).sum();
    let mut entries = Vec::new();
    for (name, value) in records {
        entries.push(entry(name, offset, value.len()));
        offset -= value.len();
        data.extend(*value);
    }
    with_json(&data, format!("[{}]", entries.join(",")).as_bytes(), 0)
}

/// A trailer of [`VALUE`] and this JSON.
fn json(text: &str) -> Vec<u8> {
    jpeg(&[&with_json(VALUE, text.as_bytes(), 0)])
}

/// A JPEG with this after its end.
fn jpeg(after: &[&[u8]]) -> Vec<u8> {
    [jpeg_with(&[]), after.concat()].concat()
}

// Each tag of the table, one that it lacks, and one that only -u shows, in
// both orders, repeated and empty.
#[test]
fn records_match_perl() {
    let device: (&str, &[u8]) = ("watermark.device", VALUE);
    let space: (&str, &[u8]) = ("private.emptyspace", b"\0\0\0\x50");
    let other: (&str, &[u8]) = ("some.other", b"data");
    let named: (&str, &[u8]) = ("JSONInfo", b"not JSON");
    let value = |value: &'static [u8]| jpeg(&[&one_plus(&[("watermark.device", value)])]);
    let cases = [
        ("device", jpeg(&[&one_plus(&[device])]), DEVICE),
        ("info", jpeg(&[&one_plus(&[device])]), INFO),
        ("all", jpeg(&[&one_plus(&[device, space, other])]), DEVICE),
        (
            "reversed",
            jpeg(&[&one_plus(&[other, space, device])]),
            DEVICE,
        ),
        (
            "two",
            jpeg(&[&one_plus(&[device, ("watermark.device", b"abcdeOther")])]),
            "Other\"",
        ),
        (
            "named JSONInfo",
            jpeg(&[&one_plus(&[named, device])]),
            "Trailer:JSONInfo",
        ),
        ("none", jpeg(&[&one_plus(&[])]), CANON),
        // (a length of 10 is a newline, see places_match_perl)
        ("none after a byte", jpeg(&[b"x", &one_plus(&[])]), CANON),
        (
            "none and a space",
            jpeg(&[&with_json(b"x", b"[ ]", 0)]),
            "\"Trailer:JSONInfo\": \"[ ]\"",
        ),
        (
            "short",
            value(b"\x01\x02"),
            "\"Trailer:Device\": \"0x0102 \"",
        ),
        ("five", value(b"\x01\x02\x03\x04\x05"), "\"0x0102030405 \""),
        ("no NUL", value(b"12345name"), "\"0x3132333435 name\""),
        ("empty", value(b""), CANON),
        ("bytes", value(b"12345\xe9\xff\0"), "Trailer:Device"),
        (
            "space",
            jpeg(&[&one_plus(&[("private.emptyspace", b"12345")])]),
            "Trailer:JSONInfo",
        ),
    ];
    check_files(&cases);
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (n, (_, data, _)) in cases.iter().enumerate() {
        commands.push(photostructure(&dir.write(&format!("{n}.jpg"), data)));
    }
    check_commands(&commands);
}

// Offsets and lengths of zero, past the start of the file and past its end,
// negative, missing, or written in other ways.
#[test]
fn places_of_records_match_perl() {
    let n = VALUE.len();
    let at = |offset: &str, length: &str| {
        json(&format!(
            "[{{\"name\":\"watermark.device\",\"length\":{length},\"offset\":{offset}}}]"
        ))
    };
    let (size, len) = (n.to_string(), VALUE.len().to_string());
    let info = "Trailer:JSONInfo";
    let file = json("").len();
    check_files(&[
        ("right", at(&size, &len), DEVICE),
        ("strings", at("\"13\"", "\"13\""), DEVICE),
        ("floats", at("13.0", "1.3e1"), DEVICE),
        ("spaces", at("\" 13\"", "\"13 \""), DEVICE),
        ("zero offset", at("0", &len), info),
        ("zero length", at(&size, "0"), info),
        ("zero length text", at(&size, "\"0.0\""), "\"0x \""),
        ("negative offset", at("-5", "4"), "Trailer:Device"),
        ("negative length", at(&size, "-13"), info),
        ("into the JSON", at(&size, "20"), "Phone X\""),
        ("past the end", at(&size, "1000"), info),
        ("huge length", at(&size, "4294967295"), info),
        ("before the image's end", at("500", "20"), "Trailer:Device"),
        ("start of the file", at(&(file - 8).to_string(), "20"), info),
        ("before the file", at(&file.to_string(), "20"), info),
        ("far before the file", at("4294967295", "20"), info),
        ("no fields", json("[{\"a\":1},{}]"), info),
        ("no name", json("[{\"offset\":13,\"length\":13}]"), info),
        (
            "empty name",
            json("[{\"name\":\"\",\"offset\":13,\"length\":13}]"),
            info,
        ),
        (
            "a second offset",
            json("[{\"name\":\"watermark.device\",\"offset\":1,\"length\":13,\"offset\":13}]"),
            DEVICE,
        ),
        (
            "other objects",
            json("[{\"name\":{\"a\":[]},\"offset\":13,\"length\":13,\"c\":[1,[2]]}]"),
            info,
        ),
    ]);
}

// JSON that isn't an array, is cut, or has NULs after it; and footers with
// another length.
#[test]
fn json_matches_perl() {
    let entry = entry("watermark.device", VALUE.len(), VALUE.len());
    let text = |text: &str| json(&text.replace('E', &entry));
    let wrong = |wrong: i64| {
        let list = format!("[{entry}]");
        jpeg(&[&with_json(VALUE, list.as_bytes(), wrong)])
    };
    let info = "Trailer:JSONInfo";
    check_files(&[
        ("white space", text(" \n[ E\t, E ] "), DEVICE),
        ("NULs after it", text("[E]\0\0\0"), DEVICE),
        ("NULs and a newline", text("[E]\0\0\n"), DEVICE),
        ("NULs inside", text("[E]\0\0x"), DEVICE),
        ("text after it", text("[E] more ["), DEVICE),
        ("array cut", text("[E"), DEVICE),
        ("array cut after a comma", text("[E,"), DEVICE),
        ("array cut after a space", text("[E "), DEVICE),
        ("object cut", text("[E,{\"a\""), ERROR),
        ("number cut", text("[E,{\"a\":1"), ERROR),
        ("string cut", text("[E,{\"a"), ERROR),
        ("object cut after a value", text("[E,{\"a\":\"b\""), ERROR),
        ("no comma", text("[E E]"), ERROR),
        ("no colon", text("[{\"a\" 1}]"), ERROR),
        ("comma last", text("[E,]"), DEVICE),
        ("an object", text("E"), ERROR),
        ("a number", text("12 "), ERROR),
        ("a string", text("\"text\""), ERROR),
        ("spaces", text("   "), ERROR),
        ("NULs", text("\0\0\0"), ERROR),
        ("one byte", text("["), info),
        ("byte order mark", text("\u{feff}[E]"), ERROR),
        (
            "base64",
            text("[{\"name\":\"base64:YWJj\",\"a\\\"\\n\":true}]"),
            info,
        ),
        ("no JSON", jpeg(&[&with_json(VALUE, b"", 0)]), CANON),
        ("one shorter", wrong(-1), ERROR),
        ("one longer", wrong(1), ERROR),
        // (it has to be shorter than what follows the image)
        ("as long as all", wrong(VALUE.len() as i64), CANON),
        ("as long as all but a byte", wrong(12), ERROR),
        ("too long", wrong(VALUE.len() as i64 + 1), CANON),
        ("length of 0", wrong(-8 - entry.len() as i64 - 2), CANON),
        ("24 bits", wrong(0xff_0000), CANON),
        ("32 bits", wrong(0xff00_0000), CANON),
    ]);
}

// Text that Perl warns about on stderr, or dies for, and characters that need
// the character set of an earlier JSON file.
#[test]
fn other_json_is_unsupported() {
    let dir = Scratch::new();
    for (text, cause) in [
        ("[1]", "OnePlus offset: not in a JSON object"),
        ("[[1]]", "OnePlus offset: not in a JSON object"),
        ("[{\"offset\":\"x\"}]", "OnePlus offset: not a number"),
        ("[{\"offset\":true}]", "OnePlus offset: not a number"),
        ("[{\"offset\":null}]", "OnePlus offset: not a number"),
        ("[{\"offset\":[1]}]", "OnePlus offset: the address"),
        ("[{\"offset\":1.5}]", "OnePlus offset: not a position"),
        ("[{\"offset\":1e30}]", "OnePlus offset: not a position"),
        (
            "[{\"offset\":13,\"name\":\"a\",\"length\":\"13x\"}]",
            "OnePlus length: not a number",
        ),
        (
            "[{\"offset\":13,\"name\":\"NOTES\",\"length\":13}]",
            "tag ID conflicts",
        ),
        (
            "[{\"offset\":13,\"name\":\"a\",\"length\":4503599627370496}]",
            "OnePlus length: more than Perl may have memory for",
        ),
        ("[{\"name\":\"\\u00e9\"}]", "a \\u escape in JSON"),
    ] {
        let found = unsupported_cause(&dir.write("a.jpg", &json(text)));
        assert!(found.starts_with(cause), "{text}: {found}");
    }
}

// Where the trailer is, and signatures that aren't right.
#[test]
fn places_match_perl() {
    let trailer = one_plus(&[("watermark.device", VALUE)]);
    let edit = |from_end: usize, byte: u8| {
        let mut bad = trailer.clone();
        let at = bad.len() - from_end;
        bad[at] = byte;
        jpeg(&[&bad])
    };
    // (a length with a newline in it is refused, though IdentifyTrailer
    //  takes it)
    let newline = |len: usize| {
        let text = format!("[{}]", entry("watermark.device", VALUE.len(), VALUE.len()));
        let pad = " ".repeat(len - 8 - text.len());
        jpeg(&[&with_json(VALUE, (text + &pad).as_bytes(), 0)])
    };
    check_files(&[
        ("zeros before", jpeg(&[&[0; 100], &trailer]), DEVICE),
        ("text before", jpeg(&[b"some text", &trailer]), DEVICE),
        ("newline after", jpeg(&[&trailer, b"\n"]), CANON),
        ("zero after", jpeg(&[&trailer, b"\0"]), CANON),
        ("signature", edit(8, b'J'), CANON),
        ("no NUL last", edit(1, 1), CANON),
        ("cut", jpeg(&[&trailer[..trailer.len() - 1]]), CANON),
        ("only a footer", jpeg(&[b"jxrs\x08\0\0\0"]), CANON),
        ("265 bytes", newline(265), DEVICE),
        ("266 bytes", newline(266), CANON),
        ("2560 bytes", newline(2560), CANON),
        ("2561 bytes", newline(2561), CANON),
        ("2816 bytes", newline(2816), DEVICE),
    ]);
}

// With other trailers, in both orders, and one whose records overlap others.
#[test]
fn several_trailers_match_perl() {
    let trailer = one_plus(&[("watermark.device", VALUE)]);
    let second = one_plus(&[("watermark.device", b"abcdeOther")]);
    let vivo = "\"{\\\"a\\\":1}\"";
    // (its largest offset is where the record before it starts)
    let far = with_json(
        VALUE,
        format!(
            "[{},{}]",
            entry("a", VALUE.len() + EDITS.len(), 4),
            entry("watermark.device", VALUE.len(), VALUE.len())
        )
        .as_bytes(),
        0,
    );
    let all = [EDITS, VIVO, AFCP, &trailer, EDITS].map(<[u8]>::to_vec);
    let all: Vec<&[u8]> = all.iter().map(|t| &t[..]).collect();
    check_files(&[
        ("PhotoMechanic, OnePlus", jpeg(&[EDITS, &trailer]), COLOR),
        ("PhotoMechanic, OnePlus 2", jpeg(&[EDITS, &trailer]), DEVICE),
        ("OnePlus, PhotoMechanic", jpeg(&[&trailer, EDITS]), COLOR),
        ("OnePlus, PhotoMechanic 2", jpeg(&[&trailer, EDITS]), DEVICE),
        ("Vivo, OnePlus", jpeg(&[VIVO, &trailer]), vivo),
        ("Vivo, OnePlus 2", jpeg(&[VIVO, &trailer]), DEVICE),
        ("OnePlus, Vivo 2", jpeg(&[&trailer, VIVO]), DEVICE),
        ("AFCP, OnePlus", jpeg(&[AFCP, &trailer]), "AFCP offsets"),
        ("OnePlus, AFCP", jpeg(&[&trailer, AFCP]), DEVICE),
        ("two", jpeg(&[&second, &trailer]), "0x6162636465 Other"),
        ("all", jpeg(&all), DEVICE),
        ("overlap", jpeg(&[b"junk", EDITS, &far]), DEVICE),
        ("without a length", jpeg(&[EDITS, b"jxrs\0\0\0\0"]), CANON),
        (
            "without a list",
            jpeg(&[EDITS, &with_json(b"x", b"{ }", 0)]),
            ERROR,
        ),
    ]);
}

// Trailers after TIFF and CRW data, where ProcessOnePlus has no TrailerStart,
// or isn't told to scan. JPEG files with both commands, in both orders.
#[test]
fn other_files_match_perl() {
    let trailer = one_plus(&[("watermark.device", VALUE)]);
    let tiff = &jpeg_from("Acme", "A1", &[], |_| Vec::new())[12..];
    let sample = |name| std::fs::read(vendored(name)).expect("a sample");
    let dir = Scratch::new();
    let mut commands = Vec::new();
    for (name, data) in [
        ("a.tif", tiff),
        ("b.crw", &sample("CanonRaw.crw")),
        ("c.jpg", &sample("Nikon.jpg")),
        ("d.jpg", &sample("AFCP.jpg")),
    ] {
        let file = dir.write(name, &[data, &trailer].concat());
        let out = check_session(std::slice::from_ref(&file), "-all");
        assert_eq!(out.contains(DEVICE), name.ends_with("jpg"), "{out}");
        commands.extend([literal(&file), photostructure(&file)]);
    }
    check_commands(&commands);
    commands.reverse();
    check_commands(&commands);
}

// The options that ask for the bytes themselves.
#[test]
fn options_match_perl() {
    let dir = Scratch::new();
    let trailer = one_plus(&[
        ("private.emptyspace", b"\0\0\0\x50"),
        ("watermark.device", VALUE),
        ("private.emptyspace", b"12345"),
    ]);
    let file = dir.write("a.jpg", &jpeg(&[&trailer, VIVO]));
    let file = file.to_str().expect("path");
    let out = check_commands(&[command("-j -a -G1 -all FILE", file)]);
    assert!(out.contains("\"Vivo:JSONInfo\"") && out.contains("\"OnePlus:JSONInfo\""));
    for args in [
        "-j -G1 -all FILE",
        "-j -n -Trailer:all FILE",
        "-b -JSONInfo FILE",
        "-j -struct -G -fast -all FILE",
    ] {
        check_commands(&[command(args, file)]);
    }
}
