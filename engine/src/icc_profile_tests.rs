//! ICC_Profile.pm ports and ProcessJPEG's APP2 ICC_Profile chunks against
//! vendored ExifTool: single subs through the function harness
//! (`crate::perl_oracle::harness`), and whole reads through the `exiftool`
//! script, several files in one session.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

use crate::exiftool;
use crate::icc_profile;
use crate::perl::{PerlError, Scalar};
use crate::perl_oracle::{from_json, harness, same_value};
use crate::reader::{hget, hkeys, new_data_pt, DirInfo, ExifTool};
use crate::segment_ports_tests::{both, hex, perl_tags, perl_text, rust_tags};

/// A type signature, four reserved bytes, and `data`.
pub(crate) fn typed(type_: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [type_, &[0u8; 4][..], data].concat()
}

/// Big-endian 32-bit words.
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// A multiLocalizedUnicodeType value: 12-byte records (language and country,
/// length, offset), then the strings.
pub(crate) fn mluc(records: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut table = words(&[records.len() as u32, 12]);
    let mut strings = Vec::new();
    for (lang, text) in records {
        let offset = 16 + 12 * records.len() + strings.len();
        table.extend_from_slice(*lang);
        table.extend(words(&[text.len() as u32, offset as u32]));
        strings.extend_from_slice(text);
    }
    typed(b"mluc", &[table, strings].concat())
}

/// A dictType value whose records are 16 bytes: name offset and length,
/// value offset and length.
fn dict(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut table = words(&[entries.len() as u32, 16]);
    let mut strings = Vec::new();
    let mut place = |bytes: &[u8]| {
        let offset = 16 + 16 * entries.len() + strings.len();
        strings.extend_from_slice(bytes);
        words(&[offset as u32, bytes.len() as u32])
    };
    for (name, value) in entries {
        let (n, v) = (place(name), place(value));
        table.extend(n);
        table.extend(v);
    }
    typed(b"dict", &[table, strings].concat())
}

