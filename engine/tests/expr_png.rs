//! The strings of PNG.pm's tables that need a hand port, against Perl
//! through tests/perl/expr_eval.pl (as engine/tests/expr_fujifilm.rs does).
//! The ones that change the reader or a package variable are checked on whole
//! files, in engine/src/png_tests.rs.

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

/// `text` on each value.
fn check_strings(kind: &'static str, text: &'static str, values: &[Value]) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub: "Image::ExifTool::GetValue",
            text,
            vars: json!({ "$val": v }),
            members: json!({}),
            runs: true,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn bytes(hex: &str) -> Value {
    json!({ "bytes": hex })
}

#[test]
fn gamma_matches_perl() {
    let text = r#"my $a=unpack("N",$val);$a ? int(1e9/$a+0.5)/1e4 : $val"#;
    let values = ["0000b18f", "000186a0", "00000001", "ffffffff", "00000000"].map(bytes);
    check_strings("ValueConv", text, &values);
    check_strings("ValueConv", text, &["0000b1", "", "0000b18f00"].map(bytes));
}

#[test]
fn image_offsets_match_perl() {
    let text = r#"
            my @a = unpack("NNC",$val);
            $a[2] = ($a[2] ? "microns" : "pixels");
            return "$a[0], $a[1] ($a[2])";
        "#;
    let values = [
        "000000010000000201",
        "ffffffff0000000000",
        "0000000100000002",
    ];
    check_strings("ValueConv", text, &values.map(bytes));
    // (Perl warns)
    check_strings("ValueConv", text, &["00000001", "000001", ""].map(bytes));
}

#[test]
fn suggested_palettes_match_perl() {
    let values = [
        json!({ "scalar_ref": "name\0data\0more" }),
        json!({ "scalar_ref": "name" }),
        json!({ "scalar_ref": "" }),
    ];
    check_strings("PrintConv", r#"split("\0",$$val,1)"#, &values);
}

#[test]
fn dates_match_perl() {
    let text = "require Image::ExifTool::XMP; Image::ExifTool::XMP::ConvertXMPDate($val)";
    let dates = [
        json!("2018-02-03T04:05:06-08:00"),
        json!("2018-02-03 04:05"),
        json!("2018-02"),
        json!("Feb 3 2018"),
        json!(""),
    ];
    check_strings("ValueConv", text, &dates);
}
