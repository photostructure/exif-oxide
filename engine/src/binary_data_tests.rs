//! ProcessBinaryData against vendored ExifTool on synthetic tables and data.
//! Each case sends one table and one directory to Perl's own
//! ProcessBinaryData through the function harness
//! (`crate::perl_oracle::harness`) and to the port, and compares what each
//! stored: `$$self{VALUE}`, `$$self{FILE_ORDER}` (which tags, in which
//! order) and `$$self{TAG_EXTRA}` (rational text).
//!
//! The port may answer Unsupported only where Perl prints a warning to
//! stderr, which the port can't reproduce; every other case must match.

use serde_json::{json, Value};

use crate::exiftool;
use crate::perl::{PerlError, Scalar};
use crate::perl_oracle::harness;
use crate::reader::{aitems, hget, hkeys, new_data_pt, DirInfo};
use crate::replay::decode as from_json;

/// A directory for ProcessBinaryData to read, with the reader state it
/// reads it in.
#[derive(Clone, Debug)]
struct Dir {
    data: Vec<u8>,
    start: i64,
    len: Option<i64>,
    byte_order: &'static str,
    /// The `Unknown` option: 0, or 1 for `-u`.
    unknown: i64,
}

fn big_endian(data: &[u8]) -> Dir {
    Dir {
        data: data.to_vec(),
        start: 0,
        len: None,
        byte_order: "MM",
        unknown: 0,
    }
}

fn little_endian(data: &[u8]) -> Dir {
    Dir {
        byte_order: "II",
        ..big_endian(data)
    }
}

/// A tag information hash in the harness's encoding.
fn info(name: &str, keys: &[(&str, Value)]) -> Value {
    let mut pairs = vec![json!(["Name", name])];
    pairs.extend(keys.iter().map(|(k, v)| json!([k, v])));
    json!({ "hash": pairs })
}

/// A tag with a Format.
fn tag(name: &str, format: &str) -> Value {
    info(name, &[("Format", json!(format))])
}

/// A tag table in the harness's encoding, `default_format` being its FORMAT.
fn table(default_format: &str, tags: &[(&str, Value)]) -> Value {
    let mut pairs = vec![
        json!(["GROUPS", {"hash": [["0", "Test"], ["1", "Test"], ["2", "Other"]]}]),
        json!(["TABLE_NAME", "Test::Main"]),
        json!(["FORMAT", default_format]),
    ];
    pairs.extend(tags.iter().map(|(id, info)| json!([id, info])));
    json!({ "hash": pairs })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A value as text: strings with their bytes escaped, hash keys sorted.
fn dump(v: &Scalar) -> String {
    match v {
        Scalar::Undef => "undef".into(),
        Scalar::HashRef(_) => {
            let mut keys = hkeys(v);
            keys.sort();
            let pairs: Vec<String> = keys
                .iter()
                .map(|k| format!("{} => {}", k.escape_ascii(), dump(&hget(v, k))))
                .collect();
            format!("{{{}}}", pairs.join(", "))
        }
        Scalar::ArrayRef(_) => {
            let items: Vec<String> = aitems(v).iter().map(dump).collect();
            format!("[{}]", items.join(", "))
        }
        other => other.to_bytes().escape_ascii().to_string(),
    }
}

/// A reader member after a harness call that starts with a new reader; an
/// empty hash when the call didn't change it.
fn perl_member(response: &Value, name: &str) -> Scalar {
    response["reader_changes"]
        .as_array()
        .expect("reader_changes")
        .iter()
        .find(|c| c["member"] == name)
        .map_or_else(
            || Scalar::new_hash(Default::default()),
            |c| from_json(&c["after"]),
        )
}

fn perl_warnings(response: &Value) -> &[Value] {
    response["warnings"].as_array().expect("warnings")
}

/// What Perl's ProcessBinaryData does with a table and a directory.
fn perl_process(table: &Value, dir: &Dir) -> Value {
    let mut dir_info = vec![
        json!(["DataPt", {"scalar_ref": {"bytes": hex(&dir.data)}}]),
        json!(["DirStart", dir.start]),
    ];
    if let Some(len) = dir.len {
        dir_info.push(json!(["DirLen", len]));
    }
    harness(&json!({
        "id": 1,
        "sub": "Image::ExifTool::ProcessBinaryData",
        "byte_order": dir.byte_order,
        "options": {"Unknown": dir.unknown},
        // ExtractInfo sets BASE before any directory is read
        "members": {"BASE": 0},
        "args": [{"object": "Image::ExifTool"}, {"hash": dir_info}, table],
    }))
}

/// Run both sides and require the same result. Returns the tags found, in
/// order, as `Name = value`; `None` when the port answered Unsupported and
/// Perl warned.
fn check(table: &Value, dir: &Dir) -> Option<Vec<String>> {
    let perl = perl_process(table, dir);
    let mut et = exiftool::new().unwrap();
    exiftool::set_byte_order(&mut et, dir.byte_order.as_bytes());
    exiftool::options_set(&mut et, "Unknown", Scalar::Int(dir.unknown)).unwrap();
    et.set_member(b"BASE", Scalar::Int(0));
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(dir.data.clone())),
        dir_start: Some(dir.start),
        dir_len: dir.len,
        ..DirInfo::default()
    };
    let result = exiftool::process_binary_data(&mut et, &mut dir_info, &from_json(table));
    let warnings = perl_warnings(&perl);
    if let Err(PerlError::Unsupported(why)) = &result {
        assert!(
            !warnings.is_empty(),
            "Unsupported ({why}) where Perl doesn't warn: {table}\n{dir:?}\n{perl}"
        );
        return None;
    }
    assert!(
        warnings.is_empty(),
        "Perl warns {warnings:?} and the port doesn't say so: {table}\n{dir:?}"
    );
    assert_eq!(
        result.unwrap().to_string(),
        dump(&from_json(&perl["result"]))
    );
    for member in ["VALUE", "FILE_ORDER", "TAG_EXTRA"] {
        assert_eq!(
            dump(&et.member_hash(member.as_bytes())),
            dump(&perl_member(&perl, member)),
            "{member} (left the port, right Perl): {table}\n{dir:?}"
        );
    }
    let order = et.member(b"FILE_ORDER");
    let mut names = hkeys(&order);
    names.sort_by_key(|k| hget(&order, k).to_iv());
    let value = et.member(b"VALUE");
    Some(
        names
            .iter()
            .map(|n| format!("{} = {}", n.escape_ascii(), dump(&hget(&value, n))))
            .collect(),
    )
}