/// A profile whose table holds `tags` in order: the header of
/// t/images/ExifTool.jpg's profile (with this profile's length), the tag
/// table, and the tags' data.
pub(crate) fn profile(tags: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let jpeg = std::fs::read(repo().join("third-party/exiftool/t/images/ExifTool.jpg"))
        .expect("ExifTool.jpg");
    let sig = b"ICC_PROFILE\0";
    let at = jpeg
        .windows(sig.len())
        .position(|w| w == sig)
        .expect("ExifTool.jpg has an ICC profile")
        + 14;
    let mut out = jpeg[at..at + 128].to_vec();
    out.extend(words(&[tags.len() as u32]));
    let mut offset = 132 + 12 * tags.len();
    for (id, data) in tags {
        out.extend_from_slice(*id);
        out.extend(words(&[offset as u32, data.len() as u32]));
        offset += data.len();
    }
    for (_, data) in tags {
        out.extend_from_slice(data);
    }
    let len = out.len() as u32;
    out[..4].copy_from_slice(&len.to_be_bytes());
    out
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

// FormatICCTag on each type it formats, on sizes that end a value early, and
// on types and sizes it leaves alone (undef). A size that isn't a whole
// number of values makes ReadValue read one more value, past the end of the
// tag ("uf32 past the tag"); past the end of the data Perl warns on stderr,
// so the port is Unsupported there.
#[test]
fn format_icc_tag_matches_perl() {
    let mut et = exiftool::new().unwrap();
    exiftool::set_byte_order(&mut et, b"MM");
    let w = |v: &[u32]| words(v);
    let cases: Vec<(&str, Vec<u8>, usize)> = vec![
        (
            "clro",
            typed(b"clro", &[&w(&[3])[..], &[2, 0, 0xff]].concat()),
            0,
        ),
        ("clro of none", typed(b"clro", &w(&[0])), 0),
        (
            "clro too short",
            typed(b"clro", &[&w(&[9])[..], &[2, 0, 1]].concat()),
            0,
        ),
        ("data text", typed(b"data", b"\0\0\0\0text\0x"), 0),
        ("data binary", typed(b"data", b"\0\0\0\x01text"), 0),
        (
            "dtim",
            typed(b"dtim", b"\x07\xcf\0\x06\0\x03\0\x01\0\x02\0\x0a"),
            0,
        ),
        (
            "dtim too short",
            typed(b"dtim", b"\x07\xcf\0\x06\0\x03\0\x01\0\x02"),
            0,
        ),
        (
            "sf32",
            typed(b"sf32", &w(&[0x10000, 0xffff_8000, 0x0000_f6d6])),
            0,
        ),
        ("sf32 empty", typed(b"sf32", b""), 0),
        ("sig", typed(b"sig ", b"CRT more"), 0),
        ("sig too short", typed(b"sig ", b"CRT"), 0),
        ("text", typed(b"text", b"copy\0right"), 0),
        ("text empty", typed(b"text", b""), 0),
        (
            "desc",
            typed(b"desc", &[&w(&[6])[..], b"ab\0cd\0tail"].concat()),
            0,
        ),
        (
            "desc too short",
            typed(b"desc", &[&w(&[60])[..], b"abcd"].concat()),
            0,
        ),
        ("uf32", typed(b"uf32", &w(&[0xffff_ffff, 0x8000])), 0),
        (
            "uf32 past the tag",
            typed(b"uf32", &w(&[0x10000, 0x20000, 0x30000])),
            6,
        ),
        ("uf32 past the data", typed(b"uf32", &[0, 1, 0, 0, 0]), 0),
        ("uf32 one byte", typed(b"uf32", &[0]), 0),
        ("ui32", typed(b"ui32", &w(&[0, 0xffff_ffff])), 0),
        ("ui32 and a byte", typed(b"ui32", &[0, 0, 0, 1, 9]), 0),
        ("ui32 of a byte", typed(b"ui32", &[1]), 0),
        ("ui32 past the tag", typed(b"ui32", &w(&[1, 2, 3])), 6),
        (
            "ui64",
            typed(b"ui64", &w(&[1, 2, 0xffff_ffff, 0xffff_ffff])),
            0,
        ),
        ("ui64 past the tag", typed(b"ui64", &w(&[1, 2, 3, 4])), 5),
        ("ui64 past the data", typed(b"ui64", &w(&[1, 2, 3])), 0),
        ("ui08", typed(b"ui08", &[0, 7, 255]), 0),
        ("ui08 empty", typed(b"ui08", b""), 0),
        (
            "XYZ",
            typed(b"XYZ ", &w(&[0xf6d6, 0x10000, 0xd32d, 0, 1, 0xffff_ffff])),
            0,
        ),
        ("XYZ too short", typed(b"XYZ ", &w(&[0xf6d6, 0x10000])), 0),
        ("curv", typed(b"curv", &w(&[0])), 0),
        ("no type", b"text".to_vec(), 0),
    ];
    for (name, tag, cut) in cases {
        // two bytes before the tag, so an offset error shows
        let data = [b"\xaa\xbb", tag.as_slice()].concat();
        let size = (tag.len() - cut) as i64;
        let perl = harness(&json!({
            "id": 1,
            "sub": "Image::ExifTool::ICC_Profile::FormatICCTag",
            "byte_order": "MM",
            "args": [{"scalar_ref": {"bytes": hex(&data)}}, 2, size],
        }));
        let rust = icc_profile::format_icc_tag(&et, &data, 2, size);
        assert_eq!(
            perl["warnings"].as_array().unwrap().is_empty(),
            !name.ends_with("past the data") && name != "uf32 one byte",
            "{name}: {perl}"
        );
        if !perl["warnings"].as_array().unwrap().is_empty() {
            assert!(
                matches!(rust, Err(PerlError::Unsupported(_))),
                "{name}: {rust:?}"
            );
            continue;
        }
        let (rust, want) = (rust.unwrap(), from_json(&perl["result"]));
        assert!(same_value(&rust, &want), "{name}: {rust:?}, Perl {want:?}");
    }
}

// ValidateICC: the profile class and the two color spaces.
#[test]
fn validate_icc_matches_perl() {
    let header =
        |class: &[u8], space: &[u8], pcs: &[u8]| [&[0u8; 12][..], class, space, pcs].concat();
    for data in [
        header(b"mntr", b"RGB ", b"XYZ "),
        header(b"link", b"\0\0\0\0", b"nc\xff\x01"),
        header(b"mntr", b"FCLR", b"1CLR"),
        header(b"mntr", b"nc\n1", b"Lab "),
        header(b"xxxx", b"RGB ", b"XYZ "),
        header(b"mntr", b"rgb ", b"XYZ "),
        header(b"mntr", b"RGB ", b"XYZ"),
    ] {
        let perl = harness(&json!({
            "id": 1,
            "sub": "Image::ExifTool::ICC_Profile::ValidateICC",
            "args": [{"scalar_ref": {"bytes": hex(&data)}}],
        }));
        let rust = icc_profile::validate_icc(&data)
            .unwrap()
            .map_or(Scalar::Undef, |e| Scalar::from(e.as_str()));
        let want = from_json(&perl["result"]);
        assert!(
            same_value(&rust, &want),
            "{data:?}: {rust:?}, Perl {want:?}"
        );
    }
}

/// `$$self{TAG_EXTRA}{$key}{G1}` of every tag that has one.
fn group1(tag_extra: &Scalar) -> Vec<(String, String)> {
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    hkeys(tag_extra)
        .into_iter()
        .map(|key| (key.clone(), hget(&hget(tag_extra, &key), b"G1")))
        .filter(|(_, g1)| g1.is_defined())
        .map(|(key, g1)| (text(&key), text(&g1.to_bytes())))
        .collect()
}

/// ProcessICC_Profile on `data` from `start` for `len` bytes, in Rust and in
/// Perl, after `earlier` ICC directories: the return value, the tags found
/// (warnings included), their dynamic family 1 groups and the members the
/// sub changes must be the same. Returns the tags.
fn check_process(
    name: &str,
    data: &[u8],
    start: i64,
    len: i64,
    earlier: i64,
    options: Value,
) -> Vec<String> {
    let mut et: ExifTool = exiftool::new().unwrap();
    for (k, v) in options.as_object().unwrap() {
        exiftool::options_set(&mut et, k, Scalar::Int(v.as_i64().unwrap())).unwrap();
    }
    et.set_member(b"PATH", Scalar::new_array(vec![Scalar::from("JPEG")]));
    et.set_member(b"BASE", Scalar::Int(0)); // (as ExtractInfo leaves it)
    if earlier > 0 {
        let count = et.member_hash(b"DIR_COUNT");
        crate::reader::hset(&count, b"ICC", Scalar::Int(earlier));
    }
    let table = exiftool::get_tag_table(b"Image::ExifTool::ICC_Profile::Main")
        .unwrap()
        .unwrap();
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(data.to_vec())),
        data_pos: Some(1000),
        data_len: Some(data.len() as i64),
        dir_start: Some(start),
        dir_len: Some(len),
        parent: Some(b"APP2".to_vec()),
        dir_name: Some(b"ICC_Profile".to_vec()),
        ..DirInfo::default()
    };
    let mut members = json!({"PATH": {"array": ["JPEG"]}, "BASE": 0});
    if earlier > 0 {
        members["DIR_COUNT"] = json!({"hash": [["ICC", earlier]]});
    }
    let request = json!({
        "sub": "Image::ExifTool::ICC_Profile::ProcessICC_Profile",
        "options": options,
        "members": members,
        "args": [
            {"object": "Image::ExifTool"},
            {"hash": [
                ["DataPt", {"scalar_ref": {"bytes": hex(data)}}],
                ["DataPos", 1000],
                ["DataLen", data.len()],
                ["DirStart", start],
                ["DirLen", len],
                ["Parent", "APP2"],
                ["DirName", "ICC_Profile"],
            ]},
            {"table": "Image::ExifTool::ICC_Profile::Main"},
        ],
    });
    let (rust, perl, unused) = both(request, || {
        icc_profile::process_icc_profile(&mut et, &mut dir_info, &table)
    });
    assert_eq!(
        rust.unwrap_or_else(|e| panic!("{name}: {e}")).to_string(),
        perl_text(&perl["result"]).trim_matches('"'),
        "{name}"
    );
    assert_eq!(perl["warnings"], json!([]), "{name}: Perl warned on stderr");
    let tags = rust_tags(&et);
    assert_eq!(tags, perl_tags(&perl), "{name}");
    assert!(
        unused.is_empty(),
        "{name}: unused trace records {unused:#?}"
    );
    let perl_member = |member: &str| {
        perl["reader_changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["member"] == member)
            .map(|c| from_json(&c["after"]))
    };
    assert_eq!(
        group1(&et.member(b"TAG_EXTRA")),
        perl_member("TAG_EXTRA").as_ref().map_or(Vec::new(), group1),
        "{name}"
    );
    assert!(!et.members.contains_key(b"SET_GROUP1".as_slice()), "{name}");
    assert!(perl_member("SET_GROUP1").is_none(), "{name}");
    let rust_count = hget(&et.member(b"DIR_COUNT"), b"ICC").to_iv();
    let perl_count = perl_member("DIR_COUNT").map_or(earlier, |c| hget(&c, b"ICC").to_iv());
    assert_eq!(rust_count, perl_count, "{name}");
    tags
}

