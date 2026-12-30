//! The strings of Apple.pm's tables, both those that need a hand port and
//! those the evaluator runs, against Perl through tests/perl/expr_eval.pl (as
//! engine/tests/expr_panasonic.rs does), and ConvertDuration through
//! tools/perl-differential/call-harness.pl. ConvertPLIST is compared in whole
//! files (engine/src/apple_tests.rs).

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

fn nv(n: &str) -> Value {
    json!({ "nv": n })
}

/// `text` with each of these site variables; `runs` is false where the engine
/// answers Unsupported.
fn check_vars(kind: &'static str, text: &'static str, vars: &[Value], runs: bool) {
    let cases: Vec<ExprCase> = vars
        .iter()
        .map(|vars| ExprCase {
            kind,
            sub: "Image::ExifTool::GetValue",
            text,
            vars: vars.clone(),
            members: json!({}),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check_print_conv(text: &'static str, values: &[Value], runs: bool) {
    let vars: Vec<Value> = values.iter().map(|v| json!({ "$val": v })).collect();
    check_vars("PrintConv", text, &vars, runs);
}

#[test]
fn focus_distance_range_matches_perl() {
    let text = r"
            my @a = split ' ', $val;
            sprintf('%.2f - %.2f m', $a[0] <= $a[1] ? @a : reverse @a);
        ";
    let values = [
        json!("0.1484375 0.79296875"),
        json!("4.5 0.125"),
        json!("1 1"),
        json!("-1 0"),
        json!("inf 1"),
        json!("1"),
        json!("1 2 3"),
        json!("1 2 undef"),
        json!(""),
        Value::Null,
    ];
    check_print_conv(text, &values, true);
    let texts = [json!("undef 1"), json!("1 undef"), json!("3 2 undef")];
    check_print_conv(text, &texts, false);
}

#[test]
fn af_performance_matches_perl() {
    let text = r#"my @a=split " ",$val; sprintf("%d %d %d",$a[0],$a[1]>>28,$a[1]&0xfffffff)"#;
    let values = [
        json!("41 268435584"),
        json!("0 0"),
        json!("-3 -1"),
        json!("5 2147483647"),
        json!("5 -2147483648 7"),
        json!("12"),
        json!(""),
        iv(12),
        Value::Null,
    ];
    check_print_conv(text, &values, true);
    check_print_conv(text, &[json!("undef 1"), json!("1 undef")], false);
}

#[test]
fn run_time_since_power_up_matches_perl() {
    let pair = |value: Value, scale: Value| json!({ "$val": value.clone(), "@val": { "array": [value, scale] } });
    let vars = [
        pair(iv(105_373_906_500_000), iv(1_000_000_000)),
        pair(iv(0), iv(1)),
        pair(iv(5), iv(0)),
        pair(nv("1.8446744073709552e+19"), iv(3)),
        pair(json!("12"), json!("5")),
    ];
    check_vars(
        "ValueConv",
        "$val[1] ? $val[0] / $val[1] : undef",
        &vars,
        true,
    );
}

#[test]
fn convert_duration_matches_perl() {
    let cases: Vec<HarnessCase> = [
        iv(0),
        iv(29),
        iv(30),
        iv(-5),
        iv(-90),
        iv(3600),
        iv(86_399),
        iv(90_000),
        iv(-200_000),
        iv(1_000_000_000),
        nv("0.004"),
        nv("29.999"),
        nv("59.5"),
        nv("105373.9065"),
        nv("1e+25"),
        json!("12.5"),
        json!("+40"),
        json!("40,75"),
        json!("0.0"),
        json!("n/a"),
        json!(""),
        json!("1 2"),
        Value::Null,
    ]
    .into_iter()
    .map(|v| case("Image::ExifTool::ConvertDuration", json!([v])))
    .collect();
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 0);
}