/// The tags both sides find, for a case Perl doesn't warn about.
fn found(table: &Value, dir: &Dir) -> Vec<String> {
    check(table, dir).expect("Perl warned")
}

// $nextIndex moves past a pstr32/ustr32 length word and past the data of a
// ProcessBinaryData subdirectory, and an Unknown tag below it is skipped
// even with -u.
#[test]
fn unknown_tags_below_next_index_are_skipped() {
    let unknown = |name: &str| info(name, &[("Unknown", json!(1))]);
    let after_subdirectory = table(
        "int8u",
        &[
            (
                "0",
                info(
                    "Dir",
                    &[(
                        "SubDirectory",
                        json!({"hash": [["TagTable", "Image::ExifTool::Photoshop::Resolution"]]}),
                    )],
                ),
            ),
            ("3", unknown("Skipped")),
            ("4", info("Known", &[])),
        ],
    );
    let mut dir = big_endian(b"\0\x48\0\0\0\x01\0\x02\0\x48\0\0\0\x01\0\x02");
    dir.unknown = 1;
    let tags = found(&after_subdirectory, &dir);
    assert_eq!(tags.last().unwrap(), "Known = 0", "{tags:?}");
    assert_eq!(tags.len(), 5, "{tags:?}");
}

// Decode through Charset.pm's Decompose and Recompose: UTF-16 with and
// without a byte order mark, surrogate pairs, lone surrogates, an odd last
// byte, embedded nulls; a character set that needs no conversion for ASCII;
// one ExifTool doesn't know (a Warning tag, once).
#[test]
fn decode_matches_perl() {
    let perl_decode = |val: &[u8], from: &str, order: &str| {
        harness(&json!({
            "id": 1,
            "sub": "Image::ExifTool::Decode",
            "byte_order": order,
            "args": [{"object": "Image::ExifTool"}, {"bytes": hex(val)}, from],
        }))
    };
    let rust_decode = |val: &[u8], from: &str, order: &str| {
        let mut et = exiftool::new().unwrap();
        exiftool::set_byte_order(&mut et, order.as_bytes());
        let v = exiftool::decode(&mut et, Scalar::from(val), from.as_bytes());
        (v, dump(&et.member_hash(b"VALUE")))
    };
    let values: &[&[u8]] = &[
        b"",
        b"A",
        b"\0A\0b",
        b"A\0b\0",
        b"\0A\0b\0",
        b"\0A\0\0\0b",
        b"\xfe\xff\0A\0\xe9",
        b"\xff\xfeA\0\xe9\0",
        b"\xfe\xff",
        b"\0A\xfe\xff\0b",
        b"\xd8\x3d\xde\x00\0!",
        b"\x3d\xd8\x00\xde!\0",
        b"\xd8\x3d",
        b"\xd8\x3d\xd8\x3d\xde\x00",
        b"\xde\x00\xd8\x3d\0A",
        b"\xdb\xff\xdf\xff",
        b"\xff\xff\xff\xfe\xfd\xd0",
        b"\x20\xac\x07\xff\x08\x00\0\x80\0\x7f",
    ];
    for val in values {
        for order in ["MM", "II"] {
            for from in ["UTF16", "UCS2", "Unicode", "UTF8", "", "Bogus"] {
                let perl = perl_decode(val, from, order);
                assert!(perl_warnings(&perl).is_empty(), "{perl}");
                let (rust, tags) = rust_decode(val, from, order);
                assert_eq!(
                    dump(&rust.unwrap()),
                    dump(&from_json(&perl["result"])),
                    "{val:?} from {from:?} {order}"
                );
                assert_eq!(tags, dump(&perl_member(&perl, "VALUE")), "{val:?} {from:?}");
            }
        }
    }
    let (v, _) = rust_decode(b"\xd8\x3d\xde\x00\0!", "UTF16", "MM");
    assert_eq!(v.unwrap().to_bytes().as_ref(), "\u{1f600}!".as_bytes());
    // Latin and Mac Roman text, with every byte Charset/Latin.pm and
    // MacRoman.pm translate and those they don't
    let every_byte: Vec<u8> = (1..=255).collect();
    for charset in ["Latin", "MacRoman"] {
        for val in [b"plain", &every_byte[..], b"caf\xe9\0\xe9"] {
            let perl = perl_decode(val, charset, "MM");
            assert!(perl_warnings(&perl).is_empty(), "{perl}");
            assert_eq!(
                dump(&rust_decode(val, charset, "MM").0.unwrap()),
                dump(&from_json(&perl["result"])),
                "{val:?} from {charset}"
            );
        }
    }
    // the translation table isn't in the slice
    assert!(matches!(
        rust_decode(b"caf\xe9", "Greek", "MM").0,
        Err(PerlError::Unsupported(_))
    ));
}

