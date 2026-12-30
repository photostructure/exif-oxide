//! The hand ports of Minolta.pm's and Sony.pm's table strings and code
//! references against Perl, through tests/perl/expr_eval.pl (as
//! engine/tests/expr_synthetic.rs does), and a Minolta.pm sub through
//! tools/perl-differential/call-harness.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use std::path::Path;

use exif_oxide_engine::expr::{self, EvalEnv, EvalSite, Vars};
use exif_oxide_engine::perl::{PerlError, Scalar};
use exif_oxide_engine::tables::CodeRef;
use harness::{case, check, HarnessCase};
use serde_json::{json, Value};
use support::{
    argv_options, check_expr_cases, decode, hex_encode, perl_expr_results, same_value,
    strip_location, ExprCase, TestReader,
};

const GET_VALUE: &str = "Image::ExifTool::GetValue";
const FOUND_TAG: &str = "Image::ExifTool::FoundTag";

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn bytes(b: &[u8]) -> Value {
    json!({ "bytes": hex_encode(b) })
}

/// The table strings of these tables' tags, by eval site.
fn string_cases() -> Vec<ExprCase> {
    let mut cases = Vec::new();
    let mut add = |kind, text: &'static str, values: &[Value], runs| {
        for v in values {
            cases.push(ExprCase {
                kind,
                sub: if kind == "RawConv" {
                    FOUND_TAG
                } else {
                    GET_VALUE
                },
                text,
                vars: json!({"$val": v}),
                members: json!({}),
                runs,
            });
        }
    };
    let face = r#"my @v=split(" ",$val); $_*=15 foreach @v; "$v[1] $v[0] $v[3] $v[2]""#;
    let four = [json!("1 2 3 4"), json!("0 0 0 0"), json!("1 2 3 4 5")];
    add("ValueConv", face, &four, true);
    add(
        "ValueConv",
        face,
        &[json!("1 2 3"), json!(""), Value::Null],
        true,
    );
    add("ValueConv", face, &[json!("1 x 3 4")], false);
    let shift = r#"my @v=split(" ",$val); $_/=1000 foreach @v; sprintf("%.2f %.2f",$v[0],$v[1])"#;
    let two = [json!("1500 -250"), json!("0 0"), json!("5"), Value::Null];
    add("PrintConv", shift, &two, true);
    add("PrintConv", shift, &[json!("a b")], false);
    add(
        "PrintConv",
        r#"
            my @a = split ' ', $val;
            return $a[2] ? sprintf('%3dx%3d', $a[0], $a[1]) : 'n/a';
        "#,
        &[
            json!("105 98 257"),
            json!("1234 5 1"),
            json!("0 0 0"),
            json!("1 2"),
            Value::Null,
        ],
        true,
    );
    add(
        "PrintConv",
        "$val=~tr/ /./; $val",
        &[json!("1 2 3 4"), iv(12), Value::Null],
        true,
    );
    add(
        "ValueConv",
        r"$val=~s/(\d{2})(\d{2})(\d{2})(\d{2})/$4$3$2$1/; $val=~s/^0//; $val",
        &[
            json!("01020304"),
            json!("12345678"),
            json!("0123"),
            json!("x1234567890"),
            iv(12345670),
            Value::Null,
        ],
        true,
    );
    add(
        "ValueConv",
        "$val=~s/IP1.*//; $val",
        &[
            json!("123456IP1xyz"),
            json!("123456"),
            json!("IP1a\nb"),
            Value::Null,
        ],
        true,
    );
    add(
        "RawConv",
        r#"
            return \$val if $val =~ /^Binary/;
            $val = substr($val,0x20) if length($val) > 0x20;
#            return \$val if $val =~ s/^.(\xd8\xff\xdb)/\xff$1/s;
            return \$val if $val =~ s/^.(\xd8\xff[\xdb\xe1])/\xff$1/s;
            $$self{PreviewError} = 1 unless $val eq 'none' or $val eq '';
            return undef;
        "#,
        &[
            json!("none"),
            json!(""),
            json!("Binary data"),
            bytes(b"\0\xd8\xff\xdbabc"),
            bytes(&[&[0u8; 0x20][..], b"\n\xd8\xff\xe1abc"].concat()),
            bytes(&[&[0u8; 0x20][..], b"\0\xd8\xff\xe0abc"].concat()),
            bytes(&[1; 0x20]),
        ],
        true,
    );
    let sr2 = r#"
            $self->OverrideFileType($$self{TIFF_TYPE} = 'SR2') if $val eq '1 0 0 0';
            return $val;
        "#;
    add("RawConv", sr2, &[json!("0 0 0 2"), json!("4 0 0 0")], true);
    // (the replay reader has no OverrideFileType)
    add("RawConv", sr2, &[json!("1 0 0 0")], false);
    let faces = [iv(-1), iv(0), iv(3), iv(9), json!("2"), Value::Null];
    for text in [
        "$$self{FacesDetected} = ($val == -1 ? 0 : $val); $val",
        "$$self{FacesDetected} = ($val > 8 ? 0 : $val); $val",
        "$$self{FaceTest2} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
        "$$self{FaceTest8} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
    ] {
        add("RawConv", text, &faces, true);
    }
    let hidden = r#"
            my $hdOff = $val[0];
            my $reqTag = $$self{REQ_TAG_LOOKUP}{hiddendata};
            my $hDump = $self->Options('HtmlDump');
            return undef unless $reqTag or $self->Options('Validate') or $hDump;
            my $dataPt = Image::ExifTool::Sony::ReadHiddenData($self, $hdOff, $val[1]);
            if ($dataPt and $hDump) {
                my $msg = '(Sony HiddenData)';
                $msg .= ' <span class=V>(fixed)</span>' if $hdOff != $val[0];
                $self->HDump($hdOff, $val[1], $msg, undef, 0x08);
            }
            return $reqTag ? $dataPt : undef;
        "#;
    let distance = r#"
            return undef unless $val;
            return 'inf' if $val >= 255;
            return (2**($val/16-5) + 1) * $val[1] / 1000;
        "#;
    let pairs = [
        (iv(80), iv(50)),
        (iv(255), iv(50)),
        (iv(254), iv(24)),
        (iv(0), iv(50)),
        (iv(21), json!("12.5")),
    ];
    for (a, b) in &pairs {
        for (kind, sub, text) in [
            ("RawConv", FOUND_TAG, hidden),
            ("ValueConv", GET_VALUE, distance),
        ] {
            cases.push(ExprCase {
                kind,
                sub,
                text,
                vars: json!({"$val": a, "@val": {"array": [a, b]}}),
                // (ExtractInfo always sets it)
                members: json!({"REQ_TAG_LOOKUP": {"hash": []}}),
                runs: true,
            });
        }
    }
    cases
}

