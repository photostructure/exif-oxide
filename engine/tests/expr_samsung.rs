//! The strings of Samsung.pm's tables, both those that need a hand port and
//! those the evaluator runs, against Perl through tests/perl/expr_eval.pl (as
//! engine/tests/expr_panasonic.rs does), and Crypt through
//! tools/perl-differential/call-harness.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use harness::{check, HarnessCase};
use serde_json::{json, Value};
use support::{check_expr_cases, hex_encode, ExprCase};

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn bytes(b: &[u8]) -> Value {
    json!({ "bytes": hex_encode(b) })
}

/// `text` on each value with these site variables and reader members;
/// `runs` is false where the engine answers Unsupported.
fn check_with(kind: &'static str, text: &'static str, vars: &[Value], members: &Value, runs: bool) {
    let cases: Vec<ExprCase> = vars
        .iter()
        .map(|vars| ExprCase {
            kind,
            sub: match kind {
                "RawConv" => "Image::ExifTool::FoundTag",
                "Condition" => "Image::ExifTool::GetTagInfo",
                "Hook" => "Image::ExifTool::ProcessBinaryData",
                _ => "Image::ExifTool::GetValue",
            },
            text,
            vars: vars.clone(),
            members: members.clone(),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check_strings(kind: &'static str, text: &'static str, values: &[Value]) {
    let vars: Vec<Value> = values.iter().map(|v| json!({ "$val": v })).collect();
    check_with(kind, text, &vars, &json!({}), true);
}

#[test]
fn hand_ported_strings_match_perl() {
    let names = "Seocho 2-dong\0 Seocho-gu\0\0 junk\0\0";
    let texts: &[(&'static str, &'static str, &[Value])] = &[
        (
            "ValueConv",
            r"$val=~s/\0\0.*//; $val=~s/\0 */\n/g; $val",
            &[
                json!(names),
                json!("\0\0"),
                json!("a\0b\0   c"),
                bytes(b"a\0 \xec\x84\x9c\0\0x\ny\0"),
                json!("no nulls"),
                iv(12),
                Value::Null,
            ],
        ),
        (
            "ValueConv",
            "$val=~s/ .*//; $val",
            &[
                json!("0.008 0.01"),
                json!("0.008"),
                iv(2),
                json!(""),
                Value::Null,
            ],
        ),
        (
            "RawConv",
            r#"$$self{EncryptionKey} = [ split(" ",$val) ]; $val"#,
            &[
                json!("305 72 737 456 282 307 519 724 13 505 193"),
                iv(7),
                json!(""),
                Value::Null,
            ],
        ),
    ];
    for (kind, text, values) in texts {
        check_strings(kind, text, values);
    }
}

#[test]
fn wb_rggb_levels_matches_perl() {
    let text = r#"
            my @a = split ' ', $val[0];
            my @b = split ' ', $val[1];
            $a[$_] -= $b[$_] foreach 0..$#a;
            return "@a";
        "#;
    let vars = |a: Value, b: Value| json!({ "@val": { "array": [a, b] } });
    check_with(
        "ValueConv",
        text,
        &[
            vars(json!("8000 4096 4096 6000"), json!("0 128 -128 0")),
            vars(json!("8000 4096"), json!("1 2 3")),
            vars(json!(""), json!("")),
            vars(iv(5), iv(6)),
        ],
        &json!({}),
        true,
    );
    // Perl warns of the missing level, or of the text
    check_with(
        "ValueConv",
        text,
        &[
            vars(json!("8000 4096"), json!("1")),
            vars(json!("8000"), json!("undef")),
        ],
        &json!({}),
        false,
    );
}

#[test]
fn dual_shot_hook_matches_perl() {
    let text = r"
            if ($size >= 96) {
                my $tmp = substr($$dataPt, $pos, 64);
                # (have seen 0x01,0x03 and 0x07)
                if ($tmp =~ /[\x01-\x09]\0\xff\xff/g and not pos($tmp) % 4) {
                    $$self{DepthMapTagPos} = pos($tmp);
                    $varSize += $$self{DepthMapTagPos} - 32;
                }
            }
        ";
    // a marker (of `first`) at `at`, in 120 bytes read from `pos`
    let vars = |first: u8, at: usize, pos: i64, size: i64| {
        let mut data = vec![0x55; 120];
        data[at..at + 4].copy_from_slice(&[first, 0, 0xff, 0xff]);
        json!({
            "$dataPt": { "scalar_ref": bytes(&data) },
            "$pos": iv(pos),
            "$size": iv(size),
            "$varSize": iv(0),
        })
    };
    check_with(
        "Hook",
        text,
        &[
            vars(1, 0, 0, 120),
            vars(7, 28, 0, 96),
            vars(9, 60, 0, 120),
            vars(7, 61, 0, 120),
            vars(7, 64, 0, 120),
            vars(7, 64, 8, 112),
            vars(7, 30, 2, 118),
            vars(7, 29, 0, 120),
            vars(0, 28, 0, 120),
            vars(10, 28, 0, 120),
            vars(7, 28, 0, 95),
        ],
        &json!({}),
        true,
    );
}

#[test]
fn depth_map_tiff_matches_perl() {
    let text = r"
            return undef unless length ${$val[0]} == $val[1] * $val[2];
            my $tiff = MakeTiffHeader($val[1],$val[2],1,8) . ${$val[0]};
            return \$tiff;
        ";
    let vars = |data: &[u8], w: Value, h: Value| json!({ "@val": { "array": [{ "scalar_ref": bytes(data) }, w, h] } });
    check_with(
        "ValueConv",
        text,
        &[
            vars(&[9; 12], iv(4), iv(3)),
            vars(&[0xff; 300], iv(1), iv(300)),
            vars(&[9; 12], json!("4"), json!("3")),
            vars(&[9; 12], iv(5), iv(3)),
            vars(b"", iv(0), iv(3)),
        ],
        &json!({}),
        true,
    );
}

#[test]
fn evaluator_strings_match_perl() {
    let texts: &[(&'static str, &'static str, &[Value])] = &[
        (
            "PrintConv",
            r#"$val =~ /\d/ ? "$val C" : $val"#,
            &[json!("0.2"), json!("inf"), json!("undef")],
        ),
        ("ValueConv", "$val / 10", &[iv(450)]),
        ("PrintConv", r#""$val mm""#, &[iv(45)]),
        ("ValueConv", "$val - 4", &[iv(4), iv(0), iv(65535)]),
        (
            "ValueConv",
            r#"unpack("H*",$val)"#,
            &[bytes(b"\x01\xff\0"), json!("")],
        ),
    ];
    for (kind, text, values) in texts {
        check_strings(kind, text, values);
    }
    let condition = |v: &[u8]| json!({ "$valPt": { "scalar_ref": bytes(v) } });
    for (text, values) in [
        (
            r"$$valPt =~ /^[^\0]\0\0\0/",
            [&b"\x05\0\0\0rest"[..], b"Park Byeongchan"],
        ),
        (r"$$valPt =~ /^\0{4}/", [b"\0\0\0\0", b"\0\0\x01\0"]),
        (r"$$valPt =~ /^\w{5}/", [b"A12345\0", b"A1\0\0\0\0"]),
    ] {
        check_with("Condition", text, &values.map(condition), &json!({}), true);
    }
    for text in [
        r#"$$self{TIFF_TYPE} eq "SRW" and $$self{Model} ne "EK-GN120""#,
        r#"$$self{TIFF_TYPE} eq "SRW""#,
    ] {
        for (tiff_type, model) in [("SRW", "NX300"), ("SRW", "EK-GN120"), ("APP1", "NX300")] {
            let members = json!({ "TIFF_TYPE": tiff_type, "Model": model });
            check_with("Condition", text, &[json!({})], &members, true);
        }
    }
}

// Every way the tables call Crypt: a salt with and without "-", one that
// wraps the integer around, and several, for values that hold their length.
#[test]
fn crypt_matches_perl() {
    let key = json!({ "array": ["305", "72", "737", "456", "282", "307", "519", "724", "13", "505", "193"] });
    let call = |members: &Value, val: Value, format: &str, salts: &[Value]| {
        let info = json!({ "hash": [["Writable", format]] });
        let mut args = vec![json!({"object": "Image::ExifTool"}), val, info];
        args.extend_from_slice(salts);
        HarnessCase {
            sub: "Image::ExifTool::Samsung::Crypt",
            args: Value::Array(args),
            options: json!({}),
            members: members.clone(),
        }
    };
    let with_key = json!({ "EncryptionKey": key });
    let k = |val: Value, format: &str, salts: &[Value]| call(&with_key, val, format, salts);
    let minus0 = json!("-0");
    let curve = "3 1 2 3 10 20 30";
    let cases = [
        k(json!("8305 4168 4833 6456"), "int32u", &[json!("-0")]),
        k(json!("8305 4168 4833 6456"), "int32u", &[iv(-4)]),
        k(json!("1 2 3 4"), "int32u", &[iv(-8)]),
        k(json!("4294967290 2 3 4"), "int32u", &[iv(6)]),
        k(json!("2147483600 -5 3 4"), "int32s", &[iv(0)]),
        k(json!("-2147483600 -5 3 4"), "int32s", &[json!("-0")]),
        k(iv(65535), "int16u", &[iv(2)]),
        k(json!(curve), "int32u", &[iv(0), minus0.clone()]),
        k(json!(curve), "int16u", &[minus0.clone(), iv(-7), iv(-3)]),
        k(json!("0 1 2 3"), "int32u", &[iv(0), minus0.clone()]),
        k(json!("99 1 2 3"), "int32u", &[iv(0), minus0.clone()]),
        k(json!("1.5 1 2 3"), "int32u", &[iv(0), minus0.clone()]),
        k(json!(""), "int32u", &[iv(0), minus0.clone()]),
        k(json!("5"), "int32u", &[iv(0), minus0.clone()]),
        k(Value::Null, "int32u", &[iv(0)]),
        // no key, an empty key, and a format without a range
        call(&json!({}), json!("1 2"), "int32u", &[iv(0)]),
        call(
            &json!({ "EncryptionKey": { "array": [] } }),
            json!("1 2"),
            "int32u",
            &[iv(0)],
        ),
        k(json!("1 2"), "string", &[iv(0)]),
        k(json!("1 2"), "", &[iv(0)]),
        // text
        k(json!("1 undef"), "int32u", &[iv(0)]),
    ];
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 1);
}
