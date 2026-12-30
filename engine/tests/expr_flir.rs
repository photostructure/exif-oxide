//! The strings of FLIR.pm's tables that need a hand port and no other sub,
//! against Perl through tests/perl/expr_eval.pl (as
//! engine/tests/expr_fujifilm.rs does).

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

/// `text` on each value, with these members of `$self`; `runs` is false
/// where the engine answers Unsupported.
fn check_strings(
    kind: &'static str,
    text: &'static str,
    values: &[Value],
    members: &Value,
    runs: bool,
) {
    let sub = match kind {
        "RawConv" => "Image::ExifTool::FoundTag",
        _ => "Image::ExifTool::GetValue",
    };
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub,
            text,
            vars: json!({ "$val": v }),
            members: members.clone(),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn text_matches_perl() {
    let audio = r"
            return \$val if $val =~ s/^.{0,16}?RIFF/RIFF/s;
            $self->Warn('Unknown EmbeddedAudioFile format');
            return undef;
        ";
    let values = [json!("RIFF1"), json!("\n234RIFFRIFF")];
    check_strings("RawConv", audio, &values, &json!({}), true);

    let palette = r"
            $val =~ s/\0.*//;
            $val =~ /^[\x20-\x7e]{3,31}$/ ? $val : undef;
        ";
    let values = [
        json!("Iron"),
        json!("Iron\0x"),
        json!("Iron\0x\n"),
        json!("Iron\n"),
        json!("ab"),
        json!("a\tbc"),
        json!("a".repeat(31)),
        json!("a".repeat(32)),
        json!(""),
    ];
    check_strings("RawConv", palette, &values, &json!({}), true);

    let units = r#"my @a = split "\0", substr($val, 20); \@a"#;
    let values = ["", "C\0m\0\0", "\0m", "C"].map(|v| json!(format!("12345678901234567890{v}")));
    check_strings("RawConv", units, &values, &json!({}), true);
    // (Perl warns that the substr is outside of the string)
    check_strings("RawConv", units, &[json!("1234")], &json!({}), false);

    let generated = "$val =~ tr/-/:/; $val";
    let values = [
        json!("2013-03-08 15:00:27"),
        json!(""),
        json!({ "iv": "-7" }),
    ];
    check_strings("ValueConv", generated, &values, &json!({}), true);
}

#[test]
fn readings_match_perl() {
    let text = "
            return $val - 273.15 if $$self{Reading1Units} == 0x0d and $$self{Reading1Description} != 11;
            return $val *= 1000 if $$self{Reading1Units} == 0x24;
            return $val;
        ";
    let values = [json!({ "nv": "295.25" }), json!({ "nv": "0.0075" })];
    for (units, description) in [(0x0d, 8), (0x0d, 11), (0x24, 8), (0x1b, 8)] {
        let members = json!({
            "Reading1Units": { "iv": units.to_string() },
            "Reading1Description": { "iv": description.to_string() },
        });
        check_strings("ValueConv", text, &values, &members, true);
    }
}

#[test]
fn altitudes_match_perl() {
    let text = r#"$val=int($val*100+0.5)/100;"$val m""#;
    let values =
        ["0.0", "12.345", "-12.3456", "8848.86", "1e30", "inf", "nan"].map(|v| json!({ "nv": v }));
    check_strings("PrintConv", text, &values, &json!({}), true);
}
