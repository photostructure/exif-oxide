//! The strings of Jpeg2000.pm's tables that need a hand port, and its Start
//! strings, against Perl through tests/perl/expr_eval.pl (as
//! engine/tests/expr_fujifilm.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

fn check(cases: &[ExprCase]) {
    let failures = check_expr_cases(cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn conversion(kind: &'static str, text: &'static str, val: Value) -> ExprCase {
    ExprCase {
        kind,
        sub: "Image::ExifTool::GetValue",
        text,
        vars: json!({ "$val": val }),
        members: json!({}),
        runs: true,
    }
}

#[test]
fn binary_data_types_match_perl() {
    let text = r"$_=substr($val,1); s/\0+$//; s/\0/, /; $_";
    let cases = [
        "\0image/jpeg\0name.jpg\0\0",
        "\0image/jpeg",
        "\0a\0b\0c",
        "\0\0\0",
        "\0",
    ]
    .map(|val| conversion("ValueConv", text, json!(val)));
    check(&cases);
}

#[test]
fn description_types_match_perl() {
    let text = r#"
            my @a = $val =~ /^(\w{8})(\w{4})(\w{4})(\w{16})$/;
            return $val unless @a;
            my $ascii = pack 'H*', $a[0];
            $a[0] = "($ascii)" if $ascii =~ /^[a-zA-Z0-9]{4}$/;
            return join '-', @a;
        "#;
    let cases = [
        "6332706100110010800000aa00389b71",
        "6579d6fbdba2446bb2ac1b82feeb89d1",
        "3132333400110010800000aa00389b71",
        "6332700a00110010800000aa00389b71",
        "63327061001100108000",
        "",
    ]
    .map(|val| conversion("PrintConv", text, json!(val)));
    check(&cases);
}

#[test]
fn bits_per_component_match_perl() {
    let text = r#"
            $val == 0xff and return 'Variable';
            my $sign = ($val & 0x80) ? 'Signed' : 'Unsigned';
            return (($val & 0x7f) + 1) . " Bits, $sign";
        "#;
    let cases = [0, 7, 0x7f, 0x80, 0x87, 0xfe, 0xff]
        .map(|val: i64| conversion("PrintConv", text, json!({ "iv": val.to_string() })));
    check(&cases);
}

#[test]
fn file_types_match_perl() {
    let brands = r"my @a=($val=~/.{4}/sg); @a=grep(!/\0/,@a); \@a";
    let version = r#"sprintf("%x.%x.%x", unpack("nCC", $val))"#;
    let cases = [
        (brands, "jp2 jpx "),
        (brands, "jp2 \0\0\0\0jpx"),
        (brands, "a\0bcline\n"),
        (brands, ""),
        (brands, "ab"),
        (version, "\0\0\0\0"),
        (version, "\x01\x02\x03\x04"),
    ]
    .map(|(text, val)| conversion("ValueConv", text, json!(val)));
    check(&cases);
}

#[test]
fn directory_starts_match_perl() {
    let start = |text: &'static str, value_ptr: i64, data: &str| ExprCase {
        kind: "Start",
        sub: "Image::ExifTool::Jpeg2000::ProcessJpeg2000Box",
        text,
        vars: json!({ "$valuePtr": { "iv": value_ptr.to_string() }, "$dataPt": { "scalar_ref": { "bytes": data } } }),
        members: json!({}),
        runs: true,
    };
    let exif = r#"$valuePtr + 4 + (length($$dataPt)-$valuePtr > 4 ? unpack("N", $$dataPt) : 0)"#;
    check(&[
        start("$valuePtr + 16", 8, "00"),
        start("$valuePtr + 22", 8, "00"),
        start(exif, 0, "0000000649492a0008"),
        start(exif, 0, "ffffffff49492a0008"),
        start(exif, 0, "00000006"),
        start(exif, 5, "000000010203040506"),
    ]);
}
