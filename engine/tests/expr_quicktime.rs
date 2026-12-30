//! The hand-ported strings of QuickTime.pm's tables against Perl through
//! tests/perl/expr_eval.pl (as engine/tests/expr_samsung.rs does), and
//! FixWrongFormat and ConvertBitrate through
//! tools/perl-differential/call-harness.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use harness::{case, check};
use serde_json::{json, Value};
use support::{check_expr_cases, hex_encode, ExprCase};

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn bytes(b: &[u8]) -> Value {
    json!({ "bytes": hex_encode(b) })
}

/// `text` on each value of `$val`; `runs` is false where the engine answers
/// Unsupported.
fn check_text(
    kind: &'static str,
    text: &'static str,
    values: &[Value],
    members: &Value,
    runs: bool,
) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|value| ExprCase {
            kind,
            sub: match kind {
                "RawConv" => "Image::ExifTool::FoundTag",
                "Condition" => "Image::ExifTool::GetTagInfo",
                _ => "Image::ExifTool::GetValue",
            },
            text,
            vars: match kind {
                "Condition" => json!({ "$valPt": { "scalar_ref": value } }),
                _ => json!({ "$val": value }),
            },
            members: members.clone(),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const TIME_INFO: &str = r#"
        if ($val) {
            my $offset = (66 * 365 + 17) * 24 * 3600;
            if ($val >= $offset or $$self{OPTIONS}{QuickTimeUTC}) {
                $val -= $offset;
            } elsif (not $$self{IsWriting}) {
                $self->Warn('Patched incorrect time zero for QuickTime date/time tag',1);
            }
        } else {
            undef $val if $self->Options('StrictDate');
        }
        return $val;
    "#;

const CREATE_DATE: &str = r#"
            if ($val) {
                my $offset = (66 * 365 + 17) * 24 * 3600;
                if ($val >= $offset or $$self{OPTIONS}{QuickTimeUTC}) {
                    $val -= $offset;
                } elsif (not $$self{IsWriting}) {
                    $self->Warn('Patched incorrect time zero for QuickTime date/time tag',1);
                }
            } else {
                undef $val if $$self{OPTIONS}{StrictDate};
            }
            return $$self{CreateDate} = $val;
        "#;

#[test]
fn time_raw_conversions_match_perl() {
    // (earlier times make ExifTool warn, which `dates_match_perl` covers)
    let values = [
        iv(0),
        iv(2_082_844_800),
        iv(2_082_844_801),
        iv(i64::from(u32::MAX)),
        json!("18446744073709551615"),
        json!(""),
        Value::Null,
    ];
    for text in [TIME_INFO, CREATE_DATE] {
        check_text("RawConv", text, &values, &json!({}), true);
    }
}

#[test]
fn value_and_print_conversions_match_perl() {
    let none = json!({});
    check_text(
        "ValueConv",
        r"my @a=($val=~/.{4}/sg); @a=grep(!/\0/,@a); \@a",
        &[
            json!("mif1heic"),
            json!("mif1hei"),
            json!("mif1\0\0\0\0heic"),
            json!("a\nbcdefg"),
            json!("abc"),
            json!(""),
        ],
        &none,
        true,
    );
    check_text(
        "ValueConv",
        r#"
            my @a = split ' ',$val;
            $_ /= 0x4000 foreach @a[2,5,8];
            return "@a";
        "#,
        &[
            json!("1 0 0 0 1 0 0 0 16384"),
            json!("0 -1 1 1 0 3 0.5 7 1 9"),
            json!(" 1  2 3 4 5 6 7 8 9 "),
        ],
        &none,
        true,
    );
    check_text(
        "PrintConv",
        r"$val =~ s/^(\d+) (\d+) (\d+) (\d+)/${3}x$4/; $val",
        &[
            json!("0 1 64 32"),
            json!("0 1 64 32 5"),
            json!("0 1 64"),
            iv(5),
            Value::Null,
        ],
        &none,
        true,
    );
    check_text(
        "ValueConv",
        r#"($val < 0x400 or $val == 0x7fff) ? $val : pack "C*", map { (($val>>$_)&0x1f)+0x60 } 10, 5, 0"#,
        &[
            iv(0),
            iv(0x3ff),
            iv(0x400),
            iv(0x55c4),
            iv(0x7fff),
            iv(0xffff),
        ],
        &none,
        true,
    );
    check_text(
        "PrintConv",
        r#"
            return $val unless $val =~ /^\d+$/;
            require Image::ExifTool::Font;
            return $Image::ExifTool::Font::ttLang{Macintosh}{$val} || "Unknown ($val)";
        "#,
        &[iv(0), iv(1), iv(151), iv(1023), json!("und"), json!("01")],
        &none,
        true,
    );
}

#[test]
fn raw_conversions_match_perl() {
    let none = json!({});
    check_text(
        "RawConv",
        r"$val = substr($val, 4); $val =~ s/\0.*//s; $val",
        &[json!("\0\0\0\0urn\0more\n"), json!("abcd"), json!("abcde")],
        &none,
        true,
    );
    check_text(
        "RawConv",
        r"$val =~ s/^\S+\s+//; $val",
        &[
            json!("0 5 6"),
            json!("0"),
            json!(" 0 5"),
            iv(3),
            Value::Null,
        ],
        &none,
        true,
    );
    check_text(
        "RawConv",
        "$$self{ImageSizeLookahead} = $val; undef",
        &[json!("1 2 3"), Value::Null],
        &none,
        true,
    );
    let url = r#"
            # ignore if self-contained (flags bit 0 set)
            return undef if unpack("N",$val) & 0x01;
            $_ = substr($val,4); s/\0.*//s; $_;
        "#;
    let urn = r#"
            return undef if unpack("N",$val) & 0x01;
            $_ = substr($val,4); s/\0+/; /; s/\0.*//s; $_;
        "#;
    for text in [url, urn] {
        let values = [
            json!("\0\0\0\u{1}text"),
            json!("\0\0\0\u{2}name\0\0place\0rest"),
            json!("\0\0\0\0name"),
            json!("\0\0\0\0"),
        ];
        check_text("RawConv", text, &values, &none, true);
        check_text("RawConv", text, &[json!("ab")], &none, false);
    }
    check_text(
        "RawConv",
        r#"
            $val=substr($val,1,ord($1)) if $val=~/^([\0-\x1f])/ and ord($1)<length($val);
            length $val ? $val : undef;
        "#,
        &[
            json!("\u{3}abcd"),
            json!("\u{3}abc"),
            json!("\u{3}ab"),
            json!("\0abc"),
            json!("\0"),
            json!(""),
            json!("text"),
            bytes(b"\x02\xe9\xe8"),
        ],
        &none,
        true,
    );
}

#[test]
fn conditions_match_perl() {
    let values = [json!("\0\0\0\0"), json!("\u{1}\0"), json!("")];
    for text in [
        r"$$self{LastItemID} = -1; $$valPt =~ /^\0/",
        "$$self{ItemRefVersion} = ord($$valPt); 1",
    ] {
        check_text("Condition", text, &values, &json!({}), true);
    }
}

#[test]
fn subs_match_perl() {
    let call = |sub, arg: Value| case(sub, json!([arg]));
    let mut cases = Vec::new();
    for value in [
        iv(0),
        iv(640),
        iv(0xf_ffff),
        iv(0x10_0000),
        iv(0x0280_0000),
        iv(0xffff_ffff),
        json!("1920"),
        json!(""),
        Value::Null,
    ] {
        cases.push(call("Image::ExifTool::QuickTime::FixWrongFormat", value));
    }
    for value in [
        iv(0),
        iv(99),
        iv(100),
        iv(999),
        iv(1000),
        iv(99_949),
        iv(12_345_678),
        json!("1e12"),
        json!("1e15"),
        json!("0.12345"),
        iv(-5000),
        json!("text"),
        json!("1,5"),
    ] {
        cases.push(call("Image::ExifTool::ConvertBitrate", value));
    }
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 0);
}
