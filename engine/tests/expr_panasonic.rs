//! The strings of Panasonic.pm's and PanasonicRaw.pm's tables, both those that
//! need a hand port and those the evaluator runs, against Perl through
//! tests/perl/expr_eval.pl (as engine/tests/expr_fujifilm.rs does), and
//! WhiteBalanceConv through tools/perl-differential/call-harness.pl. The
//! anonymous subs are compared in whole files (engine/src/panasonic_tests.rs).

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

/// `text` on each value with these reader members; `runs` is false where the
/// engine answers Unsupported.
fn check_with(
    kind: &'static str,
    text: &'static str,
    members: &Value,
    values: &[Value],
    runs: bool,
) {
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
            members: members.clone(),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check_strings(kind: &'static str, text: &'static str, values: &[Value]) {
    check_with(kind, text, &json!({}), values, true);
}

#[test]
fn af_point_position_matches_perl() {
    let text = r#"
            return 'none' if $val eq '16777216 16777216';
            return 'n/a' if $val =~ /^4194303\.9/;
            my @a = split ' ', $val;
            sprintf("%.2g %.2g",@a);
        "#;
    let values = [
        json!("0.5 0.5"),
        json!("0.4990234375 0.126"),
        json!("0 1"),
        json!("16777216 16777216"),
        json!("16777216 0"),
        json!("4194303.999 4194303.999"),
        json!("inf 0.5"),
    ];
    check_strings("PrintConv", text, &values);
    // Perl warns of the missing or redundant argument, or of the text
    let odd = [
        json!("0.5"),
        json!("0.1 0.2 0.3"),
        json!("undef undef"),
        json!(""),
        Value::Null,
    ];
    check_with("PrintConv", text, &json!({}), &odd, false);
}

#[test]
fn lens_type_model_matches_perl() {
    let raw = r"
            return undef unless $val;
            require Image::ExifTool::Olympus; # (to load Composite LensID)
            return $val;
        ";
    let values = [iv(0), iv(4128), json!("0"), json!("1 2"), Value::Null];
    check_strings("RawConv", raw, &values);
    let text = r#"$_=sprintf("%.4x",$val); s/(..)(..)/$2 $1/; $_"#;
    let values = [iv(1), iv(0x1020), iv(0xffff), iv(0x12345), Value::Null];
    check_strings("ValueConv", text, &values);
    check_with("ValueConv", text, &json!({}), &[json!("1 2")], false);
}

#[test]
fn internal_serial_numbers_match_perl() {
    // Panasonic::Main, then Panasonic::Leica5
    let main = r#"
            return $val unless $val=~/^([A-Z][0-9A-Z]{2})(\d{2})(\d{2})(\d{2})(\d{4})/;
            my $yr = $2 + ($2 < 70 ? 2000 : 1900);
            return "($1) $yr:$3:$4 no. $5";
        "#;
    let leica = r#"
            return $val unless $val=~/^(.{3})(\d{2})(\d{2})(\d{2})(\d{4})/;
            my $yr = $2 + ($2 < 70 ? 2000 : 1900);
            return "($1) $yr:$3:$4 no. $5";
        "#;
    let values = [
        json!("F471309040085"),
        json!("f471309040085"),
        json!("F47690904008500"),
        json!("F47700904008500"),
        json!("F4\n1309040085"),
        json!("F47130904008"),
        json!(""),
        iv(1_231_309_040_085),
        Value::Null,
    ];
    check_strings("PrintConv", main, &values);
    check_strings("PrintConv", leica, &values);
}

#[test]
fn preview_image_matches_perl() {
    let text = r"
            return \$val if $val =~ /^Binary/;
            return \$val if $val =~ /^\xff\xd8\xff/;
            $$self{PreviewError} = 1 unless $val eq 'none';
            return undef;
        ";
    let values = [
        json!("Binary data 12 bytes"),
        bytes(b"\xff\xd8\xff\xdb"),
        bytes(b"\xff\xd8"),
        json!("none"),
        json!(""),
        Value::Null,
    ];
    check_strings("RawConv", text, &values);
}

#[test]
fn evaluator_strings_match_perl() {
    let tenths = [iv(25), iv(-3), iv(0)];
    let texts: &[(&str, &str, &[Value])] = &[
        (
            "ValueConv",
            r#"$val=~/[\0-\x2f]/ ? join(" ",unpack("C*",$val)) : $val"#,
            &[json!("0125"), bytes(b"\0\x01\x02\x05"), json!("1.0")],
        ),
        (
            "PrintConv",
            r#"$val eq "9999:99:99 00:00:00" ? "(not set)" : $val"#,
            &[
                json!("9999:99:99 00:00:00"),
                json!("0001:02:03 00:00:00"),
                json!(""),
            ],
        ),
        (
            "PrintConv",
            r#"$val == 65535 ? "n/a" : $val"#,
            &[iv(65535), iv(3)],
        ),
        (
            "RawConv",
            "$val==65535 ? undef : $val",
            &[iv(65535), iv(1013)],
        ),
        ("ValueConv", "$val / 100", &[iv(123), iv(0)]),
        ("ValueConv", "$val / 10", &tenths),
        ("ValueConv", "-$val / 10", &tenths),
        ("PrintConv", r#"sprintf("%.1f kPa",$val)"#, &[nv("101.3")]),
        (
            "RawConv",
            "$val > 0xfffffff0 ? undef : $val",
            &[iv(100), iv(0xffff_ffff), iv(0xffff_fff0)],
        ),
        (
            "PrintConv",
            r#"$val =~ /^4194303\.9/ ? "n/a" : $val"#,
            &[json!("4194303.999 4194303.999"), json!("0.1 0.2")],
        ),
        ("PrintConv", r#"sprintf("%.7d", $val)"#, &[iv(3_106_091)]),
        (
            "ValueConv",
            r#"($val >> 2) . " " . ($val & 0x3)"#,
            &[iv(0), iv(27), iv(0xffff_ffff)],
        ),
        (
            "ValueConv",
            r#"(($val >> 2) & 0xffff) . " " . ($val & 0x3)"#,
            &[iv(0), iv(27), iv(0xffff_ffff)],
        ),
        ("PrintConv", r#"sprintf("%.2f", $val)"#, &[nv("-1.005")]),
        ("PrintConv", r#"sprintf("%.1f", $val)"#, &[nv("2.25")]),
        ("PrintConv", r#""$val C""#, &[iv(25)]),
        ("ValueConv", "$val / 1e5", &[iv(-123_456)]),
        (
            "RawConv",
            r"$val =~ /^\0/ ? undef : $val",
            &[bytes(b"\0\x01"), bytes(b"\x20\x13\0")],
        ),
        (
            "ValueConv",
            r#"sprintf("%s:%s:%s %s:%s:%s.%s", unpack "H4H2H2H2H2H2H2", $val)"#,
            &[bytes(b"\x20\x13\x09\x04\x12\x34\x56\x78")],
        ),
        ("ValueConv", "$val / 1000", &[iv(1234)]),
        (
            "PrintConv",
            r#"$val < 65535 ? "$val m" : "inf""#,
            &[nv("1.5"), nv("65.535"), iv(65535)],
        ),
        ("RawConv", "$val ? $val : undef", &[iv(0), iv(46)]),
        ("PrintConv", r#"sprintf("%.1f mm",$val)"#, &[iv(24)]),
        (
            "PrintConv",
            r#"sprintf("%.10d",$val)"#,
            &[iv(12), iv(0xffff_ffff)],
        ),
    ];
    for (kind, text, values) in texts {
        check_strings(kind, text, values);
    }
    let faces = json!({"NumFacePositions": iv(1), "FacesRecognized": iv(2)});
    for text in [
        "$$self{NumFacePositions} = $val",
        "$$self{NumFacePositions} < 1 ? undef : $val",
        "$$self{NumFacePositions} < 2 ? undef : $val",
        "$$self{FacesRecognized} = $val",
        "$$self{FacesRecognized} < 2 ? undef : $val",
        "$$self{FacesRecognized} < 3 ? undef : $val",
    ] {
        check_with("RawConv", text, &faces, &[iv(3), json!("1 2 3 4")], true);
    }
}

#[test]
fn raw_strings_match_perl() {
    let texts: &[(&'static str, &'static str, &[Value])] = &[
        (
            "ValueConv",
            "$val / ($val >= 1024 ? 1024 : ($val >= 256 ? 256 : 100))",
            &[iv(100), iv(300), iv(2048)],
        ),
        (
            "ValueConv",
            r"length($val) > 32 ? \$val : $val",
            &[json!("1 2"), json!("100000 200000 300000 400000 500000")],
        ),
        (
            "RawConv",
            r"$val =~ s/\s+$//; $val",
            &[json!("Someone  \n")],
        ),
        ("ValueConv", "$val / 32768", &[iv(-1234), iv(32767)]),
        (
            "ValueConv",
            "1 / (1 + $val/32768)",
            &[iv(0), iv(-1234), iv(-32768)],
        ),
        ("ValueConv", "2 ** ($val / 512)", &[iv(1024), iv(1337)]),
        (
            "ValueConv",
            "abs($val/256)<100 ? 2**(-$val/256) : 0",
            &[iv(1536), iv(-300), iv(25600)],
        ),
        ("RawConv", "$val || undef", &[iv(0), iv(2)]),
    ];
    for (kind, text, values) in texts {
        check_strings(kind, text, values);
    }
}

#[test]
fn white_balance_conv_matches_perl() {
    let cases: Vec<HarnessCase> = [
        json!([iv(0)]),
        json!([iv(0x8000)]),
        json!([iv(0x8001)]),
        json!([iv(0x95e0), null]),
        json!(["38368"]),
        json!([null]),
        // text, and the inverse conversion
        json!(["1 2"]),
        json!(["5600 Kelvin", iv(1)]),
    ]
    .into_iter()
    .map(|args| case("Image::ExifTool::Panasonic::WhiteBalanceConv", args))
    .collect();
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 2);
}
