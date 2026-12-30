//! The strings of OpenEXR.pm's table, against Perl through
//! tests/perl/expr_eval.pl (as engine/tests/expr_mng.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

fn check(text: &'static str, values: &[Value]) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind: "PrintConv",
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
fn altitude_matches_perl() {
    check(
        r#"
            $val = int($val * 10) / 10;
            return(($val =~ s/^-// ? "$val m Below" : "$val m Above") . " Sea Level");
        "#,
        &[
            json!({ "nv": "123.45600128173828" }),
            json!({ "nv": "-86.949996948242188" }),
            json!({ "nv": "0.05" }),
            json!({ "nv": "-0.05" }),
            json!({ "nv": "1e20" }),
            json!({ "nv": "-1e-05" }),
            json!({ "iv": "0" }),
            json!({ "iv": "-12" }),
            json!("8848.86"),
            json!(null),
        ],
    );
}
