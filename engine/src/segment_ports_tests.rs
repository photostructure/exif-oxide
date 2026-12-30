//! Photoshop.pm, IPTC.pm and MPF.pm ports against vendored ExifTool. Each
//! case calls one sub through the function harness
//! (`crate::perl_oracle::harness`), then runs the port on the same reader
//! state, with the expressions Perl evaluated answered from the harness's
//! trace records (`crate::replay`), and compares the tags each side
//! stored: `$$self{VALUE}` (values, warnings included) and
//! `$$self{TAG_INFO}` (which tag each key is), key for key.
//!
//! The segment bytes are cut from corpus files (paths below), so a missing
//! corpus file fails the test. The APP14 test builds its segments and reads
//! whole files instead.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::exiftool;
use crate::icc_profile_tests::{check_session, jpeg_with, Scratch};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{self, hget, hkeys, new_data_pt, DirInfo, ExifTool};
use crate::{iptc, mpf, photoshop};

/// Call Perl with `request`, then run `rust` with the expressions Perl
/// evaluated answered from their trace records: the port's result, Perl's
/// response, and the records the port never asked for.
pub(crate) fn both<T>(mut request: Value, rust: impl FnOnce() -> T) -> (T, Value, Vec<Value>) {
    request["id"] = json!(1);
    let perl = crate::perl_oracle::harness(&request);
    let evals: Vec<String> = perl["evals"]
        .as_array()
        .expect("evals")
        .iter()
        .map(Value::to_string)
        .collect();
    crate::replay::start(&evals.join("\n"), Path::new("/nonexistent/blobs"));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(rust));
    let unused = crate::replay::finish();
    let result = result.unwrap_or_else(|p| std::panic::resume_unwind(p));
    (result, perl, unused)
}