#[test]
fn table_strings_match_perl() {
    let failures = check_expr_cases(&string_cases());
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Call a code reference from a table for each value, in Perl (`text`
/// names it, called with `$val` and what the site passes) and through its
/// port. Returns the values the port answered Unsupported.
fn check_code(code: CodeRef, site: EvalSite, text: &'static str, values: &[Value]) -> Vec<Value> {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind: "PrintConv",
            sub: GET_VALUE,
            text,
            vars: json!({"$val": v}),
            members: json!({}),
            runs: true,
        })
        .collect();
    let none = Path::new("/nonexistent");
    let mut unsupported = Vec::new();
    for (v, perl) in values.iter().zip(perl_expr_results(&cases)) {
        assert!(perl.get("die").is_none(), "{text} {v}: {perl}");
        let val = decode(v, none).unwrap();
        let mut reader = TestReader::new(argv_options());
        reader.all_recorded = true;
        let mut env = EvalEnv {
            reader: &mut reader,
            vars: match site {
                EvalSite::Other => Vars::Other {
                    val,
                    conv: Scalar::Undef,
                },
                _ => Vars::Conv {
                    val,
                    tag: Scalar::Undef,
                    val_list: vec![],
                    prt: vec![],
                    raw: vec![],
                },
            },
        };
        let result = expr::call_code(site, &code, &mut env);
        drop(env);
        let warnings: Vec<String> = perl["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| strip_location(w.as_str().unwrap()))
            .collect();
        match &result {
            Err(PerlError::Unsupported(_)) => unsupported.push(v.clone()),
            Ok(r) => {
                let expected = decode(&perl["result"], none).unwrap();
                assert!(
                    same_value(r, &expected) && warnings == reader.warnings,
                    "{text} {v}: {r:?} {:?}; Perl {perl}",
                    reader.warnings
                );
            }
            Err(e) => panic!("{text} {v}: {e:?}; Perl {perl}"),
        }
    }
    unsupported
}

fn anon(file: &str, line: u32) -> CodeRef {
    CodeRef::Anon {
        file: file.into(),
        line,
    }
}

#[test]
fn lens_spec_matches_perl() {
    let conv = CodeRef::Named("Image::ExifTool::Sony::ConvLensSpec".into());
    let text = "require Image::ExifTool::Sony; Image::ExifTool::Sony::ConvLensSpec($val)";
    let specs: &[&[u8]] = &[
        b"\x01\x00\x18\x00\x55\x35\x56\x02",
        b"\x02\x00\x24\x00\x70\x40\x40\x08",
        b"\x00\x05\x00\x00\x00\xb0\x00\x00",
        b"\x00\x00\x50\x00\x50\x1f\x1a\x00",
        b"\0\0\0\0\0\0\0\0",
        b"short",
        b"nine byte",
    ];
    let mut values: Vec<Value> = specs.iter().map(|b| bytes(b)).collect();
    assert_eq!(
        check_code(conv.clone(), EvalSite::ValueConv, text, &values),
        Vec::<Value>::new()
    );
    // hex digits left in a focal length or f-number: Perl warns
    values = vec![
        bytes(b"\x01\x0a\x18\x00\x55\x35\x56\x02"),
        bytes(b"\x01\x00\x18\x00\x55\xff\x56\x02"),
    ];
    assert_eq!(check_code(conv, EvalSite::ValueConv, text, &values), values);
    let print = CodeRef::Named("Image::ExifTool::Sony::PrintLensSpec".into());
    let text = "require Image::ExifTool::Sony; Image::ExifTool::Sony::PrintLensSpec($val)";
    let mut values: Vec<Value> = [
        "01 18 55 3.5 5.6 02",
        "02 24 70 4 4 08",
        "00 50 50 1.4 1.4 04",
        "00 50 0 1.4 0 04",
        "42 16 50 3.5 5.6 80",
        "00 500 500 8 8 40",
        "00 100 100 2.8 2.8 e0",
        "a2 10 18 4 4 08",
        "00 0 0 0 0 00",
        "00 0 0 0 0 01",
        "00 70 18 3.5 5.6 02",
        "00 18 70 5.6 3.5 02",
        "01 02",
        "00 00",
        "1 2 3",
        "",
        "ff 18 55 3.5 5.6 ff 9",
    ]
    .iter()
    .map(|s| json!(s))
    .collect();
    values.push(Value::Null);
    assert_eq!(
        check_code(print.clone(), EvalSite::PrintConv, text, &values),
        Vec::<Value>::new()
    );
    // flags that aren't hex, and a focal length that isn't a number
    let values = [json!("zz 18 55 3.5 5.6 02"), json!("01 x 55 3.5 5.6 02")];
    assert_eq!(
        check_code(print, EvalSite::PrintConv, text, &values),
        values
    );
    // the A700's LensSpec, in the other byte order
    let values = [
        bytes(b"\x00\x01\x00\x18\x35\x55\x02\x56"),
        bytes(b"\x00\x01\x00"),
    ];
    assert_eq!(
        check_code(
            anon("Image/ExifTool/Sony.pm", 2755),
            EvalSite::ValueConv,
            "require Image::ExifTool::Sony; &{$Image::ExifTool::Sony::CameraInfo{0}{ValueConv}}($val)",
            &values
        ),
        Vec::<Value>::new()
    );
}

#[test]
fn lens_types_other_matches_perl() {
    let values = [
        0xef00, 0xefb0, 0xf028, 0xf1ff, 0xff01, 0x77b0, 0x7828, 0x7901, 0x8710, 0xbcb0, 0xbd28,
        0xbe01, 0xcc10, 0x4800, 0x4899, 0x4910, 0x4a50, 25500, 99999,
    ]
    .map(iv);
    let text = "require Image::ExifTool::Sony; \
                &{$Image::ExifTool::Sony::sonyLensTypes{OTHER}}($val, undef, undef)";
    let other = anon("Image/ExifTool/Minolta.pm", 187);
    assert_eq!(
        check_code(other, EvalSite::Other, text, &values),
        Vec::<Value>::new()
    );
}

#[test]
fn other_subs_match_perl() {
    let numbers = [iv(3), iv(-3), json!("0"), json!("7.5"), json!("400.49")];
    for (file, line, text) in [
        (
            "Image/ExifTool/Minolta.pm",
            655,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Minolta::afStatusInfo{PrintConv}{OTHER}}($val, undef, undef)",
        ),
        (
            "Image/ExifTool/Sony.pm",
            2604,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::Main{0xb04a}{PrintConv}{OTHER}}($val, undef, undef)",
        ),
        (
            "Image/ExifTool/Sony.pm",
            5166,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::CameraSettings3{2}{PrintConv}{OTHER}}($val, undef, undef)",
        ),
    ] {
        let unsupported = check_code(anon(file, line), EvalSite::Other, text, &numbers);
        assert_eq!(unsupported, Vec::<Value>::new());
    }
    let values = [
        json!("08040201 2 16 0x3"),
        json!("08040201 0 4 0x3"),
        json!("08040201 0 16 0x3"),
        json!("08040201 00 016 0x3"),
        json!("1 2 3"),
        Value::Null,
    ];
    let unsupported = check_code(
        anon("Image/ExifTool/Sony.pm", 1666),
        EvalSite::Other,
        "require Image::ExifTool::Sony; \
         &{$Image::ExifTool::Sony::Main{0x202f}{PrintConv}{OTHER}}($val, undef, undef)",
        &values,
    );
    assert_eq!(unsupported, Vec::<Value>::new());
}