// var_FORMAT[COUNT]: the next index points right after the value, whatever
// its size.
#[test]
fn var_format_with_a_count_matches_perl() {
    let counted = |format: &str| {
        table(
            "int8u",
            &[
                ("0", info("Count", &[])),
                ("1", tag("Var", format)),
                ("2", info("After", &[])),
                ("3", tag("After16", "int16u")),
                ("-1", info("Last", &[])),
            ],
        )
    };
    let data = b"\x02\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c";
    assert_eq!(
        found(&counted("var_int16u[$val{0}]"), &big_endian(data)),
        // the index -1 counts from the end only while $varSize leaves the
        // offset negative: here it is 3 - 1 = 2
        [
            "Count = 2",
            "Var = 258 772",
            "After = 5",
            "After16 = 1543",
            "Last = 2"
        ]
    );
    assert_eq!(
        found(&counted("var_int16u[$val{0}]"), &little_endian(data)),
        [
            "Count = 2",
            "Var = 513 1027",
            "After = 5",
            "After16 = 1798",
            "Last = 2"
        ]
    );
    // a zero count finds an empty value and still moves the next index
    assert_eq!(
        found(&counted("var_int8u[$val{0}-2]"), &big_endian(data)),
        [
            "Count = 2",
            "Var = ",
            "After = 1",
            "After16 = 515",
            "Last = 11"
        ]
    );
    // a negative count skips the tag and leaves the offsets alone
    assert_eq!(
        found(&counted("var_int8u[$val{0}-3]"), &big_endian(data)),
        ["Count = 2", "After = 2", "After16 = 772", "Last = 12"]
    );
    for format in [
        "var_int8u[3]",
        "var_int8u[$val{0}]",
        "var_int8u[$size]",
        "var_int8u[$size - 4]",
        "var_int8u[$varSize + 2]",
        "var_int16s[2]",
        "var_int32u[2]",
        "var_rational64u[1]",
        "var_float[2]",
        "var_string[4]",
        "var_string[$val{0}]",
        "var_undef[5]",
        "var_unicode[2]",
        "var_utf8[3]",
        "var_ue7[2]",
        "var_pstring[2]",
        "var_ustr32[2]",
        "var_nonesuch[2]",
        // no such value: the count is undef and Perl warns
        "var_int8u[$val{7}]",
    ] {
        for len in 0..=data.len() {
            check(&counted(format), &big_endian(&data[..len]));
            check(&counted(format), &little_endian(&data[..len]));
        }
    }
    // a count that is a list of numbers: Perl warns and uses the first
    let list = table(
        "int8u",
        &[
            ("0", tag("Count", "int8u[2]")),
            ("2", tag("Var", "var_int8u[$val{0}]")),
        ],
    );
    assert_eq!(check(&list, &big_endian(data)), None);
    // a fractional count, which Perl adds to $varSize, stays Unsupported
    let half = from_json(&counted("var_int8u[$val{0}/4]"));
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(data.to_vec())),
        ..DirInfo::default()
    };
    assert!(matches!(
        exiftool::process_binary_data(&mut exiftool::new().unwrap(), &mut dir_info, &half),
        Err(PerlError::Unsupported(_))
    ));
}

