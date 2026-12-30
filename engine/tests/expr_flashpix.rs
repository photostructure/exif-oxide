//! FlashPix.pm's hand-ported strings against Perl through
//! tests/perl/expr_eval.pl, as engine/tests/expr_synthetic.rs does. The
//! Composite PreviewImage one is compared in whole files
//! (engine/src/flashpix_tests.rs).

#[path = "expr/support.rs"]
mod support;

use serde_json::json;
use support::{check_expr_cases, hex_encode, ExprCase};

fn check(kind: &'static str, sub: &'static str, text: &'static str, values: &[Vec<u8>]) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub,
            text,
            vars: json!({ "$val": { "bytes": hex_encode(v) } }),
            members: json!({}),
            runs: true,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn stream_headers_are_stripped_like_perl() {
    check(
        "ValueConv",
        "Image::ExifTool::GetValue",
        r"length($val) > 0x1c and $val = substr($val, 0x1c); \$val",
        &[0, 27, 28, 29, 40].map(|n| (0..n).collect()),
    );
}

#[test]
fn fuji_preview_headers_are_stripped_like_perl() {
    let with = |jpeg: &[u8]| [&[7; 47][..], jpeg].concat();
    check(
        "RawConv",
        "Image::ExifTool::FoundTag",
        r"
            return undef unless length $val > 47;
            $val = substr($val, 47);
            return $val =~ /^\xff\xd8\xff/ ? $val : undef;
        ",
        &[
            vec![],
            with(b""),
            with(b"\xff"),
            with(b"\xff\xd8\xff"),
            with(b"\xff\xd8\xff\xdb\0\n"),
            with(b"\0\xff\xd8\xff"),
        ],
    );
}