#[test]
fn mrw_conversions_match_perl() {
    let values = [iv(0), iv(48), iv(60), iv(72), iv(99), Value::Null];
    let unsupported = check_code(
        anon("Image/ExifTool/MinoltaRaw.pm", 189),
        EvalSite::Other,
        "require Image::ExifTool::MinoltaRaw; \
         &{$Image::ExifTool::MinoltaRaw::RIF{6}{PrintConv}{OTHER}}($val, undef, undef)",
        &values,
    );
    assert_eq!(unsupported, Vec::<Value>::new());

    let cases: Vec<HarnessCase> = (0..=255)
        .map(iv)
        .chain([Value::Null])
        .map(|v| case("Image::ExifTool::MinoltaRaw::ConvertWBMode", json!([v])))
        .collect();
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 0);

    let cases: Vec<ExprCase> = [json!("JPEG"), json!("MRW"), Value::Null]
        .into_iter()
        .map(|file_type| ExprCase {
            kind: "RawConv",
            sub: FOUND_TAG,
            text: "$$self{MinoltaPRD} = 1 if $$self{FILE_TYPE} eq \"MRW\"; $val",
            vars: json!({"$val": "21870002"}),
            members: json!({ "FILE_TYPE": file_type }),
            runs: true,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn shutter_subs_match_perl() {
    let values = [json!("17 5 0"), json!(""), Value::Null];
    for (line, text) in [
        (
            7625,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::Tag9050a{0x20}{PrintConv}{OTHER}}($val, undef, undef)",
        ),
        (
            7902,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::Tag9050b{0x26}{PrintConv}{OTHER}}($val, undef, undef)",
        ),
        (
            8223,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::Tag9050c{0x26}{PrintConv}{OTHER}}($val, undef, undef)",
        ),
    ] {
        let other = anon("Image/ExifTool/Sony.pm", line);
        let unsupported = check_code(other, EvalSite::Other, text, &values);
        assert_eq!(unsupported, Vec::<Value>::new());
    }
}

