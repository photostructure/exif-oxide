//! The strings of Sigma.pm's tables that need a hand port, and SigmaRaw.pm's
//! own strings, against Perl through tests/perl/expr_eval.pl (as
//! engine/tests/expr_fujifilm.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

#[test]
fn raw_file_strings_match_perl() {
    let text = |values: &[&str]| values.iter().map(|v| json!(v)).collect::<Vec<Value>>();
    let ints =
        |values: &[&str]| -> Vec<Value> { values.iter().map(|v| json!({ "iv": v })).collect() };
    let numbers = text(&["0", "8.44", "-0.05", "1e3", "2500000"]);
    let versions = ints(&["131074", "0", "262144", "4294967295"]);
    let lens = r"$val =~ /^[0-9a-f]+$/i ? hex($val) : $val";
    let sets = [
        (
            "ValueConv",
            r#"($val >> 16) . "." . ($val & 0xffff)"#,
            versions,
        ),
        (
            "ValueConv",
            r#"unpack("H*", $val)"#,
            text(&["0123\u{0}\u{1}\u{7f}xyz", ""]),
        ),
        (
            "ValueConv",
            lens,
            text(&["1006", "fFfe", "", " ", "12 mm", "ffffffff"]),
        ),
        ("ValueConv", "$val * 1e-6", numbers.clone()),
        (
            "ValueConv",
            "ConvertUnixTime($val)",
            text(&["0", "978309395"]),
        ),
        ("PrintConv", r#"sprintf("%.1f",$val)"#, numbers.clone()),
        ("PrintConv", r#"sprintf("%.1f mm",$val)"#, numbers),
        (
            "PrintConv",
            "ucfirst(lc($val))",
            text(&["OFF", "red-EYE", ""]),
        ),
        ("PrintConv", r#""$val C""#, text(&["20", ""])),
        (
            "PrintConv",
            "Image::ExifTool::Exif::PrintFraction($val)",
            text(&["0", "-0.3333", "0.5", "1", "0.7"]),
        ),
        (
            "PrintConv",
            "Image::ExifTool::Exif::PrintExposureTime($val)",
            text(&["0.00926", "2.5", "0", "none"]),
        ),
    ];
    let mut cases: Vec<ExprCase> = Vec::new();
    for (kind, text, values) in &sets {
        cases.extend(values.iter().map(|v| ExprCase {
            kind,
            sub: "Image::ExifTool::GetValue",
            text,
            vars: json!({ "$val": v }),
            members: json!({}),
            runs: true,
        }));
    }
    for members in [json!({}), json!({ "IsJpgFromRaw": { "iv": "1" } })] {
        cases.push(ExprCase {
            kind: "Condition",
            sub: "Image::ExifTool::GetTagInfo",
            text: "not $$self{IsJpgFromRaw}",
            vars: json!({}),
            members,
            runs: true,
        });
    }
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn substitutions_match_perl() {
    let mut cases = Vec::new();
    for (kind, text, value) in [
        ("ValueConv", r"$val =~ s/Expo:\s*//, $val", "Expo:+0.5"),
        ("ValueConv", r"$val =~ s/Cont:\s*//, $val", "Cont: \t-1.0"),
        ("ValueConv", r"$val =~ s/Shad:\s*//, $val", "a Shad:0.2"),
        ("ValueConv", r"$val =~ s/High:\s*//, $val", "High:High:1"),
        ("ValueConv", r"$val =~ s/Satu:\s*//, $val", "Satu:"),
        ("ValueConv", r"$val =~ s/Shar:\s*//, $val", "shar:0.0"),
        ("ValueConv", r"$val =~ s/Fill:\s*//, $val", "Fill:+0.6"),
        ("ValueConv", r"$val =~ s/CC:\s*//, $val", "CC:10"),
        ("ValueConv", r"$val =~ s/Qual:\s*//, $val", "Qual:12"),
        ("ValueConv", r"$val =~ s/Chro:\s*//, $val", "Chro:+0.7"),
        ("ValueConv", r"$val =~ s/Luma:\s*//, $val", "Luma:-0.8"),
        (
            "PrintConv",
            r"$val =~ s/(\d)of(\d)/$1 of $2/; $val",
            "12of34of5",
        ),
        ("PrintConv", "$val=~s/ / to /; $val", "17 70 9"),
        ("PrintConv", r"$val and $val =~ s/^(\d)/\+$1/; $val", "0.3"),
        ("PrintConv", r"$val and $val =~ s/^(\d)/\+$1/; $val", "0"),
        ("PrintConv", r"$val and $val =~ s/^(\d)/\+$1/; $val", "inf"),
    ] {
        let values = [
            json!(value),
            json!(""),
            json!({ "iv": "7" }),
            json!({ "nv": "-0.3" }),
            Value::Null,
        ];
        cases.extend(values.iter().map(|v| ExprCase {
            kind,
            sub: "Image::ExifTool::GetValue",
            text,
            vars: json!({ "$val": v }),
            members: json!({}),
            runs: true,
        }));
    }
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
