//! The strings of Ricoh.pm's tables that need a hand port, against Perl
//! through tests/perl/expr_eval.pl (as engine/tests/expr_fujifilm.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

/// `text` on each value; `runs` is false where the engine answers
/// Unsupported.
fn check_strings(kind: &'static str, text: &'static str, values: &[Value], runs: bool) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub: "Image::ExifTool::GetValue",
            text,
            vars: json!({ "$val": v }),
            members: json!({}),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn substitutions_match_perl() {
    for (kind, text, value) in [
        (
            "PrintConv",
            "$val=~s/^(.*)(.{8})$/($1)$2/; $val",
            "    WD0012345678",
        ),
        (
            "PrintConv",
            "$val=~s/^(.*)(.{8})$/($1)$2/; $val",
            "12345678\n",
        ),
        ("PrintConv", "$val=~s/^(.*)(.{8})$/($1)$2/; $val", "1234567"),
        ("ValueConv", "$val =~ s/ *$//; $val", "RICOH  a  "),
        ("ValueConv", "$val =~ s/ *$//; $val", "RICOH  \n"),
        ("ValueConv", r"$val=~s/\s*:.*//; $val", "RL2 :V01020300:a"),
        ("ValueConv", r"$val=~s/\s*:.*//; $val", ":V01020300\nb"),
    ] {
        let values = [json!(value), json!(""), json!({ "iv": "7" }), Value::Null];
        check_strings(kind, text, &values, true);
    }
}

#[test]
fn dates_match_perl() {
    let text = r#"
            sprintf("%.2x%.2x:%.2x:%.2x %.2x:%.2x:%.2x",
                    split(' ', $val));
        "#;
    let dates = [json!("32 16 3 4 21 6 89"), json!("0 0 0 0 0 0 255")];
    check_strings("ValueConv", text, &dates, true);
    // (Perl warns)
    let others = [json!("32 16"), json!("1 2 3 4 5 6 7 8"), Value::Null];
    check_strings("ValueConv", text, &others, false);
}

#[test]
fn angles_match_perl() {
    let pitch = r#"my @v = split(" ",$val); $v[1]"#;
    let roll = r#"my @v = split(" ",$val); $v[0] <= 180 ? $v[0] : $v[0] - 360"#;
    let values = [
        json!("12.5 -3.5"),
        json!("180 0"),
        json!("359.5 1"),
        json!("180.1"),
        json!({ "iv": "270" }),
    ];
    check_strings("ValueConv", pitch, &values, true);
    check_strings("ValueConv", pitch, &[json!(""), Value::Null], true);
    check_strings("ValueConv", roll, &values, true);
    check_strings("ValueConv", roll, &[json!("undef inf")], false);
}