#[test]
fn decipher_matches_perl() {
    let all: Vec<u8> = (0..=255).collect();
    let perl = perl_expr_results(&[ExprCase {
        kind: "PrintConv",
        sub: GET_VALUE,
        text: "require Image::ExifTool::Sony; \
               my $data = $val; Image::ExifTool::Sony::Decipher(\\$data); $data",
        vars: json!({"$val": bytes(&all)}),
        members: json!({}),
        runs: true,
    }]);
    let expected = decode(&perl[0]["result"], Path::new("/nonexistent")).unwrap();
    let mut data = all;
    exif_oxide_engine::sony::decipher(&mut data);
    assert_eq!(expected.to_bytes().as_ref(), data);
}

#[test]
fn decrypt_matches_perl() {
    let texts = [
        (
            0x4433_2211,
            "require Image::ExifTool::Sony; my $data = $val; \
             Image::ExifTool::Sony::Decrypt(\\$data, 0, length($data), 0x44332211); $data",
        ),
        (
            0xffff_ffff,
            "require Image::ExifTool::Sony; my $data = $val; \
             Image::ExifTool::Sony::Decrypt(\\$data, 0, length($data), 0xffffffff); $data",
        ),
    ];
    // more than the 0x7f words the pad starts with, and three bytes over
    let data: Vec<u8> = (0..1027u32).map(|n| (n * 7) as u8).collect();
    for (key, text) in texts {
        let perl = perl_expr_results(&[ExprCase {
            kind: "PrintConv",
            sub: GET_VALUE,
            text,
            vars: json!({"$val": bytes(&data)}),
            members: json!({}),
            runs: true,
        }]);
        let expected = decode(&perl[0]["result"], Path::new("/nonexistent")).unwrap();
        let mut data = data.clone();
        exif_oxide_engine::sony::decrypt(&mut data, 1027, key);
        assert_eq!(expected.to_bytes().as_ref(), data);
    }
}

