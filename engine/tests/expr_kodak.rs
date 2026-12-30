//! The strings of Kodak.pm's tables that need a hand port, against Perl
//! through tests/perl/expr_eval.pl (as engine/tests/expr_fujifilm.rs does),
//! and CalculateRGBLevels through tools/perl-differential/call-harness.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use harness::{case, check, HarnessCase};
use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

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
fn processing_levels_match_perl() {
    let text = r"
            my @a = split ' ',$val;
            foreach (@a) {
                $_ = 2048 / $_ if $_;
            }
            return join ' ', @a;
        ";
    let values = [
        json!("2048 1024 3000"),
        json!("0 1 65535"),
        json!(""),
        Value::Null,
    ];
    check_strings("ValueConv", text, &values, true);
    check_strings("ValueConv", text, &[json!("1 x")], false);
}

#[test]
fn substitutions_match_perl() {
    for (text, value) in [
        (r"$val=~s/\s+$//; $val", "KCGFR 0123 \n "),
        ("$val=~s{/}{:}g; $val", "2010/09/28 14:19:51"),
        (r"$val=~tr/\0/\n/; $val", "a look\0\0b\0"),
        ("$val=~s/^f//i; $val", "F5.6"),
        ("$val=~s/^f//i; $val", "ff/2"),
    ] {
        let values = [json!(value), json!(""), json!("5.6"), iv(7), Value::Null];
        check_strings("ValueConv", text, &values, true);
    }
}

// CalculateRGBLevels(@val): white balance 0 to 3, a color temperature or
// 6500, existing levels, and too few multipliers or coefficients.
#[test]
fn calculate_rgb_levels_matches_perl() {
    let mul = json!("1.2 1 1.5 0 0 0 0 0 0 0 0 0 7 8");
    let coefs = |text: &str| json!({ "scalar_ref": text });
    let long = coefs("1.5 0.01 0 0 1 0 0 0 2.25 -0.002 0.00001 0 9 9");
    let args = |balance: Value, mul: &Value, coefs: &Value, rest: &[Value]| {
        let mut args = vec![balance];
        args.extend(vec![mul.clone(); 4]);
        args.extend(vec![coefs.clone(); 4]);
        args.extend_from_slice(rest);
        Value::Array(args)
    };
    let cases: Vec<HarnessCase> = [
        args(iv(0), &mul, &long, &[]),
        args(iv(3), &mul, &long, &[iv(5200)]),
        args(iv(1), &mul, &long, &[Value::Null, Value::Null]),
        args(iv(1), &mul, &long, &[iv(5200), json!("1 1 1")]),
        args(iv(4), &mul, &long, &[]),
        args(iv(-1), &mul, &long, &[]),
        args(iv(0), &json!("1 2"), &long, &[]),
        args(iv(0), &mul, &coefs("1 2 3"), &[]),
        // (Perl divides by zero)
        args(iv(0), &json!("0 1 1"), &long, &[]),
        // (Perl can't dereference it)
        args(iv(0), &mul, &json!("1 2 3"), &[]),
    ]
    .into_iter()
    .map(|args| case("Image::ExifTool::Kodak::CalculateRGBLevels", args))
    .collect();
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 1);
}