/// A table with a variable-length string between two bytes, then a word.
fn around(format: &str) -> Value {
    table(
        "int8u",
        &[
            ("0", info("Before", &[])),
            ("1", tag("Var", format)),
            ("2", info("After", &[])),
            ("3", tag("After16", "int16u")),
        ],
    )
}

// The variable-length strings, each on data that holds one whole value.
// Each expected list is also what Perl found (`found` compares them).
#[test]
fn var_strings_match_perl() {
    // a null-terminated string, and the same rule for a format ReadValue
    // doesn't know and for `undef`, which keeps its null
    let data = b"\x09abc\0\x01\x02\x03";
    for format in ["var_string", "var_nonesuch", "var_int8u"] {
        assert_eq!(
            found(&around(format), &big_endian(data)),
            ["Before = 9", "Var = abc", "After = 1", "After16 = 515"]
        );
    }
    assert_eq!(
        found(&around("var_undef"), &big_endian(data)),
        ["Before = 9", "Var = abc\\x00", "After = 1", "After16 = 515"]
    );
    // UTF-16 with a two-byte terminator found at an even offset. The base
    // size of a ustring is 2 bytes, so index 3 is the byte after it.
    assert_eq!(
        found(
            &around("var_ustring"),
            &big_endian(b"\x09\0a\x01\0\0\0\x01\x02\x03")
        ),
        [
            "Before = 9",
            "Var = a\\xc4\\x80",
            "After = 0",
            "After16 = 258"
        ]
    );
    assert_eq!(
        found(
            &around("var_ustring"),
            &little_endian(b"\x09a\0\0\x01\0\0\x01\x02\x03")
        ),
        [
            "Before = 9",
            "Var = a\\xc4\\x80",
            "After = 0",
            "After16 = 513"
        ]
    );
    // a length byte; $varSize doesn't count it
    assert_eq!(
        found(
            &around("var_pstring"),
            &big_endian(b"\x09\x03abc\x01\x02\x03")
        ),
        ["Before = 9", "Var = abc", "After = 1", "After16 = 515"]
    );
    // a 32-bit length word, which $varSize doesn't count either
    let pstr32 = table(
        "int8u",
        &[
            ("0", tag("Var", "var_pstr32")),
            ("4", info("After", &[])),
            ("5", tag("Var2", "var_ustr32")),
            ("9", tag("After16", "int16u")),
        ],
    );
    assert_eq!(
        found(
            &pstr32,
            &big_endian(b"\0\0\0\x03abc\x07\0\0\0\x02\0a\0b\x01\x02")
        ),
        ["Var = abc", "After = 7", "Var2 = ab", "After16 = 258"]
    );
    assert_eq!(
        found(
            &pstr32,
            &little_endian(b"\x03\0\0\0abc\x07\x02\0\0\0a\0b\0\x01\x02")
        ),
        ["Var = abc", "After = 7", "Var2 = ab", "After16 = 513"]
    );
    // a 16-bit size, kept in the value
    assert_eq!(
        found(
            &around("var_int16u"),
            &big_endian(b"\x09\0\x03a\0b\x01\x02\x03")
        ),
        [
            "Before = 9",
            "Var = \\x00\\x03a\\x00b",
            "After = 98",
            "After16 = 258"
        ]
    );
    // BPG's variable-length integer
    assert_eq!(
        found(&around("var_ue7"), &big_endian(b"\x09\x81\x02\x01\x02\x03")),
        ["Before = 9", "Var = 130", "After = 1", "After16 = 515"]
    );
}