/// The table strings of the enciphered tables' tags and their Hooks.
fn enciphered_string_cases() -> Vec<ExprCase> {
    let mut cases = Vec::new();
    let mut add = |kind, sub, text, vars, members, runs| {
        cases.push(ExprCase {
            kind,
            sub,
            text,
            vars,
            members,
            runs,
        });
    };
    let models = [
        "DSC-RX100",
        "Stellar",
        "ILCE-7M5",
        "ILCE-7RM6",
        "ILME-FX2",
        "ILCE-7M2",
    ];
    for text in [
        "$$self{LensMount} = $val; $$self{Model} =~ /^(DSC-|Stellar)/ ? undef : $val",
        "$$self{LensMount} = $val; $$self{Model} =~ /^DSC-/ ? undef : $val",
        "$$self{LensMount} = $val; $$self{Model} =~ /^(DSC-)/ ? undef : $val",
    ] {
        for model in models {
            let members = json!({ "Model": model });
            add(
                "RawConv",
                FOUND_TAG,
                text,
                json!({"$val": iv(2)}),
                members,
                true,
            );
        }
        add(
            "RawConv",
            FOUND_TAG,
            text,
            json!({"$val": iv(2)}),
            json!({}),
            true,
        );
    }
    for text in [
        "$varSize -= 1 if $$self{Model} =~ /^(ILCE-(7M5|7RM6))/",
        "$varSize += 4 if $$self{Model} =~ /^(ILCE-(7M5|7RM6))/",
        "$varSize -= 2 if $$self{Model} =~ /^(ILCE-(7M5|7RM6))/",
        "$varSize += 1 if $$self{Model} =~ /^(ILME-FX2|ILCE-(7M5|7RM6))/",
    ] {
        let hook = "Image::ExifTool::ProcessBinaryData";
        for model in models {
            let members = json!({ "Model": model });
            add(
                "Hook",
                hook,
                text,
                json!({"$varSize": iv(3)}),
                members,
                true,
            );
        }
        // no Model: Perl's warning goes to stderr at this site
        add(
            "Hook",
            hook,
            text,
            json!({"$varSize": iv(3)}),
            json!({}),
            false,
        );
    }
    for text in [
        "$$self{Ver9401} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
        "$$self{TempTest1}=$val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
        "$$self{TempTest2}=$val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
        "$$self{Battery2} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
        "$$self{BatteryStatus1} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
        "$$self{BatteryStatus2} = $val; $$self{OPTIONS}{Unknown}<2 ? undef : $val",
        "$$self{TagVersion} = $val; undef",
    ] {
        for v in [iv(0), iv(181)] {
            add(
                "RawConv",
                FOUND_TAG,
                text,
                json!({"$val": v}),
                json!({}),
                true,
            );
        }
    }
    let six = [&b"\x10\x05\x04\x03\x02\x01"[..], b"\0\x05\x04\x03\x02\x01"];
    let seven = b"\xe0\x07\x05\x04\x03\x02\x01";
    for (text, values, runs) in [
        (
            r#"
        my @v = unpack('vC*', $val);
        return sprintf("%.4d:%.2d:%.2d %.2d:%.2d:%.2d", @v)
    "#,
            vec![bytes(seven)],
            true,
        ),
        (
            r#"
        my @v = unpack('vC*', $val);
        return sprintf("%.4d:%.2d:%.2d %.2d:%.2d:%.2d", @v)
    "#,
            vec![bytes(&seven[..5]), json!("")],
            false,
        ),
        (
            r#"
            my @v = unpack('C*', $val);
            return undef unless $v[0] > 0;
            return sprintf("20%.2d:%.2d:%.2d %.2d:%.2d:%.2d", @v)
        "#,
            vec![bytes(six[0]), bytes(six[1]), json!("")],
            true,
        ),
        (
            r#"
            my @v = unpack('C*', $val);
            return sprintf("%.2d:%.2d", @v)
        "#,
            vec![bytes(&six[0][..2])],
            true,
        ),
        (
            r#"
            my @v = unpack('C*', $val);
            return sprintf("%.2d:%.2d", @v)
        "#,
            vec![bytes(&six[0][..1])],
            false,
        ),
    ] {
        for v in values {
            add(
                "ValueConv",
                GET_VALUE,
                text,
                json!({"$val": v}),
                json!({}),
                runs,
            );
        }
    }
    cases
}

