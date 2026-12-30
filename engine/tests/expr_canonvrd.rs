//! The strings of CanonVRD.pm's tables that need a hand port, against Perl
//! through tests/perl/expr_eval.pl (as engine/tests/expr_fujifilm.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

fn check(kind: &'static str, text: &'static str, values: &[Value]) {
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

#[test]
fn versions_match_perl() {
    let int = |n: &str| json!({ "iv": n });
    let values = [
        int("0"),
        int("12"),
        int("100"),
        int("3112"),
        int("65535"),
        json!("340\n"),
        json!("3.4"),
        json!(""),
        Value::Null,
    ];
    let text = r"$val =~ s/^(\d)(\d*)(\d)$/$1.$2.$3/; $val";
    check("PrintConv", text, &values);
    let values = [
        json!("1.2.3\u{0}\u{0}4\n5"),
        json!("\u{0}"),
        json!("1.2"),
        json!(""),
        Value::Null,
    ];
    check("ValueConv", r"$val =~ s/\0.*//s; $val", &values);
}

#[test]
fn gamma_points_match_perl() {
    let mut values: Vec<Value> = [
        "0",
        "-0.0",
        "-2.5",
        "1e-300",
        "2.34375",
        "2.3437500001",
        "9.375",
        "0.1",
        "1200",
        "16383.5",
        "16384.00000001",
        "1e+300",
    ]
    .iter()
    .map(|n| json!({ "nv": n }))
    .collect();
    values.extend([
        json!({ "iv": "4" }),
        json!({ "iv": "-4" }),
        json!("3.5"),
        Value::Null,
    ]);
    for text in [
        "
            return 0 if $val <= 0;
            $val = log($val / 4.6875) / log(2) + 1;
            return abs($val) > 1e-10 ? $val : 0;
        ",
        "
            return $val if $val <= 0;
            $val = log($val / 4.6875) / log(2) - 11.77109325169954;
            return abs($val) > 1e-10 ? $val : 0;
        ",
        "
            return $val if $val <= 0;
            $val = log($val / 4.6875) / log(2) - 8;
            return abs($val) > 1e-10 ? $val : 0;
        ",
    ] {
        check("ValueConv", text, &values);
    }
}

#[test]
fn white_balance_levels_match_perl() {
    let values = [
        json!("14 1 2 3"),
        json!("14"),
        json!(" 14 1"),
        json!("a 1"),
        json!({ "iv": "14" }),
        Value::Null,
    ];
    check("PrintConv", r"$val =~ s/^\d+ //; $val", &values);
}