// Data that ends inside the value, or without its terminator.
#[test]
fn truncated_var_strings_match_perl() {
    // no terminator: the string takes the rest, and nothing follows it
    assert_eq!(
        found(&around("var_string"), &big_endian(b"\x09abc")),
        ["Before = 9", "Var = abc"]
    );
    // a terminator after the end of the directory doesn't count
    let mut dir = big_endian(b"\x09abc\0\x01");
    dir.len = Some(3);
    assert_eq!(
        found(&around("var_string"), &dir),
        ["Before = 9", "Var = ab"]
    );
    // a pstring longer than the data
    assert_eq!(
        found(&around("var_pstring"), &big_endian(b"\x09\x05ab")),
        ["Before = 9", "Var = ab"]
    );
    // less than a length word: the scan of the table stops
    let stops = table(
        "int8u",
        &[("0", tag("Var", "var_pstr32")), ("1", info("After", &[]))],
    );
    assert_eq!(found(&stops, &big_endian(b"\0\0\x01")), [""; 0]);
    let stops = table(
        "int8u",
        &[("0", tag("Var", "var_int16u")), ("-1", info("After", &[]))],
    );
    assert_eq!(found(&stops, &big_endian(b"\x01")), [""; 0]);
    // an invalid ue7 stops the scan too
    for bad in [
        &b"\x80\x01\x02"[..],
        b"\x81\x82",
        b"\x81\x81\x81\x81\x10\x01",
    ] {
        let stops = table(
            "int8u",
            &[("0", tag("Var", "var_ue7")), ("1", info("After", &[]))],
        );
        assert_eq!(found(&stops, &big_endian(bad)), [""; 0]);
    }
    // the largest ue7: Get_ue7 checks bits 4-6 of a fifth byte, so a number
    // of more than 32 bits can pass
    let largest = table("int8u", &[("0", tag("Var", "var_ue7"))]);
    assert_eq!(
        found(&largest, &big_endian(b"\xff\xff\xff\xff\x0f")),
        ["Var = 34359738255"]
    );
}

/// xorshift64: the same cases on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

// Every variable-length string format on 2,000 generated directories:
// short data full of nulls, small lengths, surrogates and ue7 continuation
// bytes; directories that start and end inside the data; both byte orders;
// three default formats; -u; and tags before, between, after and (with
// negative indices) at the end of the variable ones.
#[test]
fn generated_var_strings_match_perl() {
    const FORMATS: [&str; 10] = [
        "var_string",
        "var_ustring",
        "var_pstring",
        "var_pstr32",
        "var_ustr32",
        "var_int16u",
        "var_ue7",
        "var_undef",
        "var_int8u",
        "var_string[$val{0}]",
    ];
    const BYTES: [u8; 16] = [
        0, 0, 0, 0, 0, 1, 2, 3, 4, b'A', 0x7f, 0x80, 0x81, 0xd8, 0xdc, 0xff,
    ];
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut compared = 0;
    let mut most_tags = 0;
    for _ in 0..2000 {
        let (first, second) = (random.pick(&FORMATS), random.pick(&FORMATS));
        let gap = 1 + random.below(5);
        let unknown = |name: &str| info(name, &[("Unknown", json!(1))]);
        let tags = [
            ("0".to_string(), info("Before", &[])),
            ("1".to_string(), tag("First", first)),
            ("2".to_string(), unknown("Unknown2")),
            (format!("{}", 1 + gap), info("Between", &[])),
            (format!("{}", 2 + gap), tag("Second", second)),
            (format!("{}", 3 + gap), unknown("Unknown3")),
            (format!("{}", 4 + gap), tag("After", "int16u")),
            (format!("{}", 5 + gap), tag("Rest", "string")),
            ("-3".to_string(), info("Third", &[])),
            ("-1".to_string(), info("Last", &[])),
        ];
        let mut ids: Vec<(&str, Value)> = Vec::new();
        for (id, info) in &tags {
            if !ids.iter().any(|(seen, _)| seen == id) {
                ids.push((id, info.clone()));
            }
        }
        let table = table(random.pick(&["int8u", "int8u", "int16u", "int32u"]), &ids);
        let data: Vec<u8> = (0..random.below(33)).map(|_| random.pick(&BYTES)).collect();
        let start = random.below(3).min(data.len() as u64) as i64;
        let dir = Dir {
            len: (random.below(3) == 0).then(|| random.below(data.len() as u64 + 3) as i64),
            data,
            start,
            byte_order: random.pick(&["MM", "II"]),
            unknown: random.below(2) as i64,
        };
        if let Some(tags) = check(&table, &dir) {
            compared += 1;
            most_tags = most_tags.max(tags.len());
        }
    }
    // (Perl warns, and the port is Unsupported, only for a count from a
    // tag that wasn't found)
    assert!(compared > 1950, "{compared}");
    assert!(most_tags >= 8, "{most_tags}");
}

