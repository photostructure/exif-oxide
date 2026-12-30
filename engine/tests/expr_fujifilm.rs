//! The strings of FujiFilm.pm's tables that need a hand port, and
//! the ones the evaluator runs, against Perl through tests/perl/expr_eval.pl
//! (as engine/tests/expr_synthetic.rs does). Its code references are compared
//! in whole files (engine/src/fujifilm_tests.rs).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, hex_encode, ExprCase};

const GET_VALUE: &str = "Image::ExifTool::GetValue";

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn check_strings(kind: &'static str, text: &'static str, values: &[Value], runs: bool) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub: GET_VALUE,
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
fn internal_serial_number_matches_perl() {
    let text = r#"
            if ($val =~ /^(.*?\s*)([0-9a-fA-F]*)(\d{2})(\d{2})(\d{2})(.{12})\s*\0*$/s
                and $4 >= 1 and $4 <= 12 and $5 >= 1 and $5 <= 31)
            {
                my $yr = $3 + ($3 < 70 ? 2000 : 1900);
                my $sn = pack 'H*', $2;
                return "$1$sn $yr:$4:$5 $6";
            } else {
                # handle a couple of models which use a slightly different format
                $val =~ s/\b(592D(3[0-9])+)/pack("H*",$1).' '/e;
            }
            return $val;
        "#;
    let mut values: Vec<Value> = [
        "FPX20017035 592D31313034060427796060110384",
        "FPX 20495643     592D313335310701318AD010110047",
        "FPX 20495643     592D313335310701318AD010110047 \0\0",
        "FPX 20495643     592D313335310701318AD010110047\n",
        "592D31333569123118AD01011004",
        "592D31333570123118AD01011004",
        "592D313335700001 18AD01011004",
        "592D31333570133118AD01011004",
        "592D31333570123218AD01011004",
        "A 123060427123456789012",
        "x\ny 060427123456\n89012",
        "x 592D3132 592D3133",
        "x592D3132",
        "",
    ]
    .iter()
    .map(|s| json!(s))
    .collect();
    values.push(json!({ "bytes": hex_encode(b"\xff\xfe 592D31060427123456789\xb0\xb1\xb2") }));
    values.push(iv(20_060_427_123_456));
    values.push(Value::Null);
    check_strings("PrintConv", text, &values, true);
}

#[test]
fn flicker_reduction_matches_perl() {
    let text = r"
            my $on = ((($val >> 8) & 0x0f) == 1) ? 'On' : 'Off';
            return sprintf('%s (0x%.4x)', $on, $val);
        ";
    let values = [
        iv(0),
        iv(0x100),
        iv(0x2100),
        iv(0x3200),
        iv(0xffff_ffff),
        json!("256"),
        Value::Null,
    ];
    check_strings("PrintConv", text, &values, true);
    // two values: Perl warns that they aren't a number
    check_strings("PrintConv", text, &[json!("256 1")], false);
}

// FujiFilm::RAF's strings.
#[test]
fn raf_conversions_match_perl() {
    let sizes = [json!("3000 4000"), json!("7"), json!("1 2 3"), Value::Null];
    for (kind, text) in [
        ("ValueConv", r#"my @v=reverse split(" ",$val);"@v""#),
        ("PrintConv", "$val=~tr/ /x/; $val"),
        ("PrintConv", "$val=~tr/ /:/; $val"),
    ] {
        check_strings(kind, text, &sizes, true);
    }
    let s2_pro = r#"
                my @v=split(" ",$val);
                $v[0]*=2, $v[1]/=2;
                return "@v";
            "#;
    check_strings("ValueConv", s2_pro, &[json!("1501 2001")], true);
    check_strings("ValueConv", s2_pro, &[json!("1501")], false);
    let colors = [
        json!("0 1 2 1 0 1 2 1 0 1 2 1"),
        json!("0 1 2 3 40 1 2"),
        json!("0 1"),
        Value::Null,
    ];
    let x_trans = r#"$val =~ tr/012 /RGB/d; join " ", $val =~ /....../g"#;
    check_strings("PrintConv", x_trans, &colors, true);
    let exposure = [json!("0.5"), json!("-1.25"), iv(0), iv(2)];
    let signed = r#"$val ? sprintf("%+.1f",$val) : 0"#;
    check_strings("PrintConv", signed, &exposure, true);
    check_strings("ValueConv", "log($val) / log(2)", &exposure, true);
}

#[test]
fn raf_layouts_match_perl() {
    let case = |kind, sub, text, val: &str, layout: i64| ExprCase {
        kind,
        sub,
        text,
        vars: json!({ "$val": val }),
        members: json!({ "FujiLayout": iv(layout) }),
        runs: true,
    };
    let size = r#"
                my @v=reverse split(" ",$val);
                $$self{FujiLayout} and $v[0]/=2, $v[1]*=2;
                return "@v";
            "#;
    let layout = r"
            my ($v) = split ' ', $val;
            $$self{FujiLayout} = $v & 0x80 ? 1 : 0;
            return $val;
        ";
    let raw_conv = "Image::ExifTool::FoundTag";
    let failures = check_expr_cases(&[
        case("ValueConv", GET_VALUE, size, "1501 2001", 0),
        case("ValueConv", GET_VALUE, size, "1501 2001", 1),
        case("RawConv", raw_conv, layout, "12 12 12 12", 1),
        case("RawConv", raw_conv, layout, "140 11 9 8", 0),
    ]);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn single_expressions_match_perl() {
    check_strings(
        "PrintConv",
        r#"sprintf("Red %+d, Blue %+d", split(" ", $val))"#,
        &[json!("20 -40"), json!("0 0")],
        true,
    );
    check_strings("PrintConv", r#""$val%""#, &[iv(200), json!("a")], true);
    let signed = [iv(3), iv(-3), iv(0)];
    check_strings("PrintConv", r#"$val > 0 ? "+$val" : $val"#, &signed, true);
    check_strings("ValueConv", "$val & 0x7fff", &[iv(0x8123)], true);
    check_strings("ValueConv", "$val / 8", &[iv(12), iv(0)], true);
}

#[test]
fn ge_type_2_offsets_match_perl() {
    let cases: Vec<ExprCase> = [0x1302, 0x1303, 0x1304]
        .into_iter()
        .map(|tag| ExprCase {
            kind: "FixOffsets",
            sub: "Image::ExifTool::Exif::ProcessExif",
            text: "$valuePtr -= 210 if $tagID >= 0x1303",
            vars: json!({
                "$valuePtr": iv(1000),
                "$valEnd": iv(400),
                "$size": iv(10),
                "$tagID": iv(tag),
                "$wFlag": null,
            }),
            members: json!({}),
            runs: true,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
