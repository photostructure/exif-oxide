//! The string of JVC.pm's tables that needs a hand port, against Perl through
//! tests/perl/expr_eval.pl (as engine/tests/expr_fujifilm.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

#[test]
fn cpu_versions_match_perl() {
    let values = [
        json!("1.23\u{0}\u{0}4.56 \u{0}"),
        json!("a b \u{0} \u{0}c\u{0} "),
        json!(" \t\u{0}"),
        json!("1.23"),
        json!(""),
        json!({ "iv": "12" }),
        Value::Null,
    ];
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind: "ValueConv",
            sub: "Image::ExifTool::GetValue",
            text: r"$_=$val; s/(\s*\0)+$//; s/(\s*\0)+/, /g; $_",
            vars: json!({ "$val": v }),
            members: json!({}),
            runs: true,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