fn check_profile(name: &str, data: &[u8]) -> Vec<String> {
    check_process(name, data, 0, data.len() as i64, 0, json!({}))
}

/// A profile with a tag of every type and subdirectory, one tag ExifTool
/// doesn't know, and tags too short to have a type.
fn every_type() -> Vec<u8> {
    let fixed = |v: &[u32]| words(v);
    profile(&[
        (b"cprt", typed(b"text", b"Copyright\0")),
        (b"desc", typed(b"desc", b"\0\0\0\x05Name\0")),
        (b"wtpt", typed(b"XYZ ", &fixed(&[0xf351, 0x10000, 0x116cc]))),
        (b"chad", typed(b"sf32", &fixed(&[0x10000, 0, 0xffff_0000]))),
        (
            b"calt",
            typed(b"dtim", b"\x07\xcf\0\x06\0\x03\0\x01\0\x02\0\x0a"),
        ),
        (b"tech", typed(b"sig ", b"dcam")),
        (b"rTRC", typed(b"curv", b"\0\0\0\x01\x02\x33")),
        (b"targ", typed(b"text", &[b'x'; 200])),
        (
            b"chrm",
            typed(b"chrm", &fixed(&[0x0003_0001, 0xa3d7, 0x547b])),
        ),
        (
            b"clrt",
            typed(b"clrt", &[&fixed(&[1])[..], b"Cyan", &[0; 34]].concat()),
        ),
        (b"meas", typed(b"meas", &fixed(&[1, 0, 0, 0, 1, 0x28f, 2]))),
        (
            b"view",
            typed(b"view", &fixed(&[0x10000, 0x20000, 0, 1, 2, 3, 1])),
        ),
        (b"cicp", typed(b"cicp", &[9, 16, 0, 1])),
        (b"zzzz", typed(b"text", b"not in the table")),
        (b"gTRC", b"abc".to_vec()),
        (b"bTRC", b"abcde".to_vec()),
        (b"lumi", Vec::new()),
    ])
}