/// [`both`] for a case that must match: every record used.
fn matching<T>(request: Value, rust: impl FnOnce() -> T) -> (T, Value) {
    let (result, perl, unused) = both(request, rust);
    assert!(
        unused.is_empty(),
        "Perl evaluated what the port did not: {unused:#?}"
    );
    (result, perl)
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A harness value as text a comparison can use (see [`rust_text`]).
pub(crate) fn perl_text(v: &Value) -> String {
    rust_text(&crate::perl_oracle::from_json(v))
}

/// `undef`, the string, `\` plus the string for a scalar reference
/// (binary data), or `[...]` for a list.
pub(crate) fn rust_text(v: &Scalar) -> String {
    match v {
        Scalar::Undef => "undef".into(),
        Scalar::ScalarRef(r) => format!("\\{}", rust_text(&r.borrow())),
        Scalar::ArrayRef(items) => {
            let items: Vec<String> = items.borrow().iter().map(rust_text).collect();
            format!("[{}]", items.join(", "))
        }
        other => format!("{:?}", String::from_utf8_lossy(&other.to_bytes())),
    }
}

/// `$$self{VALUE}` and `$$self{TAG_INFO}` as sorted `key = value` and
/// `key = Table:Name` lines.
pub(crate) fn rust_tags(et: &ExifTool) -> Vec<String> {
    let value = et.member(b"VALUE");
    let tag_info = et.member(b"TAG_INFO");
    let mut lines = Vec::new();
    for key in hkeys(&value) {
        let info = hget(&tag_info, &key);
        let table = hget(&hget(&info, b"Table"), b"TABLE_NAME");
        lines.push(format!(
            "{} = {} [{}:{}]",
            String::from_utf8_lossy(&key),
            rust_text(&hget(&value, &key)),
            String::from_utf8_lossy(&table.to_bytes()),
            String::from_utf8_lossy(&hget(&info, b"Name").to_bytes()),
        ));
    }
    lines.sort();
    lines
}

pub(crate) fn perl_tags(response: &Value) -> Vec<String> {
    let member = |name: &str| -> Vec<Value> {
        response["reader_changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["member"] == name)
            .map(|c| c["after"]["hash"].as_array().unwrap().clone())
            .unwrap_or_default()
    };
    let infos = member("TAG_INFO");
    let mut lines: Vec<String> = member("VALUE")
        .iter()
        .map(|pair| {
            let key = pair[0].as_str().unwrap();
            let info = infos
                .iter()
                .find(|i| i[0] == key)
                .map(|i| &i[1]["tag_info"])
                .unwrap_or(&Value::Null);
            format!(
                "{key} = {} [{}:{}]",
                perl_text(&pair[1]),
                info["table"].as_str().unwrap_or(""),
                info["name"].as_str().unwrap_or(""),
            )
        })
        .collect();
    lines.sort();
    lines
}

/// The payload of the first JPEG segment with this marker whose data starts
/// with `signature`, and the file offset of the payload.
fn segment(file: &str, marker: u8, signature: &[u8]) -> (Vec<u8>, i64) {
    let data = std::fs::read(repo().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
    let mut pos = 2;
    loop {
        assert_eq!(data[pos], 0xff, "{file}: lost JPEG sync at {pos}");
        let m = data[pos + 1];
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        let payload = &data[pos + 4..pos + 2 + len];
        if m == marker && payload.starts_with(signature) {
            return (
                payload[signature.len()..].to_vec(),
                (pos + 4 + signature.len()) as i64,
            );
        }
        assert_ne!(m, 0xda, "{file}: no such segment");
        pos += 2 + len;
    }
}

fn path_scalar(path: &[&str]) -> Scalar {
    Scalar::new_array(path.iter().map(|p| Scalar::from(*p)).collect())
}

/// A reader as ProcessJPEG leaves it before an APP13 segment: FILE_TYPE
/// JPEG and the directory path so far.
fn jpeg_reader(path: &[&str]) -> ExifTool {
    let mut et = exiftool::new().unwrap();
    et.set_member(b"FILE_TYPE", Scalar::from("JPEG"));
    et.set_member(b"PATH", path_scalar(path));
    et
}

const PHOTOSHOP_SIG: &[u8] = b"Photoshop 3.0\0";

/// The resource blocks of a Photoshop IRB whose IDs `keep` lists, in order.
fn irb_subset(irb: &[u8], keep: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 8 < irb.len() {
        let start = pos;
        let id = u16::from_be_bytes([irb[pos + 4], irb[pos + 5]]);
        let name_len = irb[pos + 6] as usize;
        pos += 7 + name_len + usize::from(name_len & 1 == 0);
        let size = u32::from_be_bytes(irb[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4 + size + (size & 1);
        if keep.contains(&id) {
            out.extend_from_slice(&irb[start..pos.min(irb.len())]);
        }
    }
    out
}

/// ProcessPhotoshop (and through HandleTag, ProcessIPTC) on a file's APP13
/// segment, in Rust and in Perl, with the directory path `path`.
fn run_photoshop(
    file: &str,
    path: &[&str],
) -> (Result<i64, PerlError>, Vec<String>, Value, Vec<Value>) {
    let (payload, data_pos) = segment(file, 0xed, PHOTOSHOP_SIG);
    run_photoshop_on(payload, data_pos, path)
}

fn run_photoshop_on(
    payload: Vec<u8>,
    data_pos: i64,
    path: &[&str],
) -> (Result<i64, PerlError>, Vec<String>, Value, Vec<Value>) {
    let mut et = jpeg_reader(path);
    let table = exiftool::get_tag_table(b"Image::ExifTool::Photoshop::Main")
        .unwrap()
        .unwrap();
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(payload.clone())),
        dir_start: Some(0),
        dir_len: Some(payload.len() as i64),
        data_pos: Some(data_pos),
        parent: Some(b"APP13".to_vec()),
        dir_name: Some(b"Photoshop".to_vec()),
        ..DirInfo::default()
    };
    let request = json!({
        "sub": "Image::ExifTool::Photoshop::ProcessPhotoshop",
        "require": ["Image::ExifTool::Photoshop"],
        "members": {"FILE_TYPE": "JPEG", "PATH": {"array": path}},
        "args": [
            {"object": "Image::ExifTool"},
            {"hash": [
                ["DataPt", {"scalar_ref": {"bytes": hex(&payload)}}],
                ["DirStart", 0],
                ["DirLen", payload.len()],
                ["DataPos", data_pos],
                ["Parent", "APP13"],
                ["DirName", "Photoshop"],
            ]},
            {"table": "Image::ExifTool::Photoshop::Main"},
        ],
    });
    let (rust, perl, unused) = both(request, || {
        photoshop::process_photoshop(&mut et, &mut dir_info, &table)
    });
    (rust, rust_tags(&et), perl, unused)
}

// ProcessPhotoshop -> HandleTag -> ProcessDirectory -> ProcessIPTC on the
// whole APP13 segments of Canon JPEGs, outside the standard
// JPEG-APP13-Photoshop-IPTC path (so no CurrentIPTCDigest, which only that
// path computes).
// powershot_s110.jpg has a CodedCharacterSet tag (HandleCodedCharset);
// eos_1ds_mark_ii.jpg and eos_60d.jpg have SliceInfo and VersionInfo
// resources (var_ustr32 strings).
#[test]
fn photoshop_and_iptc_segments_match_perl() {
    for file in [
        "test-images/canon/eos_5d_mark_iv.jpg",
        "test-images/canon/powershot_s110.jpg",
        "test-images/canon/eos_1ds_mark_ii.jpg",
        "test-images/canon/eos_r50_v.jpg",
        "test-images/canon/eos_60d.jpg",
        "test-images/canon/powershot_g7_x_mark_iii.jpg",
    ] {
        // an empty path, where IsStandardIPTC("IPTC") is 0; and a
        // non-standard path, where IsStandardIPTC("JPEG-APP1-IPTC") is undef,
        // so the IPTC group is numbered (SET_GROUP1) and given low priority
        for path in [&[][..], &["JPEG", "APP1"][..]] {
            let (rust, tags, perl, unused) = run_photoshop(file, path);
            assert_eq!(
                rust.unwrap().to_string(),
                perl_text(&perl["result"]).trim_matches('"'),
                "{file} {path:?}"
            );
            assert_eq!(tags, perl_tags(&perl), "{file} {path:?}");
            assert!(unused.is_empty(), "unused trace records: {unused:#?}");
        }
    }
}

// The same with only the IPTC (0x0404) resource block kept, plus a resource
// Photoshop::Main has no entry for.
#[test]
fn photoshop_iptc_resources_match_perl() {
    for file in [
        "test-images/canon/eos_5d_mark_iv.jpg",
        "test-images/canon/powershot_s110.jpg",
        "test-images/canon/eos_1ds_mark_ii.jpg",
        "test-images/canon/eos_r50_v.jpg",
    ] {
        let (irb, data_pos) = segment(file, 0xed, PHOTOSHOP_SIG);
        let mut payload = irb_subset(&irb, &[0x0404]);
        // a resource Photoshop::Main has no entry for, with a 3-byte name
        payload.extend_from_slice(b"8BIM\x7f\xf0\x03abc\0\0\0\x03xyz\0");
        for path in [&[][..], &["JPEG", "APP1"][..]] {
            let (rust, tags, perl, unused) = run_photoshop_on(payload.clone(), data_pos, path);
            assert_eq!(
                rust.unwrap().to_string(),
                perl_text(&perl["result"]).trim_matches('"'),
                "{file} {path:?}"
            );
            assert_eq!(tags, perl_tags(&perl), "{file} {path:?}");
            assert!(unused.is_empty(), "unused trace records: {unused:#?}");
        }
    }
    // a resource type other than 8BIM or the four rare ones stops the scan
    // with a warning that shows the type's non-word bytes in hex
    let (rust, tags, perl, unused) =
        run_photoshop_on(b"8B-\x01\x04\x04\0\0\0\0\0\0".to_vec(), 0, &[]);
    assert_eq!(
        rust.unwrap().to_string(),
        perl_text(&perl["result"]).trim_matches('"')
    );
    assert_eq!(tags, perl_tags(&perl));
    assert!(unused.is_empty(), "unused trace records: {unused:#?}");
    assert!(
        tags.iter()
            .any(|t| t.contains("Bad Photoshop IRB resource")),
        "{tags:?}"
    );
}

// The standard JPEG-APP13-Photoshop-IPTC path computes CurrentIPTCDigest
// with Digest::MD5 over the IPTC block, which ProcessPhotoshop passes as a
// substring of the whole IRB (`substr $$dataPt, $pos, $dirLen`).
#[test]
fn standard_iptc_digest_matches_perl() {
    for file in [
        "test-images/canon/eos_5d_mark_iv.jpg",
        "test-images/canon/powershot_s110.jpg",
        "test-images/canon/eos_r50_v.jpg",
        "test-images/canon/powershot_g7_x_mark_iii.jpg",
    ] {
        let (rust, tags, perl, unused) = run_photoshop(file, &["JPEG", "APP13", "Photoshop"]);
        assert_eq!(
            rust.unwrap().to_string(),
            perl_text(&perl["result"]).trim_matches('"'),
            "{file}"
        );
        assert!(
            tags.iter().any(|t| t.starts_with("CurrentIPTCDigest = ")),
            "{file}: {tags:?}"
        );
        assert_eq!(tags, perl_tags(&perl), "{file}");
        assert!(unused.is_empty(), "unused trace records: {unused:#?}");
    }
}

// ProcessIPTC called on a standalone IPTC block on the standard path, so
// Digest::MD5 hashes the whole buffer (`md5($$dataPt)`).
#[test]
fn standard_iptc_digest_of_whole_block_matches_perl() {
    let data = [
        dataset(1, 0, &[0, 4]),
        dataset(2, 0, &[0, 4]),
        dataset(2, 5, b"Title"),
    ]
    .concat();
    let (rust, tags, perl, unused) = run_iptc_on_path(&data, json!({}), false);
    assert_eq!(
        rust.unwrap().to_string(),
        perl_text(&perl["result"]).trim_matches('"')
    );
    assert!(
        tags.iter().any(|t| t.starts_with("CurrentIPTCDigest = ")),
        "{tags:?}"
    );
    assert_eq!(tags, perl_tags(&perl));
    assert!(unused.is_empty(), "unused trace records: {unused:#?}");
}

/// One IPTC dataset: marker, record, tag, length, data.
fn dataset(rec: u8, tag: u8, data: &[u8]) -> Vec<u8> {
    let mut d = vec![0x1c, rec, tag];
    d.extend_from_slice(&(data.len() as u16).to_be_bytes());
    d.extend_from_slice(data);
    d
}

fn run_iptc(
    data: &[u8],
    options: Value,
) -> (Result<i64, PerlError>, Vec<String>, Value, Vec<Value>) {
    run_iptc_on_path(data, options, true)
}

/// `run_iptc`, with `std_iptc_seen` deciding whether `$$self{DIR_COUNT}{STD_IPTC}`
/// is already set (so the standard-path digest branch is skipped).
fn run_iptc_on_path(
    data: &[u8],
    options: Value,
    std_iptc_seen: bool,
) -> (Result<i64, PerlError>, Vec<String>, Value, Vec<Value>) {
    let mut et = jpeg_reader(&["JPEG", "APP13", "Photoshop", "IPTC"]);
    for (k, v) in options.as_object().unwrap() {
        let v = match v {
            Value::Number(n) => Scalar::Int(n.as_i64().unwrap()),
            Value::String(s) => Scalar::from(s.as_str()),
            other => panic!("option {other}"),
        };
        exiftool::options_set(&mut et, k, v).unwrap();
    }
    // IPTC::Main, the table ProcessIPTC's standard-path digest check is for
    let table = exiftool::get_tag_table(b"Image::ExifTool::IPTC::Main")
        .unwrap()
        .unwrap();
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(data.to_vec())),
        dir_start: Some(0),
        dir_len: Some(data.len() as i64),
        data_pos: Some(0),
        ..DirInfo::default()
    };
    let mut members = json!({
        "FILE_TYPE": "JPEG",
        "PATH": {"array": ["JPEG", "APP13", "Photoshop", "IPTC"]},
    });
    if std_iptc_seen {
        // the digest branch is skipped on both sides
        let dir_count = et.member_hash(b"DIR_COUNT");
        reader::hset(&dir_count, b"STD_IPTC", Scalar::Int(1));
        members["DIR_COUNT"] = json!({"hash": [["STD_IPTC", 1]]});
    }
    let request = json!({
        "sub": "Image::ExifTool::IPTC::ProcessIPTC",
        "require": ["Image::ExifTool::IPTC"],
        "options": options,
        "members": members,
        "args": [
            {"object": "Image::ExifTool"},
            {"hash": [
                ["DataPt", {"scalar_ref": {"bytes": hex(data)}}],
                ["DirStart", 0],
                ["DirLen", data.len()],
                ["DataPos", 0],
            ]},
            {"table": "Image::ExifTool::IPTC::Main"},
        ],
    });
    let (rust, perl, unused) = both(request, || {
        iptc::process_iptc(&mut et, &mut dir_info, &table)
    });
    (rust, rust_tags(&et), perl, unused)
}

// ProcessIPTC's branches on hand-built data: string padding, integer
// formats, an extended (0x8000) length, a byte-swapped block, an
// unrecognized record, a bad marker and trailing null padding; the
// CodedCharacterSet tag.
#[test]
fn iptc_branches_match_perl() {
    let mut extended = vec![0x1c, 2, 120, 0x80, 0x02, 0x00, 0x03];
    extended.extend_from_slice(b"abc");
    let plain = [
        dataset(1, 0, &[0, 4]),
        dataset(2, 0, &[0, 4]),
        dataset(2, 5, b"Title\0\0"),
        dataset(2, 25, b"one"),
        dataset(2, 25, b"two"),
        dataset(2, 55, b"20240102"),
        dataset(2, 90, b"Montreal"),
        extended,
        dataset(5, 1, b"x"),
        dataset(2, 116, b"(c)"),
    ]
    .concat();
    let mut swapped = Vec::new();
    for chunk in [dataset(2, 0, &[0, 4]), dataset(2, 5, b"Swap")]
        .concat()
        .chunks(4)
    {
        let mut c = chunk.to_vec();
        c.resize(4, 0);
        c.reverse();
        swapped.extend_from_slice(&c);
    }
    let padded = [dataset(2, 5, b"Pad"), vec![0; 8]].concat();
    let bad = [dataset(2, 5, b"Bad"), vec![0x1d, 2, 5, 0, 0]].concat();
    let coded = [
        dataset(1, 90, b"\x1b%G"),
        dataset(2, 5, b"\xc3\xa9t\xc3\xa9"),
    ]
    .concat();
    // eight-byte extended lengths past the end of the data, one above the
    // largest integer (Perl's sum becomes a double), one at it
    let huge = [
        dataset(2, 5, b"Ok"),
        b"\x1c\x02\xfe\x80\x08\x7f\xff\xff\xff\xff\xff\xff\xff".to_vec(),
    ]
    .concat();
    let huger = [
        dataset(2, 5, b"Ok"),
        b"\x1c\x02\xfe\x80\x08\xff\xff\xff\xff\xff\xff\xff\xff".to_vec(),
    ]
    .concat();
    for (name, data) in [
        ("plain", &plain),
        ("swapped", &swapped),
        ("padded", &padded),
        ("bad marker", &bad),
        ("coded UTF-8", &coded),
        ("huge extended length", &huge),
        ("huger extended length", &huger),
    ] {
        // (not with the Validate option: FoundTag's port answers it with
        //  Unsupported)
        let (rust, tags, perl, unused) = run_iptc(data, json!({}));
        assert_eq!(
            rust.unwrap().to_string(),
            perl_text(&perl["result"]).trim_matches('"'),
            "{name}"
        );
        assert_eq!(tags, perl_tags(&perl), "{name}");
        assert!(unused.is_empty(), "unused trace records: {unused:#?}");
    }
}

// ProcessMPImageList on the MP entries of a Canon JPEG's APP2 MPF segment:
// ProcessBinaryData once per 16-byte entry, groups MPImage1, MPImage2, ...
#[test]
fn mp_image_list_matches_perl() {
    let (mpf, data_pos) = segment("test-images/canon/eos_r5.jpg", 0xe2, b"MPF\0");
    // the MPF IFD: byte order, IFD offset, then entries; MPImageList (0xb002)
    // holds the offset of the entry list from the start of the TIFF header
    let order = &mpf[0..2];
    let get16 = |p: usize| {
        let b = [mpf[p], mpf[p + 1]];
        if order == b"II" {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let get32 = |p: usize| {
        let b = [mpf[p], mpf[p + 1], mpf[p + 2], mpf[p + 3]];
        if order == b"II" {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let ifd = get32(4) as usize;
    let (count, offset) = (0..get16(ifd) as usize)
        .map(|i| ifd + 2 + 12 * i)
        .find(|&e| get16(e) == 0xb002)
        .map(|e| (get32(e + 4) as i64, get32(e + 8) as i64))
        .expect("MPImageList");

    let mut et = exiftool::new().unwrap();
    exiftool::set_byte_order(&mut et, order);
    let table = exiftool::get_tag_table(b"Image::ExifTool::MPF::MPImage")
        .unwrap()
        .unwrap();
    let mut dir_info = DirInfo {
        data_pt: Some(new_data_pt(mpf.clone())),
        dir_start: Some(offset),
        dir_len: Some(count),
        data_pos: Some(data_pos),
        base: Some(data_pos),
        ..DirInfo::default()
    };
    let request = json!({
        "sub": "Image::ExifTool::MPF::ProcessMPImageList",
        "require": ["Image::ExifTool::MPF"],
        "byte_order": String::from_utf8_lossy(order),
        "args": [
            {"object": "Image::ExifTool"},
            {"hash": [
                ["DataPt", {"scalar_ref": {"bytes": hex(&mpf)}}],
                ["DirStart", offset],
                ["DirLen", count],
                ["DataPos", data_pos],
                ["Base", data_pos],
            ]},
            {"table": "Image::ExifTool::MPF::MPImage"},
        ],
    });
    let (rust, perl) = matching(request, || {
        mpf::process_mp_image_list(&mut et, &mut dir_info, &table)
    });
    assert_eq!(
        rust.unwrap().to_string(),
        perl_text(&perl["result"]).trim_matches('"')
    );
    assert_eq!(rust_tags(&et), perl_tags(&perl));
}

// ExtractMPImages over MP entries already found, with the image bytes in
// the EXIF block (EXIF_DATA at EXIF_POS), as ExtractImage reads them: the
// first Large Thumbnail becomes PreviewImage, the next image MPImage3, the
// primary image (outside the EXIF block) is "Binary data 999 bytes", and an
// entry with zero length is skipped.
#[test]
fn extract_mp_images_matches_perl() {
    let image = |n: u8| -> Vec<u8> { vec![0xff, 0xd8, 0xff, 0xdb, n, n, 0xff, 0xd9] };
    let exif = [vec![0u8; 16], image(1), image(2), image(3)].concat();
    let entries: [(&str, i64, i64, i64); 4] = [
        ("", 1000, 999, 0x030000), // the primary image: outside EXIF_DATA
        (" (1)", 116, 8, 0x010001),
        (" (2)", 124, 8, 0x020001),
        (" (3)", 132, 0, 0x020001),
    ];
    let mut et = exiftool::new().unwrap();
    et.set_member(b"FILE_TYPE", Scalar::from("JPEG"));
    et.set_member(b"EXIF_DATA", Scalar::Str(exif.clone()));
    et.set_member(b"EXIF_POS", Scalar::Int(100));
    let table = exiftool::get_tag_table(b"Image::ExifTool::MPF::MPImage")
        .unwrap()
        .unwrap();
    let mut value = PerlHash::new();
    let mut tag_info = PerlHash::new();
    let mut perl_value = Vec::new();
    let mut perl_info = Vec::new();
    for (copy, start, len, type_) in entries {
        for (name, id, v) in [
            ("MPImageStart", "8", start),
            ("MPImageLength", "4", len),
            ("MPImageType", "0.3", type_),
        ] {
            let key = format!("{name}{copy}");
            value.insert(key.clone().into_bytes(), Scalar::Int(v));
            tag_info.insert(key.clone().into_bytes(), hget(&table, id.as_bytes()));
            perl_value.push(json!([key, v]));
            perl_info.push(json!([key, {"tag_info": {"table": "Image::ExifTool::MPF::MPImage", "id": id, "name": name}}]));
        }
    }
    et.set_member(b"VALUE", Scalar::new_hash(value));
    et.set_member(b"TAG_INFO", Scalar::new_hash(tag_info));
    let request = json!({
        "sub": "Image::ExifTool::MPF::ExtractMPImages",
        "require": ["Image::ExifTool::MPF"],
        "members": {
            "FILE_TYPE": "JPEG",
            "EXIF_DATA": {"bytes": hex(&exif)},
            "EXIF_POS": 100,
            "VALUE": {"hash": perl_value},
            "TAG_INFO": {"hash": perl_info},
        },
        "args": [{"object": "Image::ExifTool"}],
    });
    let (rust, perl) = matching(request, || mpf::extract_mp_images(&mut et));
    assert!(!rust.unwrap().is_defined());
    assert!(perl["result"].is_null());
    assert_eq!(rust_tags(&et), perl_tags(&perl));
}

// A Latin-1 byte in an IPTC string is translated to UTF-8 by Decode.
#[test]
fn iptc_latin_translation_matches_perl() {
    let (rust, tags, perl, _) = run_iptc(&dataset(2, 90, b"Montr\xe9al"), json!({}));
    rust.unwrap();
    assert_eq!(tags, perl_tags(&perl));
    assert!(tags.iter().any(|t| t.contains("Montréal")), "{tags:?}");
}

// ProcessJPEG's APP14 Adobe segments, read whole through the `exiftool`
// script: known and unknown flag bits, each ColorTransform, data past the
// table's four values, segments too short for some or all of them, two in one
// file, and segments that aren't Adobe's.
#[test]
fn app14_adobe_segments_read_like_perl() {
    let dir = Scratch::new();
    let mut files = Vec::new();
    for (name, segments) in [
        ("ycbcr", vec![&b"Adobe\0\x64\0\0\0\0\x01"[..]]),
        ("ycck", vec![b"Adobe\0\x64\x80\0\0\0\x02"]),
        ("unknown", vec![b"Adobe\0\x65\xc0\x01\x80\x02\x07"]),
        ("longer", vec![b"Adobe\0\x64\0\0\0\0\0more"]),
        (
            "two",
            vec![b"Adobe\0\x64\0\0\0\0\x01", b"Adobe\0\x65\0\0\0\0\x02"],
        ),
        ("no_transform", vec![b"Adobe\0\x64\0\0\0\0"]),
        ("half_a_flag", vec![b"Adobe\0\x64\0"]),
        ("one_byte", vec![b"Adobe\0"]),
        ("name_only", vec![b"Adobe"]),
        ("name_cut", vec![b"Adob"]),
        ("lower_case", vec![b"adobe\0\x64\0\0\0\0\x01"]),
        ("empty", vec![b""]),
    ] {
        let segments: Vec<_> = segments.iter().map(|s| (0xee, s.to_vec())).collect();
        files.push(dir.write(&format!("{name}.jpg"), &jpeg_with(&segments)));
    }
    let out = check_session(&files, "-all");
    // (the short segments still have the values that fit)
    for (value, count) in [
        ("\"APP14:DCTEncodeVersion\": 100", 5),
        ("\"APP14:APP14Flags1\": \"[1], [15]\"", 1),
        ("\"APP14:ColorTransform\": \"YCCK\"", 2),
    ] {
        assert_eq!(out.matches(value).count(), count, "{value}: {out}");
    }
    // the segment as a block, only when it is asked for by name
    assert!(!out.contains("APP14:Adobe\""), "{out}");
    // (the last three files have no Adobe segment)
    let adobe = &files[..9];
    let out = check_session(adobe, "-APP14:Adobe");
    assert_eq!(out.matches("\"APP14:Adobe\": \"(Binary data").count(), 9);
}
