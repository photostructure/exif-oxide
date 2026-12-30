//! PhaseOne.pm's hand-ported strings against Perl through
//! tests/perl/expr_eval.pl, as engine/tests/expr_flashpix.rs does.

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

#[test]
fn lists_of_numbers_match_perl() {
    let values = [
        json!("1.27999997138977 -0.280000001192093 0 -0.0500000007450581"),
        json!("0.0005 0.0015 -0.0004 1e-45 3.40282346638529e+38"),
        json!("Inf -Inf NaN"),
        json!("  12  34.56789012 "),
        json!("5"),
        json!(""),
        json!({ "iv": "7" }),
        json!({ "nv": "0.125" }),
        Value::Null,
    ];
    let texts = [
        r#"
            my @a = map { sprintf('%.3f', $_) } split ' ', $val;
            return "@a";
        "#,
        r#"my @a=split " ",$val;join " ", map { sprintf("%.5g",$_) } @a"#,
    ];
    for text in texts {
        let cases: Vec<ExprCase> = values
            .iter()
            .map(|v| (v, true))
            // (Unsupported: Perl warns, on the first use of the text only)
            .chain([(&json!("1 abc"), false)])
            .map(|(v, runs)| ExprCase {
                kind: "PrintConv",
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
}