// A whole profile, a second profile's family 1 group ("+2" on every tag),
// and a profile that is part of a longer block.
#[test]
fn process_icc_profile_matches_perl() {
    let every = every_type();
    let tags = check_profile("every type", &every);
    assert!(tags.len() > 40, "{tags:#?}");
    check_process(
        "second profile",
        &every,
        0,
        every.len() as i64,
        1,
        json!({}),
    );
    // in a longer block, with DirStart past its start
    let block = [&b"pad"[..], &every, b"tail"].concat();
    check_process(
        "part of a block",
        &block,
        3,
        every.len() as i64,
        0,
        json!({}),
    );
    // Unknown adds zzzz to the table, where it stays for later reads
    check_process(
        "Unknown",
        &every,
        0,
        every.len() as i64,
        0,
        json!({"Unknown": 1}),
    );
    check_profile("after Unknown", &every);
}

// The checks on the profile's length, tag count, tag offsets and
// subdirectory types.
#[test]
fn damaged_profiles_match_perl() {
    let good = profile(&[
        (b"cprt", typed(b"text", b"Copyright\0")),
        (b"desc", typed(b"desc", b"\0\0\0\x05Name\0")),
    ]);
    let patched = |at: usize, value: u32| {
        let mut p = good.clone();
        p[at..at + 4].copy_from_slice(&value.to_be_bytes());
        p
    };
    for (name, data) in [
        ("length too short", patched(0, 100)),
        (
            "length less than the data",
            patched(0, good.len() as u32 - 1),
        ),
        (
            "length more than the data",
            patched(0, good.len() as u32 + 1),
        ),
        ("no entries", patched(128, 0)),
        ("256 entries", patched(128, 256)),
        ("more entries than fit", patched(128, 20)),
        ("tag past the end", patched(136, good.len() as u32)),
        ("tag size past the end", patched(152, 4000)),
        ("three bytes", b"\0\0\0".to_vec()),
        (
            "wrong subdirectory types",
            profile(&[
                (b"chrm", typed(b"curv", &[0; 12])),
                (b"clrt", b"clr".to_vec()),
                (b"meas", typed(b"view", &[0; 28])),
                (b"view", typed(b"meas", &[0; 28])),
                (b"meta", typed(b"text", b"0123456789")),
                (b"cprt", typed(b"text", b"still read")),
            ]),
        ),
    ] {
        check_profile(name, &data);
    }
}

