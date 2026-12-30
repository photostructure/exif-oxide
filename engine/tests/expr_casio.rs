//! The strings of Casio.pm's tables that need a hand port, against Perl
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
fn firmware_dates_match_perl() {
    let main = r#"
            $_ = $val;
            if (/^(\d{2})(\d{2})\0\0(\d{2})(\d{2})\0\0(\d{2})(.{2})\0{2}$/) {
                my $yr = $1 + ($1 < 70 ? 2000 : 1900);
                my $sec = $6;
                $val = "$yr:$2:$3 $4:$5";
                $val .= ":$sec" if $sec=~/^\d{2}$/;
                return $val;
            }
            tr/\0/./;  s/\.+$//;
            return "Unknown ($_)";
        "#;
    let type2 = r#"
            $_ = $val;
            if (/^(\d{2})(\d{2})\0\0(\d{2})(\d{2})\0\0(\d{2})\0{4}$/) {
                my $yr = $1 + ($1 < 70 ? 2000 : 1900);
                return "$yr:$2:$3 $4:$5";
            }
            tr/\0/./;  s/\.+$//;
            return "Unknown ($_)";
        "#;
    let values = [
        json!("0301\u{0}\u{0}0912\u{0}\u{0}34\u{0}\u{0}\u{0}\u{0}"),
        json!("7012\u{0}\u{0}3123\u{0}\u{0}5958\u{0}\u{0}"),
        json!("6912\u{0}\u{0}3123\u{0}\u{0}595 \u{0}\u{0}"),
        json!("6912\u{0}\u{0}3123\u{0}\u{0}5958\u{0}\u{0}\n"),
        json!("6912\u{0}\u{0}3123\u{0}\u{0}59\n1\u{0}\u{0}"),
        json!("a\u{0}b.\u{0}\u{0}"),
        json!("a..\n"),
        json!(""),
        json!({ "iv": "2003" }),
        Value::Null,
    ];
    check_strings("PrintConv", main, &values, true);
    check_strings("PrintConv", type2, &values, true);
}

#[test]
fn af_point_positions_match_perl() {
    let text = r#"
            my @v = split ' ', $val;
            return 'n/a' if $v[0] == 65535 or not $v[1] or not $v[3];
            sprintf "%.2g %.2g", $v[0]/$v[1], $v[2]/$v[3];
        "#;
    let values = [
        json!("1 2 1 3"),
        json!("65535 65535 65535 65535"),
        json!("1 0 1 3"),
        json!("1 2 1 0"),
        json!("1 2"),
        json!({ "iv": "5" }),
        json!("1000 3 0 7"),
        json!(""),
        Value::Null,
    ];
    check_strings("PrintConv", text, &values, true);
    let words = [json!("a 1 2 3"), json!("1 a 2 3")];
    check_strings("PrintConv", text, &words, false);
}

#[test]
fn frame_rates_match_perl() {
    let text = r#"
            my @v=split(" ",$val);
            return $val / 1000 if @v == 1;
            return $v[1] ? "$v[1]-$v[0]" : ($v[0] > 10000 ? $v[0] / 1000 : $v[0]);
        "#;
    let values = [
        json!({ "iv": "29970" }),
        json!("30"),
        json!("30 300"),
        json!("30 0"),
        json!("30000 0"),
        json!("10000 0 5"),
        json!(""),
        Value::Null,
    ];
    check_strings("ValueConv", text, &values, true);
    check_strings("ValueConv", text, &[json!("fast"), json!("a 0")], false);
}

#[test]
fn qvci_dates_match_perl() {
    let text = r"$val=~tr/./:/; $val=~s/(\d+:\d+:\d+):/$1 /; $val";
    let values = [
        json!("1999.05.24.15.32.10"),
        json!("1:2:3:4:5:6:7"),
        json!("a.b"),
        json!(""),
        json!({ "nv": "1.5" }),
        Value::Null,
    ];
    check_strings("ValueConv", text, &values, true);
}
