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