// multiLocalizedUnicodeType: languages other than en-US become their own
// tags, codes that aren't two-and-two letters are the default language, and
// UTF-16 is decoded with surrogate pairs and byte order marks.
#[test]
fn localized_text_matches_perl() {
    let (en, fr) = (utf16("Name"), utf16("Nom \u{e9}\u{1f600}\0rest"));
    let little: Vec<u8> = "\u{feff}LE"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let records: [(&[u8; 4], &[u8]); 7] = [
        (b"enUS", &en),
        (b"frFR", &fr),
        (b"FRca", &fr),
        (b"e1US", &en),
        (b"frFR", b""),
        (b"deDE", &little),
        (b"jaJP", b"\xd8\0\0A\xdc\0\0B\xff\xff\0"),
    ];
    let whole = mluc(&records);
    let mut short_records = whole.clone();
    short_records[12..16].copy_from_slice(&11u32.to_be_bytes());
    let mut too_many = whole.clone();
    too_many[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut bad_string = whole.clone();
    bad_string[16 + 12 + 4..16 + 12 + 8].copy_from_slice(&4000u32.to_be_bytes());
    let tags = check_profile(
        "mluc",
        &profile(&[
            (b"desc", whole.clone()),
            (b"dscm", whole),
            (b"dmnd", short_records),
            (b"cprt", too_many),
            (b"dmdd", bad_string),
            (b"vued", mluc(&[])),
            (b"meta", mluc(&records)),
        ]),
    );
    for name in ["ProfileDescriptionML-fr-FR", "ProfileDescription-fr-CA"] {
        assert!(
            tags.iter().any(|t| t.starts_with(&format!("{name} = "))),
            "{tags:#?}"
        );
    }
}

// ProcessMetadata: names the table has and lacks, and its checks.
#[test]
fn metadata_dictionary_matches_perl() {
    let (name, value) = (utf16("ManufacturerName"), utf16("Maker \u{e9}"));
    let names: Vec<Vec<u8>> = [
        "my new  tag",
        "EDID_md5",
        "\u{e9}",
        "x",
        "",
        "new-tag",
        "New tag",
    ]
    .iter()
    .map(|n| utf16(n))
    .collect();
    let mut entries: Vec<(&[u8], &[u8])> = vec![(&name, &value), (&name, b"")];
    entries.extend(names.iter().map(|n| (n.as_slice(), value.as_slice())));
    let whole = dict(&entries);
    let patched = |at: usize, value: u32| {
        let mut p = whole.clone();
        p[at..at + 4].copy_from_slice(&value.to_be_bytes());
        p
    };
    for (what, data) in [
        ("whole", whole.clone()),
        ("record size", patched(12, 15)),
        ("larger records", patched(12, 32)),
        ("more records than fit", patched(8, 500)),
        ("huge size and count", {
            let mut p = patched(8, u32::MAX);
            p[12..16].copy_from_slice(&u32::MAX.to_be_bytes());
            p
        }),
        ("zero name offset", patched(16, 0)),
        ("name offset in the table", patched(16, 20)),
        ("name past the end", patched(20, 4000)),
        ("value past the end", patched(28, 4000)),
        ("too short", typed(b"dict", &[0; 4])),
    ] {
        check_profile(what, &profile(&[(b"meta", data)]));
    }
}

// A read that Perl warns about on stderr is Unsupported: a 128-byte profile
// has no tag count to read.
#[test]
fn profile_without_a_tag_count_is_unsupported() {
    let mut data = profile(&[]);
    data.truncate(128);
    data[..4].copy_from_slice(&128u32.to_be_bytes());
    let table = exiftool::get_tag_table(b"Image::ExifTool::ICC_Profile::Main")
        .unwrap()
        .unwrap();
    let mut dir_info = DirInfo {
        dir_len: Some(128),
        data_pt: Some(new_data_pt(data)),
        ..DirInfo::default()
    };
    let mut et = exiftool::new().unwrap();
    let rust = icc_profile::process_icc_profile(&mut et, &mut dir_info, &table);
    assert!(
        matches!(&rust, Err(PerlError::Unsupported(why)) if why.contains("tag count")),
        "{rust:?}"
    );
}

/// A scratch directory, removed when dropped.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new() -> Scratch {
        let out = Command::new("mktemp").arg("-d").output().expect("mktemp");
        Scratch(PathBuf::from(String::from_utf8(out.stdout).unwrap().trim()))
    }

    pub(crate) fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("write");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Read `files` in order in one session with `-j -struct -G TAG` (see
/// [`check_commands`]).
pub(crate) fn check_session(files: &[PathBuf], tag: &str) -> String {
    let commands: Vec<Vec<String>> = files
        .iter()
        .map(|file| {
            let file = file.to_str().expect("path");
            ["-j", "-struct", "-G", tag, file].map(String::from).into()
        })
        .collect();
    check_commands(&commands)
}

/// Settle the access time of each file `commands` name. (A test can name a
/// file that nobody can open.)
pub(crate) fn settle_files(commands: &[Vec<String>]) {
    for file in commands.iter().flatten().map(Path::new) {
        if file.is_file() && std::fs::File::open(file).is_ok() {
            crate::replay::tests::settle_access_time(file);
        }
    }
}

/// The stack of a program's main thread on Linux, where the engine runs. (Other
/// threads get 2 MB, too little for 99 nested calls in a debug build.)
pub(crate) const MAIN_THREAD_STACK: usize = 8 << 20;

/// Run `commands` in order in one session, with vendored ExifTool
/// (`exiftool ARGV1 -execute ARGV2 ...`) and natively (on a new thread,
/// whose tag tables nothing has changed yet), and compare stdout and stderr.
/// Returns stdout.
pub(crate) fn check_commands(commands: &[Vec<String>]) -> String {
    settle_files(commands);
    let mut perl = Command::new("perl");
    perl.arg(repo().join("third-party/exiftool/exiftool"));
    for (i, command) in commands.iter().enumerate() {
        if i > 0 {
            perl.arg("-execute");
        }
        perl.args(command);
    }
    let perl = perl.output().expect("perl");
    let session = commands.to_vec();
    let native = std::thread::Builder::new().stack_size(MAIN_THREAD_STACK);
    let native = native.spawn(move || {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        for command in &session {
            let args: Vec<&[u8]> = command.iter().map(|a| a.as_bytes()).collect();
            let output =
                crate::json::exiftool_main(&args).unwrap_or_else(|e| panic!("{command:?}: {e}"));
            stdout.extend(output.stdout);
            stderr.extend(output.stderr);
        }
        (stdout, stderr)
    });
    let (stdout, stderr) = native.expect("a thread").join().expect("native session");
    assert_same_bytes(&stdout, &perl.stdout, "session stdout");
    assert_same_bytes(&stderr, &perl.stderr, "session stderr");
    String::from_utf8_lossy(&perl.stdout).into_owned()
}

/// Assert that `native` is `perl`, byte for byte: text that isn't UTF-8 shows
/// its bytes in the message.
pub(crate) fn assert_same_bytes(native: &[u8], perl: &[u8], what: &str) {
    assert!(
        native == perl,
        "{what}\nnative: {}\n  perl: {}",
        native.escape_ascii(),
        perl.escape_ascii()
    );
}

/// t/images/Canon.jpg with `segments` (marker, data) after SOI.
pub(crate) fn jpeg_with(segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let canon =
        std::fs::read(repo().join("third-party/exiftool/t/images/Canon.jpg")).expect("Canon.jpg");
    let mut out = canon[..2].to_vec();
    for (marker, data) in segments {
        out.extend_from_slice(&[0xff, *marker]);
        out.extend_from_slice(&u16::try_from(data.len() + 2).unwrap().to_be_bytes());
        out.extend_from_slice(data);
    }
    out.extend_from_slice(&canon[2..]);
    out
}

pub(crate) fn chunk(number: u8, total: u8, data: &[u8]) -> (u8, Vec<u8>) {
    (
        0xe2,
        [b"ICC_PROFILE\0", &[number, total][..], data].concat(),
    )
}

// ProcessJPEG's collection of APP2 ICC_Profile chunks: chunks in and out of
// order, zero, repeated and inconsistent counts, chunks after the profile is
// complete, a profile that never completes, and segments too short to be one.
#[test]
fn jpeg_icc_chunks_read_like_perl() {
    let p = profile(&[
        (b"cprt", typed(b"text", b"Copyright\0")),
        (
            b"desc",
            mluc(&[(b"enUS", &utf16("Name")), (b"frFR", &utf16("Nom"))]),
        ),
        (b"rTRC", typed(b"curv", b"\0\0\0\x01\x02\x33")),
    ]);
    let (a, b) = p.split_at(150);
    let cases = [
        ("one", vec![chunk(1, 1, &p)], ""),
        ("two", vec![chunk(1, 2, a), chunk(2, 2, b)], ""),
        ("reversed", vec![chunk(2, 2, b), chunk(1, 2, a)], ""),
        (
            "zero",
            vec![chunk(0, 0, &p)],
            "ICC_Profile chunk count is zero",
        ),
        (
            "zero_two",
            vec![chunk(0, 0, a), chunk(0, 0, b)],
            "ICC_Profile chunk count is zero",
        ),
        (
            "same_number",
            vec![chunk(1, 2, a), chunk(1, 2, b)],
            "Duplicate ICC_Profile chunk number(s)",
        ),
        (
            "inconsistent",
            vec![chunk(1, 2, a), chunk(2, 3, b), chunk(2, 2, b)],
            "Invalid or extraneous ICC_Profile chunk(s)",
        ),
        (
            "extra",
            vec![chunk(1, 1, &p), chunk(1, 1, &p)],
            "Invalid or extraneous ICC_Profile chunk(s)",
        ),
        (
            "incomplete",
            vec![chunk(1, 2, a)],
            "Incomplete ICC_Profile record",
        ),
        ("short", vec![(0xe2, b"ICC_PROFILE\0\x01".to_vec())], ""),
        ("empty_chunk", vec![chunk(1, 1, b"")], ""),
    ];
    let dir = Scratch::new();
    for (name, segments, warning) in cases {
        let file = dir.write(&format!("{name}.jpg"), &jpeg_with(&segments));
        let out = check_session(&[file], "-all");
        assert!(out.contains(warning), "{name}: {out}");
    }
}

// ProcessICC_Profile sets ValueConv on a tag whose type it can't format, for
// the rest of the process: after a profile whose ProfileDescription is a
// 'zzzz' value, a text ProfileDescription prints as binary data too, and so
// do languages first seen afterwards. Metadata names stay in the table.
#[test]
fn changes_to_the_tables_last_for_the_session() {
    let text = jpeg_with(&[chunk(
        1,
        1,
        &profile(&[
            (
                b"desc",
                mluc(&[(b"enUS", &utf16("Name")), (b"frFR", &utf16("Nom"))]),
            ),
            (b"meta", dict(&[(&utf16("new tag"), &utf16("v"))])),
        ]),
    )]);
    let later = jpeg_with(&[chunk(
        1,
        1,
        &profile(&[(
            b"desc",
            mluc(&[(b"deDE", &utf16("Name")), (b"frFR", &utf16("Nom"))]),
        )]),
    )]);
    let unformatted = jpeg_with(&[chunk(
        1,
        1,
        &profile(&[(b"desc", typed(b"zzzz", b"0123456789"))]),
    )]);
    let dir = Scratch::new();
    let text = dir.write("text.jpg", &text);
    let later = dir.write("later.jpg", &later);
    let unformatted = dir.write("unformatted.jpg", &unformatted);
    let out = check_session(&[text.clone(), unformatted, text, later], "-all");
    assert_eq!(
        out.matches("\"ICC_Profile:ProfileDescription\": \"Name\"")
            .count(),
        1
    );
    assert_eq!(
        out.matches("\"ICC_Profile:ProfileDescription\": \"(Binary data")
            .count(),
        2
    );
}

// The profile as a block, only when it is asked for by name; and second and
// third profiles in the same file, in an Exif ICC_Profile tag (0x8773) and a
// Photoshop ICC_Profile resource (0x040f).
#[test]
fn requested_block_and_embedded_profiles_read_like_perl() {
    let p = profile(&[(b"cprt", typed(b"text", b"Copyright\0"))]);
    // a big-endian TIFF header and an IFD0 with only the profile, at 26
    let exif = [
        b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x87\x73\0\x07".as_slice(),
        &words(&[p.len() as u32, 26, 0]),
        &p,
    ]
    .concat();
    let resource = [
        b"Photoshop 3.0\x008BIM\x04\x0f\0\0".as_slice(),
        &words(&[p.len() as u32]),
        &p,
        &vec![0; p.len() & 1],
    ]
    .concat();
    let dir = Scratch::new();
    let one = chunk(1, 1, &p);
    let resource = (0xed, resource);
    for (name, segments) in [
        ("two", vec![one.clone(), resource.clone()]),
        ("exif", vec![(0xe1, exif.clone())]),
        ("three", vec![one, (0xe1, exif), resource]),
    ] {
        let files = [dir.write(&format!("{name}.jpg"), &jpeg_with(&segments))];
        let out = check_session(&files, "-ICC_Profile:ICC_Profile");
        assert!(
            out.contains("\"ICC_Profile:ICC_Profile\": \"(Binary data"),
            "{name}: {out}"
        );
        let out = check_session(&files, "-all");
        assert!(
            out.contains("\"ICC_Profile:ProfileCopyright\": \"Copyright\""),
            "{name}: {out}"
        );
    }
}

// Whole files: a profile with every type, printed through the table's
// conversions, and corpus files from three makers.
#[test]
fn files_with_profiles_match_perl() {
    let dir = Scratch::new();
    let every = dir.write("every.jpg", &jpeg_with(&[chunk(1, 1, &every_type())]));
    check_session(&[every], "-all");
    // CharTarget is binary data when it is longer than 128 bytes
    for len in [128, 129] {
        let target = typed(b"text", &[&vec![b'x'; len][..], b"\0rest"].concat());
        let file = dir.write(
            &format!("target{len}.jpg"),
            &jpeg_with(&[chunk(1, 1, &profile(&[(b"targ", target)]))]),
        );
        let out = check_session(&[file], "-all");
        assert_eq!(out.contains("(Binary data 129 bytes"), len > 128, "{out}");
    }
    for file in [
        "test-images/canon/eos_rebel_xti.jpeg",
        "test-images/google/pixel_03.jpg",
        "test-images/sony/a7rm5.jpg",
    ] {
        check_session(&[repo().join(file)], "-all");
    }
}
