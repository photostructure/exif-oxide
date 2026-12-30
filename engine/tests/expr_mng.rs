//! The string of MNG.pm's tables that needs a hand port, against Perl through
//! tests/perl/expr_eval.pl (as engine/tests/expr_png.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::json;
use support::{check_expr_cases, ExprCase};

#[test]
fn dropped_chunk_types_match_perl() {
    let values = [
        json!("tEXttIME"),
        json!("tEXttIMEgAM"),
        json!("tEX"),
        json!(""),
        // (`.` doesn't match a newline)
        json!("tE\nttIME"),
        json!("tEXt\n"),
        json!({ "bytes": "fffefdfc00010203" }),
        json!(null),
        json!({ "iv": "12345678" }),
    ];
    let cases = values.map(|v| ExprCase {
        kind: "ValueConv",
        sub: "Image::ExifTool::GetValue",
        text: r#"join(" ",$val=~/..../g)"#,
        vars: json!({ "$val": v }),
        members: json!({}),
        runs: true,
    });
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
