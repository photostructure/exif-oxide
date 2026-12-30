//! Ported ExifTool helper subs against the same subs in vendored ExifTool,
//! called through `tools/perl-differential/call-harness.pl`: each case is
//! one harness request, and the Rust port must return what Perl returned
//! (value for value, undef for undef, the same die).

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use exif_oxide_engine::exiftool;
use exif_oxide_engine::makernotes;
use exif_oxide_engine::perl::{PerlError, PerlHash, Scalar};
use serde_json::{json, Value};

struct Harness {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    id: u64,
}

impl Harness {
    fn start() -> Harness {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let mut child = Command::new("perl")
            .arg(repo.join("tools/perl-differential/call-harness.pl"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("call-harness.pl");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Harness {
            _child: child,
            stdin,
            stdout,
            id: 0,
        }
    }

    /// One request; the response object.
    fn call(&mut self, mut request: Value) -> Value {
        self.id += 1;
        request["id"] = json!(self.id);
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert!(response.get("error").is_none(), "harness error: {response}");
        response
    }
}

/// A harness value as a Perl value.
fn decode(v: &Value) -> Scalar {
    match v {
        Value::Null => Scalar::Undef,
        Value::String(s) => Scalar::Str(s.as_bytes().to_vec()),
        Value::Object(o) => {
            if let Some(Value::String(i)) = o.get("iv") {
                return Scalar::Int(i.parse().unwrap());
            }
            if let Some(Value::String(f)) = o.get("nv") {
                return Scalar::Float(f.parse().unwrap());
            }
            if let Some(Value::String(h)) = o.get("bytes") {
                return Scalar::Str(
                    (0..h.len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
                        .collect(),
                );
            }
            if let Some(s) = o.get("str") {
                return decode(s);
            }
            panic!("undecoded {v}")
        }
        other => panic!("undecoded {other}"),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Same value, as Perl prints it: undef against undef, else the string.
fn assert_same(rust: &Scalar, perl: &Value, what: &str) {
    let perl = decode(perl);
    assert_eq!(
        rust.is_defined(),
        perl.is_defined(),
        "{what}: defined? rust {rust:?} perl {perl:?}"
    );
    assert_eq!(rust.to_bytes(), perl.to_bytes(), "{what}");
}

fn new_reader(order: &[u8]) -> exif_oxide_engine::reader::ExifTool {
    let mut et = exiftool::new().unwrap();
    exiftool::set_byte_order(&mut et, order);
    et
}

#[test]
fn read_value_and_data_access_match_perl() {
    let mut h = Harness::start();
    let data = b"\x01\x00\x02\x00\x03\x00\x04\x00\xb4\x00\x00\x00\x01\x00\x00\x00abc\0def\x00\x00\x00\x00\x00\x00\x00\x00";
    // (format, offset, count (None = undef), size (None = undef))
    let cases: &[(&str, i64, Option<i64>, Option<i64>)] = &[
        ("int16u", 0, Some(3), None),
        ("int16s", 2, Some(1), None),
        ("int32u", 8, Some(2), None),
        ("int8u", 16, None, Some(4)),
        ("rational64u", 8, Some(1), None),
        ("rational64s", 24, Some(1), None),
        ("rational32u", 0, Some(2), None),
        ("string", 16, Some(8), None),
        ("undef", 16, Some(4), None),
        ("int16u", 0, Some(0), None),
        ("int32u", 30, Some(2), None),
        ("int32u", 0, None, Some(3)),
        ("float", 0, Some(1), None),
        ("double", 8, Some(1), None),
        ("fixed16s", 0, Some(3), None),
        ("fixed16u", 8, Some(2), None),
        ("fixed32s", 0, Some(2), None),
        ("fixed32u", 8, Some(1), None),
        ("fixed64s", 0, Some(2), None),
        ("int64u", 0, Some(2), None),
        ("int64s", 8, Some(1), None),
        ("int16uRev", 0, Some(3), None),
        ("int32uRev", 8, Some(2), None),
        ("int64u", 28, Some(1), None),
    ];
    for order in [&b"II"[..], b"MM"] {
        let et = new_reader(order);
        for &(format, offset, count, size) in cases {
            let resp = h.call(json!({
                "sub": "Image::ExifTool::ReadValue",
                "args": [{"scalar_ref": {"bytes": hex(data)}}, offset, format, count, size],
                "byte_order": std::str::from_utf8(order).unwrap(),
            }));
            let (rust, _) =
                exiftool::read_value(&et, data, offset, format.as_bytes(), count, size, false)
                    .unwrap();
            assert_same(
                &rust,
                &resp["result"],
                &format!("ReadValue {format} @{offset} {count:?} {size:?} {order:?}"),
            );
        }
        // Get16s past the end (DoUnpack: undef, no die)
        for pos in [31, 32, 33] {
            let resp = h.call(json!({
                "sub": "Image::ExifTool::Get16s",
                "args": [{"scalar_ref": {"bytes": hex(data)}}, pos],
                "byte_order": std::str::from_utf8(order).unwrap(),
            }));
            assert!(resp.get("die").is_none(), "Get16s {pos} died in Perl");
            assert_same(
                &exiftool::get16s(&et, data, pos).unwrap(),
                &resp["result"],
                &format!("Get16s {pos}"),
            );
        }
        // Get16u at the end, past the end, and beyond (dies)
        for pos in [30, 31, 32, 33] {
            let resp = h.call(json!({
                "sub": "Image::ExifTool::Get16u",
                "args": [{"scalar_ref": {"bytes": hex(data)}}, pos],
                "byte_order": std::str::from_utf8(order).unwrap(),
            }));
            match exiftool::get16u(&et, data, pos) {
                Ok(v) => assert_same(&v, &resp["result"], &format!("Get16u {pos}")),
                Err(PerlError::Die(msg)) => {
                    let perl = resp["die"].as_str().expect("Perl died too");
                    assert!(perl.starts_with(&msg), "Get16u {pos}: {perl} vs {msg}");
                }
                Err(e) => panic!("Get16u {pos}: {e}"),
            }
        }
    }
}

#[test]
fn file_name_and_type_helpers_match_perl() {
    let mut h = Harness::start();
    for name in [
        "x.cr2",
        "dir/x.JPG",
        "a.b.tif",
        "x.xyz",
        "noext",
        "x.jpeg",
        "x.CR3",
    ] {
        let resp = h.call(
            json!({"sub": "Image::ExifTool::GetFileType", "args": [name], "context": "list"}),
        );
        let perl: Vec<String> = resp["result"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let rust: Vec<String> = exiftool::get_file_type_list(name.as_bytes())
            .iter()
            .map(|t| String::from_utf8_lossy(t).into_owned())
            .collect();
        assert_eq!(rust, perl, "GetFileType {name}");
        let resp = h.call(json!({"sub": "Image::ExifTool::GetFileExtension", "args": [name]}));
        let rust = exiftool::get_file_extension(name.as_bytes()).map_or(Scalar::Undef, Scalar::Str);
        assert_same(&rust, &resp["result"], &format!("GetFileExtension {name}"));
    }
    for path in [
        "t/images/Canon.jpg",
        "Canon.jpg",
        "/abs/dir/",
        "/x",
        "a//b//",
        "/",
    ] {
        let resp = h.call(
            json!({"sub": "Image::ExifTool::SplitFileName", "args": [path], "context": "list"}),
        );
        let (dir, name) = exiftool::split_file_name(path.as_bytes());
        let perl = resp["result"].as_array().unwrap();
        assert_same(
            &Scalar::Str(dir),
            &perl[0],
            &format!("SplitFileName dir {path}"),
        );
        assert_same(
            &Scalar::Str(name),
            &perl[1],
            &format!("SplitFileName name {path}"),
        );
    }
}

#[test]
fn small_helpers_match_perl() {
    let mut h = Harness::start();
    for name in ["0x0001", "a-b_c d", "x", "9abc", "-dash", "lower"] {
        let resp = h.call(json!({"sub": "Image::ExifTool::MakeTagName", "args": [name]}));
        assert_same(
            &Scalar::Str(exiftool::make_tag_name(name.as_bytes())),
            &resp["result"],
            name,
        );
    }
    for marker in [0xe1, 0xd3, 0xc0, 0xda, 0x02, 0xef, 0xf7] {
        let resp = h.call(json!({"sub": "Image::ExifTool::JpegMarkerName", "args": [marker]}));
        assert_same(
            &Scalar::Str(exiftool::jpeg_marker_name(marker)),
            &resp["result"],
            &format!("marker {marker:#x}"),
        );
    }
    for v in ["12", "-3", "+4", "1.5", "", "12\n", "x1"] {
        let resp = h.call(json!({"sub": "Image::ExifTool::IsInt", "args": [v]}));
        let perl = decode(&resp["result"]).is_true();
        assert_eq!(exiftool::is_int(v.as_bytes()), perl, "IsInt {v:?}");
    }
    for key in ["Make", "Make (1)", "Warning (12)"] {
        let resp = h.call(json!({"sub": "Image::ExifTool::GetTagName", "args": [key]}));
        assert_same(
            &Scalar::Str(exiftool::get_tag_name(key.as_bytes())),
            &resp["result"],
            key,
        );
    }
    let et = new_reader(b"II");
    for w in [
        "syntax error at (eval 80) line 1, at EOF\n",
        "plain\n  ",
        "no at-sign",
    ] {
        let resp = h.call(json!({"sub": "Image::ExifTool::CleanWarning", "args": [w]}));
        let rust =
            exiftool::clean_warning(&et, Some(w.as_bytes())).map_or(Scalar::Undef, Scalar::Str);
        assert_same(&rust, &resp["result"], w);
    }
    let mut lookup = PerlHash::new();
    lookup.insert(b"0".to_vec(), Scalar::from("Zero"));
    lookup.insert(b"33".to_vec(), Scalar::from("ThirtyThree"));
    for (vals, bits) in [
        ("5", None),
        ("0", None),
        ("1 2", Some(16)),
        ("3 2", Some(32)),
        ("4294967295", None),
    ] {
        for with_lookup in [false, true] {
            let lk = if with_lookup {
                json!({"hash": [["0", "Zero"], ["33", "ThirtyThree"]]})
            } else {
                Value::Null
            };
            let resp =
                h.call(json!({"sub": "Image::ExifTool::DecodeBits", "args": [vals, lk, bits]}));
            let lookup = if with_lookup {
                Scalar::new_hash(lookup.clone())
            } else {
                Scalar::Undef
            };
            let rust = exiftool::decode_bits(
                &Scalar::from(vals),
                &lookup,
                &bits.map_or(Scalar::Undef, Scalar::Int),
                &mut |w| panic!("DecodeBits warned: {w}"),
            )
            .unwrap();
            assert_same(
                &rust,
                &resp["result"],
                &format!("DecodeBits {vals} {bits:?} {with_lookup}"),
            );
        }
    }
}

#[test]
fn maker_note_offsets_match_perl() {
    let mut h = Harness::start();
    let mut check = |make: &str, model: &str, file_type: &str, tiff_type: &str, camer: &str| {
        let what = format!("{make}, {model}, {file_type}, {tiff_type}, {camer}");
        let members = [
            ("Make", make),
            ("Model", model),
            ("FILE_TYPE", file_type),
            ("TIFF_TYPE", tiff_type),
            ("OlympusCAMER", camer),
        ];
        let mut et = exiftool::new().unwrap();
        let mut perl_members = json!({});
        for (name, value) in members {
            et.set_member(name.as_bytes(), Scalar::from(value));
            perl_members[name] = json!(value);
        }
        let resp = h.call(json!({
            "sub": "Image::ExifTool::MakerNotes::GetMakerNoteOffset",
            "args": [{"object": "Image::ExifTool"}],
            "context": "list",
            "members": perl_members,
        }));
        let (relative, offsets) = makernotes::get_maker_note_offset(&et).unwrap();
        let perl = resp["result"].as_array().unwrap();
        assert_same(
            &relative.map_or(Scalar::Undef, Scalar::Int),
            &perl[0],
            &what,
        );
        let perl_offsets: Vec<i64> = perl[1..].iter().map(|v| decode(v).to_iv()).collect();
        assert_eq!(offsets, perl_offsets, "{what}");
    };
    // each branch, and names near the edges of its patterns
    let models: &[(&str, &[&str])] = &[
        (
            "Canon",
            &[
                "Canon EOS DIGITAL REBEL",
                "Canon EOS 20D",
                "Canon EOS 350D DIGITAL",
                "Canon EOS REBEL XT",
                "Canon PowerShot S110",
                "Canon FV M30",
                "Canon OPTURA50",
                "Canon IXY DIGITAL 600",
                "Canon EOS 20Da",
            ],
        ),
        ("CASIO COMPUTER CO.,LTD.", &["EX-Z35"]),
        ("General Imaging Co.", &["A1030"]),
        ("GENERAL IMAGING CO.", &["J1455"]),
        ("GEDSC IMAGING CORP.", &["E1486 TW"]),
        ("KYOCERA", &["FC-M400R"]),
        (
            "Leica Camera AG",
            &[
                "S2",
                "S2-P",
                "LEICA M MONOCHROM (Typ 246)",
                "LEICA M (Typ 240)",
                "R9 - Digital Back DMR",
                "M8 Digital Camera",
                "M82",
                "M9",
            ],
        ),
        ("LEICA CAMERA AG", &["S2"]),
        (
            "OLYMPUS IMAGING CORP.",
            &[
                "E-1",
                "E-300",
                "E-330",
                "E-3",
                "C-1Z",
                "C-1",
                "C-1ZZ",
                "C2500L",
                "E-10",
                "u10D,S300D,u300D",
                "u1000/S1000",
            ],
        ),
        ("Panasonic", &["DMC-FZ20"]),
        ("PanasonicX", &[""]),
        ("JVC", &["GC-FM2"]),
        (
            "SONY",
            &[
                "DSLR-A100",
                "SLT-A33",
                "SLT-A55V",
                "SLT-A55",
                "NEX-5",
                "NEX-5N",
                "NEX-VG10E",
                "DSC-P8",
            ],
        ),
        ("Sony", &["DSC-P8"]),
        ("SAMSUNG", &["EK-GN120", "NX200"]),
        ("FUJIFILM", &["FinePix A345"]),
        ("FUJIFILM Corporation", &[""]),
        ("TOSHIBA", &["PDR-M700"]),
        ("PENTAX Corporation", &["PENTAX K10D"]),
        ("Asahi Optical Co.,Ltd.", &["PENTAX Optio 330"]),
        ("KONICA MINOLTA", &["DiMAGE Z2"]),
        ("Minolta Co., Ltd.", &["DiMAGE X20"]),
        ("MINOLTA", &[""]),
        ("", &[""]),
    ];
    for (make, models) in models {
        for model in *models {
            for (file_type, tiff_type) in [("JPEG", "APP1"), ("TIFF", "SRW"), ("MOV", "")] {
                check(make, model, file_type, tiff_type, "");
            }
        }
    }
    check("CASIO", "", "RIFF", "", "");
    check("SONY", "DSC-P8", "JPEG", "APP1", "1");
}

/// Subs an expression calls through `Reader::call`, against the same calls
/// through the harness.
#[test]
fn reader_calls_match_perl() {
    use exif_oxide_engine::expr::{Context, Reader};
    let mut h = Harness::start();
    let mut et = exiftool::new().unwrap();
    let rust = et
        .call(
            "Image::ExifTool::ConvertFileName",
            &[Scalar::from("a/b.jpg")],
            Context::Scalar,
        )
        .unwrap();
    let resp = h.call(json!({"sub": "Image::ExifTool::ConvertFileName", "args": [{"object": "Image::ExifTool"}, "a/b.jpg"]}));
    assert_same(&rust[0], &resp["result"], "ConvertFileName");

    // GetGroup in list context, with no family and with family -1, for a
    // tag key with a dynamic group 1 and for a copy
    let table = exiftool::get_tag_table(b"Image::ExifTool::Exif::Main")
        .unwrap()
        .unwrap();
    let make_info = exif_oxide_engine::reader::hget(&table, b"271");
    for (key, g1, family) in [("Make", Some("IFD1"), None), ("Make (1)", None, Some(-1))] {
        let mut ti = PerlHash::new();
        ti.insert(key.as_bytes().to_vec(), make_info.clone());
        et.set_member(b"TAG_INFO", Scalar::new_hash(ti));
        let mut ex = PerlHash::new();
        let mut members = json!({"TAG_INFO": {"hash": [[key, {"tag_info": {"table": "Image::ExifTool::Exif::Main", "id": "271", "name": "Make"}}]]}});
        if let Some(g1) = g1 {
            let mut e = PerlHash::new();
            e.insert(b"G1".to_vec(), Scalar::from(g1));
            ex.insert(key.as_bytes().to_vec(), Scalar::new_hash(e));
            members["TAG_EXTRA"] = json!({"hash": [[key, {"hash": [["G1", g1]]}]]});
        }
        et.set_member(b"TAG_EXTRA", Scalar::new_hash(ex));
        let mut args = vec![Scalar::from(key)];
        let mut perl_args = vec![json!({"object": "Image::ExifTool"}), json!(key)];
        if let Some(f) = family {
            args.push(Scalar::Int(f));
            perl_args.push(json!(f));
        }
        let rust = et
            .call("Image::ExifTool::GetGroup", &args, Context::List)
            .unwrap();
        let resp = h.call(json!({"sub": "Image::ExifTool::GetGroup", "args": perl_args, "context": "list", "members": members}));
        let perl = resp["result"].as_array().unwrap();
        assert_eq!(rust.len(), perl.len(), "GetGroup {key}");
        for (r, p) in rust.iter().zip(perl) {
            assert_same(r, p, &format!("GetGroup {key}"));
        }
    }
}

/// ExtractBinary keeps the offset and length it was given: `$$self{...} =
/// $offset` and `"Binary data $length bytes"` use a string as a string, so
/// zero-padded digits (an ASCII tag value) stay as they are.
#[test]
fn extract_binary_keeps_string_offsets_like_perl() {
    use exif_oxide_engine::expr::{Context, Reader};
    let mut h = Harness::start();
    for sub in [
        "Image::ExifTool::ExtractBinary",
        "Image::ExifTool::Exif::ExtractImage",
    ] {
        let mut et = exiftool::new().unwrap();
        et.set_member(b"FILE_TYPE", Scalar::from("JPEG"));
        let args = ["0100", "020", "PreviewImage"];
        let rust = et
            .call(sub, &args.map(Scalar::from), Context::Scalar)
            .unwrap();
        let resp = h.call(json!({
            "sub": sub,
            "args": [{"object": "Image::ExifTool"}, args[0], args[1], args[2]],
            "members": {"FILE_TYPE": "JPEG"},
        }));
        // ("Binary data 020 bytes", or a reference to it from ExtractImage)
        let bytes = |v: &Scalar| match v {
            Scalar::ScalarRef(r) => r.borrow().to_bytes().into_owned(),
            v => v.to_bytes().into_owned(),
        };
        let perl = resp["result"].get("scalar_ref").unwrap_or(&resp["result"]);
        assert_same(&Scalar::Str(bytes(&rust[0])), perl, sub);
        for member in ["PreviewImageStart", "PreviewImageLength"] {
            let perl = resp["reader_changes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["member"] == member)
                .expect("ExtractBinary sets the member");
            assert_same(
                &et.member(member.as_bytes()),
                &perl["after"],
                &format!("{sub} {member}"),
            );
        }
    }
}
