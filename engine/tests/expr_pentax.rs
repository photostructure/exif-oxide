//! The strings of Pentax.pm's tables that need a hand port, against Perl
//! through tests/perl/expr_eval.pl (as engine/tests/expr_fujifilm.rs does),
//! and its named subs through tools/perl-differential/call-harness.pl. The
//! anonymous subs are compared in whole files (engine/src/pentax_tests.rs).

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use harness::{case, check, HarnessCase};
use serde_json::{json, Value};
use support::{check_expr_cases, hex_encode, ExprCase};

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn nv(n: &str) -> Value {
    json!({ "nv": n })
}

fn bytes(b: &[u8]) -> Value {
    json!({ "bytes": hex_encode(b) })
}

/// The ValueConv `text` on each value; `runs` is false where the engine
/// answers Unsupported.
fn check_value_conv(text: &'static str, values: &[Value], runs: bool) {
    check_conv("ValueConv", text, values, runs);
}

/// `text` on each value, as `check_value_conv`.
fn check_conv(kind: &'static str, text: &'static str, values: &[Value], runs: bool) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub: if kind == "RawConv" {
                "Image::ExifTool::FoundTag"
            } else {
                "Image::ExifTool::GetValue"
            },
            text,
            vars: json!({ "$val": v }),
            members: json!({}),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The sub on each argument list, `unsupported` of which the port doesn't
/// answer.
fn check_sub(sub: &'static str, args: &[Value], unsupported: usize) {
    let cases: Vec<HarnessCase> = args.iter().map(|a| case(sub, a.clone())).collect();
    let (failures, count) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(count, unsupported, "{sub}");
}

#[test]
fn auto_bracketing_matches_perl() {
    let text = r"
            return $val / 3 if $val < 10;
            return $val - 9.5 if $val < 20;
            return ($val - 0x1000) . '/2' if $val & 0x1000;
            return ($val - 0x2000) . '/3' if $val & 0x2000;
            return $val; # (shouldn't happen)
        ";
    let values = [
        iv(0),
        iv(1),
        iv(9),
        iv(10),
        iv(19),
        iv(20),
        iv(0x1003),
        iv(0x2002),
        iv(0x3001),
        json!("3"),
        Value::Null,
    ];
    check_value_conv(text, &values, true);
    check_value_conv(text, &[json!("1 2")], false);
}

#[test]
fn substitutions_match_perl() {
    let pairs = [json!("4928 3264"), json!("1 2 3"), iv(7), json!("")];
    let sizes = [&pairs[..], &[Value::Null]].concat();
    check_conv("PrintConv", "$_=$val;s/ /x/;$_", &sizes, true);
    check_conv("PrintConv", "$val=~s/ /x/; $val", &sizes, true);
    check_value_conv("$val=~tr/ /./; $val", &sizes, true);
    let lens = [json!("8.5mmF1.9"), json!("5-15mm F2.8 mm"), json!("")];
    check_value_conv("$val=~s/mm/mm /; $val", &lens, true);
    let compensation = "$val =~ s/ .*//; ($val - 50) / 10";
    let values = [json!("50 0"), json!("47 0"), iv(55), Value::Null];
    check_value_conv(compensation, &values, true);
    check_value_conv(compensation, &[json!("x 1"), json!("")], false);
}

#[test]
fn members_match_perl() {
    let faces = r"$val =~ / (\d+)/ and $$self{FacesDetected} = $1; $val";
    let values = [json!("16 2"), json!("255 0"), iv(3), Value::Null];
    check_conv("RawConv", faces, &values, true);
    let points = "$$self{NumCAFPoints} = ($val & 0x0f) * ($val >> 4); $val";
    let values = [iv(0), iv(0x9b), iv(0x55), json!("85"), Value::Null];
    check_conv("RawConv", points, &values, true);
    check_conv("RawConv", points, &[json!("1 2")], false);
}

