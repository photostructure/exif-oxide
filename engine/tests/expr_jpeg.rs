//! The strings of JPEG.pm's tables that need a hand port, and the Hook that
//! reads what one of them sets, against Perl through tests/perl/expr_eval.pl
//! (as engine/tests/expr_fujifilm.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

#[test]
fn jps_strings_match_perl() {
    let separation = "
            $$self{MediaType} = $val & 0xff;
            return undef unless $$self{MediaType} == 1;
            return(($val >> 24) & 0xff);
        ";
    let header = "$$self{HdrLength} = $val; undef";
    let raw_conv = |text: &'static str, val: i64| ExprCase {
        kind: "RawConv",
        sub: "Image::ExifTool::FoundTag",
        text,
        vars: json!({ "$val": { "iv": val.to_string() } }),
        members: json!({}),
        runs: true,
    };
    let hook = |var_size: i64, members: Value| ExprCase {
        kind: "Hook",
        sub: "Image::ExifTool::ProcessBinaryData",
        text: "$varSize += $$self{HdrLength} - 4",
        vars: json!({ "$varSize": { "iv": var_size.to_string() } }),
        members,
        runs: true,
    };
    let mut cases: Vec<ExprCase> = [0, 1, 0x101, 0x1002_0501, 0xffff_ff01, 0xffff_ffff]
        .into_iter()
        .map(|val| raw_conv(separation, val))
        .collect();
    cases.extend([0, 4, 0xffff].map(|val| raw_conv(header, val)));
    cases.extend(
        [0, 4, 0xffff].map(|len| hook(0, json!({ "HdrLength": { "iv": len.to_string() } }))),
    );
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