// A ustring with no terminator in 300,000 bytes, and with one at the end
// (Perl's pattern, `\G(..)*?\0\0`, repeats once per character).
#[test]
fn long_ustring_matches_perl() {
    let mut data = b"\x09".to_vec();
    data.extend(b"\0a".repeat(150_000));
    let tags = found(&around("var_ustring"), &big_endian(&data));
    assert_eq!(tags[1].len(), "Var = ".len() + 150_000);
    // $varSize leaves room for a 2-byte terminator that isn't there, so the
    // next index lands on the last byte
    assert_eq!(tags[2..], ["After = 97"]);
    data.extend(b"\0\0\x01\x02\x03");
    let tags = found(&around("var_ustring"), &big_endian(&data));
    assert_eq!(tags[2..], ["After = 0", "After16 = 258"]);
}

// What follows the value's bytes in ProcessBinaryData: a Hook that changes
// $varSize, a Mask (not applied to a variable-length string), and
// SubDirectory, for which the value is read again with ReadValue and Format
// gives the directory length.
#[test]
fn var_formats_with_other_tag_keys_match_perl() {
    let with = |format: &str, keys: &[(&str, Value)]| {
        let mut all = vec![("Format", json!(format))];
        all.extend_from_slice(keys);
        table(
            "int8u",
            &[
                ("0", info("Before", &[])),
                ("1", info("Var", &all)),
                ("2", info("After", &[])),
                ("3", tag("After16", "int16u")),
            ],
        )
    };
    let data = b"\x0912\0\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x0f\x10\x11\x12";
    assert_eq!(
        found(
            &with("var_string", &[("Hook", json!("$varSize += 4"))]),
            &big_endian(data)
        ),
        ["Before = 9", "Var = 12", "After = 5", "After16 = 1543"]
    );
    assert_eq!(
        found(
            &with("var_string", &[("Mask", json!(8)), ("BitShift", json!(0))]),
            &big_endian(data)
        ),
        ["Before = 9", "Var = 12", "After = 1", "After16 = 515"]
    );
    assert_eq!(
        found(
            &with(
                "var_int8u[1]",
                &[("Mask", json!(0x30)), ("BitShift", json!(4))]
            ),
            &big_endian(data)
        ),
        ["Before = 9", "Var = 3", "After = 50", "After16 = 1"]
    );
    let resolution = json!({"hash": [["TagTable", "Image::ExifTool::Photoshop::Resolution"]]});
    for format in [
        "var_string",
        "var_undef",
        "var_int16u",
        "var_ue7",
        "var_int8u[9]",
        "var_undef[17]",
        // ReadValue warns that it doesn't know these
        "var_ustr32",
        "var_pstring",
    ] {
        for data in [
            &data[..],
            b"\x09\0\x0a\0\x48\0\0\0\x01\0\x48\0\0\0\x02\x05\x06",
        ] {
            let table = with(format, &[("SubDirectory", resolution.clone())]);
            check(&table, &big_endian(data));
            check(&table, &little_endian(data));
        }
    }
}