#[test]
fn new_lens_data_hook_matches_perl() {
    let cases: Vec<ExprCase> = [json!({}), json!({"NewLensData": iv(0)}), {
        json!({"NewLensData": iv(1)})
    }]
    .into_iter()
    .map(|members| ExprCase {
        kind: "Hook",
        sub: "Image::ExifTool::ProcessBinaryData",
        text: "$varSize += 1 if $$self{NewLensData}",
        vars: json!({"$varSize": iv(3)}),
        members,
        runs: true,
    })
    .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn split_value_convs_match_perl() {
    let matrix = r#"join(" ",map({ $_/8192 } split(" ",$val)))"#;
    let values = [json!("11265 -3072 0"), json!("8192"), json!("")];
    let values = [&values[..], &[Value::Null]].concat();
    check_value_conv(matrix, &values, true);
    let rounded = r#"join(" ",map({sprintf("%.5f",$_)} split(" ",$val)))"#;
    let values = [json!("1.3751220703125 -0.375 0"), json!(""), Value::Null];
    check_conv("PrintConv", rounded, &values, true);
    check_conv("PrintConv", rounded, &[json!("x")], false);
    let sensor_size = r#"my @a=split(" ",$val); $_/=500 foreach @a; join(" ",@a)"#;
    let values = [json!("11850 7900"), json!("1"), json!(""), Value::Null];
    check_value_conv(sensor_size, &values, true);
    check_value_conv(sensor_size, &[json!("x")], false);
    let af_values = r#"my @a=split " ",$val;$_>32767 and $_-=65536 foreach @a;join " ",@a"#;
    let values = [
        json!("0 32767 32768 65535"),
        json!("7"),
        json!(""),
        Value::Null,
    ];
    check_value_conv(af_values, &values, true);
    check_value_conv(af_values, &[json!("1 x")], false);
}

#[test]
fn lens_types_match_perl() {
    // LensInfo2 to LensInfo4, then LensInfo5
    let model_at_2 = r#"
            my @v = split(' ',$val);
            $v[0] &= 0x0f;
            $v[1] = $v[2] * 256 + $v[3]; # (always high byte first)
            return "$v[0] $v[1]";
        "#;
    let model_at_3 = r#"
            my @v = split(' ',$val);
            $v[0] &= 0x0f;
            $v[1] = $v[3] * 256 + $v[4]; # (always high byte first)
            return "$v[0] $v[1]";
        "#;
    let values = [
        json!("131 0 0 255 40 148 71"),
        json!("8 2 1 27 9"),
        json!("255 255 255 255 255"),
    ];
    check_value_conv(model_at_2, &values, true);
    check_value_conv(model_at_3, &values, true);
    check_value_conv(model_at_2, &[json!("1 2 3"), json!("")], false);
    check_value_conv(model_at_3, &[json!("1 2 3 4"), json!("")], false);
}

#[test]
fn external_flash_guide_number_matches_perl() {
    let text = r"
            return 0 unless $val;
            $val = -3 if $val == 29;  # -3 is stored as 0x1d
            return 2**($val/16 + 4);
        ";
    let values = [iv(0), iv(29), iv(1), iv(28), iv(31), Value::Null];
    check_value_conv(text, &values, true);
}

#[test]
fn manufacture_date_matches_perl() {
    let text = r#"
            $val =~ /^(\d{4})(\d{2})(\d{2})$/ and return "$1:$2:$3";
            # Optio A10 and A20 leave "200" off the year
            $val =~ /^(\d)(\d{2})(\d{2})$/ and return "200$1:$2:$3";
            return "Unknown ($val)";
        "#;
    let values = [
        iv(20_070_419),
        iv(51_231),
        json!("20070419\n"),
        iv(1234),
        iv(0),
        json!(""),
        Value::Null,
    ];
    check_value_conv(text, &values, true);
}

#[test]
fn decode_af_points_matches_perl() {
    let mut args = Vec::new();
    for val in ["0", "255 1 128", "27 228", "3 12 48 192", "", "2"] {
        for (num, mask, bit_val) in [
            (5, 2, Value::Null),
            (27, 3, Value::Null),
            (12, 3, iv(3)),
            (0, 2, Value::Null),
        ] {
            args.push(json!([val, iv(num), iv(2), iv(mask), bit_val]));
        }
    }
    args.push(json!([null, iv(5), iv(2), iv(2)]));
    args.push(json!(["1", null, iv(2), iv(2)]));
    args.push(json!(["x", iv(5), iv(2), iv(2)]));
    check_sub("Image::ExifTool::Pentax::DecodeAFPoints", &args, 1);
}

#[test]
fn k3iii_subs_match_perl() {
    let object = json!({"object": "Image::ExifTool"});
    let list = |pairs: &[(usize, i64)], len: usize| {
        let mut values = vec![0; len];
        for (at, value) in pairs {
            values[*at] = *value;
        }
        let text: Vec<String> = values.iter().map(i64::to_string).collect();
        json!([text.join(" "), object])
    };
    let args = [
        list(&[], 101),
        list(&[(0, 1), (40, 1), (100, 3), (7, 1)], 101),
        list(&[(2, 1), (102, 1)], 104),
        json!(["", object]),
        // the values equal to a third argument
        json!(["0 1 2", object, iv(2)]),
        json!(["0 1 2", object, iv(3)]),
        json!(["0 1 2", object, iv(0)]),
    ];
    check_sub("Image::ExifTool::Pentax::AFPointNamesK3III", &args, 0);
    let args = [
        list(&[], 69),
        list(&[(3, 200), (31, 201), (35, 9), (63, 8), (68, 7)], 69),
        list(&[(3, 200), (31, 201), (59, 202)], 69),
        json!(["", object]),
        // points 28 past the last one, and further
        list(&[(3, 200), (101, 9), (128, 8)], 129),
        list(&[(129, 8)], 130),
    ];
    check_sub("Image::ExifTool::Pentax::AFPointValuesK3III", &args, 1);
    let args = [
        json!([iv(0), object]),
        json!(["", object]),
        json!(["1 2 3100 2000 5 6 20", object]),
        json!(["1 2 10 20 5 6 8 1 2 30 40 5 6 0 9 9 9", object]),
        json!(["1 2 10 20 5 6 24", object]),
        json!(["1 2 3", object]),
    ];
    check_sub("Image::ExifTool::Pentax::AFAreasK3III", &args, 0);
}

#[test]
fn pentax_ev_matches_perl() {
    let mut args: Vec<Value> = (-70..140).map(|i| json!([iv(i)])).collect();
    args.extend([
        json!([iv(0xffff_ffff)]),
        json!([iv(i64::MAX)]),
        json!([iv(i64::MIN)]),
        json!([nv("-3.5")]),
        json!([nv("5.75")]),
        json!([nv("1e20")]),
        json!([nv("-1e20")]),
        json!(["21"]),
        json!([null]),
        json!(["1 2"]),
    ]);
    check_sub("Image::ExifTool::Pentax::PentaxEv", &args, 1);
}

#[test]
fn crypt_shutter_count_matches_perl() {
    let object = json!({"object": "Image::ExifTool"});
    let date = bytes(b"\x07\xd9\x0b\x0e");
    let cases: Vec<HarnessCase> = [
        json!({"PentaxDate": date, "PentaxTime": bytes(b"\x0c\x22\x38")}),
        json!({"PentaxDate": date, "PentaxTime": bytes(b"\x0c\x22\x38\x01")}),
        json!({"PentaxDate": date, "PentaxTime": bytes(b"\x0c\x22")}),
        json!({"PentaxDate": bytes(b"\x07\xd9\x0b"), "PentaxTime": bytes(b"\x0c\x22\x38")}),
        json!({"PentaxTime": bytes(b"\x0c\x22\x38")}),
        json!({"PentaxDate": date}),
    ]
    .into_iter()
    .map(|members| HarnessCase {
        members,
        ..case(
            "Image::ExifTool::Pentax::CryptShutterCount",
            json!([iv(4_071_394_512), object]),
        )
    })
    .collect();
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 0);
}