#[test]
fn enciphered_table_strings_match_perl() {
    let failures = check_expr_cases(&enciphered_string_cases());
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn convert_white_balance_matches_perl() {
    let cases: Vec<HarnessCase> = [
        iv(0),
        iv(5),
        iv(6),
        iv(0x0180_0000),
        iv(0x0181_0000),
        iv(0x017d_0000),
        iv(0x0181_8000),
        iv(0x0a80_0000),
        iv(0xffff_ffff),
        json!("7"),
        Value::Null,
    ]
    .into_iter()
    .map(|v| case("Image::ExifTool::Minolta::ConvertWhiteBalance", json!([v])))
    .collect();
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 0);
}

#[test]
fn metering_subs_match_perl() {
    let values = [json!("106 0 255 98"), json!(""), json!("114"), Value::Null];
    let unsupported = check_code(
        anon("Image/ExifTool/Minolta.pm", 2639),
        EvalSite::ValueConv,
        "require Image::ExifTool::Sony; \
         &{$Image::ExifTool::Minolta::WBInfoA100{0x628}{ValueConv}}($val, $et)",
        &values,
    );
    assert_eq!(unsupported, Vec::<Value>::new());
    for (file, line, len, text) in [
        (
            "Image/ExifTool/Minolta.pm",
            2662,
            9600,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Minolta::WBInfoA100{0x104c}{ValueConv}}($val, $et)",
        ),
        (
            "Image/ExifTool/Sony.pm",
            3359,
            9600,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::FocusInfo{0x1110}{ValueConv}}($val, $et)",
        ),
        (
            "Image/ExifTool/Sony.pm",
            3419,
            7200,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::MoreInfo{0x107}{ValueConv}}($val, $et)",
        ),
        (
            "Image/ExifTool/Sony.pm",
            9779,
            2640,
            "require Image::ExifTool::Sony; \
             &{$Image::ExifTool::Sony::Tag940e{0x1a08}{ValueConv}}($val, $et)",
        ),
    ] {
        let values = [bytes(&vec![1; len - 1]), bytes(&vec![1; len]), Value::Null];
        let unsupported = check_code(anon(file, line), EvalSite::ValueConv, text, &values);
        assert_eq!(unsupported, Vec::<Value>::new());
    }
}
