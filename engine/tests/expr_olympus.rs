//! The hand ports of Olympus.pm's table strings and code references, and the
//! strings of its tables the evaluator runs, against Perl through
//! tests/perl/expr_eval.pl (as engine/tests/expr_sony.rs does); its subs
//! through tools/perl-differential/call-harness.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use std::path::Path;

use exif_oxide_engine::expr::{self, EvalEnv, EvalSite, Vars};
use exif_oxide_engine::perl::{PerlError, PerlHash, Scalar};
use exif_oxide_engine::tables::CodeRef;
use harness::{case, check, HarnessCase};
use serde_json::{json, Value};
use support::{
    argv_options, check_expr_cases, decode, hex_encode, perl_expr_results, same_value,
    strip_location, ExprCase, TestReader,
};

const GET_VALUE: &str = "Image::ExifTool::GetValue";

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn bytes(b: &[u8]) -> Value {
    json!({ "bytes": hex_encode(b) })
}

fn check_cases(cases: &[ExprCase]) {
    let failures = check_expr_cases(cases);
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// `text` on each value; `runs` is false where the port answers Unsupported.
fn conv(kind: &'static str, text: &'static str, values: &[Value], runs: bool) -> Vec<ExprCase> {
    values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub: GET_VALUE,
            text,
            vars: json!({"$val": v}),
            members: json!({}),
            runs,
        })
        .collect()
}

#[test]
fn main_and_equipment_strings_match_perl() {
    let zoom = r#"$val=~/\./ or $val.=".0"; $val"#;
    let balance = "$val=~s/ .*//; $val / 256";
    let firmware = r#"$val=sprintf("%x",$val);$val=~s/(.{3})$/\.$1/;$val"#;
    let lens = r#"my @a=split(" ",$val); sprintf("%x %.2x %.2x",@a[0,2,3])"#;
    let extender = r#"my @a=split(" ",$val); sprintf("%x %.2x",@a[0,2])"#;
    let trimmed = [
        json!("SX151 "),
        json!("H21509137  \n"),
        json!("a b"),
        json!(" "),
        json!(""),
        iv(12),
        Value::Null,
    ];
    let mut cases = [
        conv("ValueConv", r"$val =~ s/\s+$//; $val", &trimmed, true),
        conv("PrintConv", r"$val=~s/\s+$//;$val", &trimmed, true),
        conv(
            "PrintConv",
            zoom,
            &[
                iv(1),
                json!("1.5"),
                json!("0"),
                json!("inf"),
                json!(""),
                Value::Null,
            ],
            true,
        ),
        conv(
            "ValueConv",
            balance,
            &[json!("404 64"), json!("256"), iv(300), Value::Null],
            true,
        ),
        conv("ValueConv", balance, &[json!("x 64")], false),
        conv(
            "PrintConv",
            firmware,
            &[
                iv(0x1000),
                iv(0x1010),
                iv(0x12),
                iv(0),
                iv(0xffff_ffff),
                Value::Null,
            ],
            true,
        ),
        conv("PrintConv", firmware, &[json!("1 2")], false),
        conv(
            "ValueConv",
            lens,
            &[
                json!("0 0 1 0 0 0"),
                json!("2 0 36 16 0 0"),
                json!("65522 0 2 16 0 0"),
                json!("1 2 3 4"),
            ],
            true,
        ),
        conv(
            "ValueConv",
            lens,
            &[json!("1 2 3"), json!("a b c d"), Value::Null],
            false,
        ),
        conv(
            "ValueConv",
            extender,
            &[json!("0 0 4 0 0 0"), json!("0 0 16 0 0 0")],
            true,
        ),
        conv("ValueConv", extender, &[json!("1 2")], false),
    ]
    .concat_cases();
    // the strings the evaluator runs
    for (kind, text, values) in [
        (
            "ValueConv",
            "abs($val)<100 ? 2**(-$val) : 0",
            vec![json!("6.5"), json!("-3"), iv(100), json!("-100.5")],
        ),
        (
            "ValueConv",
            "100 * 2 ** ($val - 5)",
            vec![json!("5"), json!("6.3")],
        ),
        (
            "PrintConv",
            "int($val * 100 + 0.5) / 100",
            vec![json!("123.4567"), iv(100)],
        ),
        (
            "ValueConv",
            "$val ? sqrt(2)**($val/256) : 0",
            vec![iv(0), iv(925), iv(1024)],
        ),
        (
            "PrintConv",
            r#"sprintf("0x%x",$val)"#,
            vec![iv(0), iv(16515)],
        ),
        ("PrintConv", r#""$val mm""#, vec![json!("21.633")]),
    ] {
        cases.extend(conv(kind, text, &values, true));
    }
    check_cases(&cases);
}

/// Joins lists of cases (`ExprCase` isn't `Clone`, which `concat` needs).
trait ConcatCases {
    fn concat_cases(self) -> Vec<ExprCase>;
}

impl<const N: usize> ConcatCases for [Vec<ExprCase>; N] {
    fn concat_cases(self) -> Vec<ExprCase> {
        self.into_iter().flatten().collect()
    }
}

#[test]
fn camera_settings_strings_match_perl() {
    let area_value = r"$val =~ s/\S* //; $val";
    let area = r#"
            return 'n/a' if $val =~ /undef/;
            sprintf("(%d%%,%d%%) (%d%%,%d%%)", map {$_ * 100} split(" ",$val));
        "#;
    let range = r#"my @v=split " ",$val; "$v[0] (min $v[1], max $v[2])""#;
    let panorama = r#"
            my ($a,$b) = split ' ',$val;
            return 'Off' unless $a;
            my %a = (
                1 => 'Left to Right',
                2 => 'Right to Left',
                3 => 'Bottom to Top',
                4 => 'Top to Bottom',
            );
            return(($a{$a} || "Unknown ($a)") . ', Shot ' . $b);
        "#;
    let reading = r#"my @a=split(" ",$val); $_ /= 10 foreach @a; "@a""#;
    let reading_print = r"$val=~s/(\S+) (\S+)/$1 m, $2 ft/; $val";
    let roll = r#"$val=~s/ 1$// ? -$val/10 : "n/a""#;
    let pitch = r#"$val =~ s/ 1$// ? $val / 10 : "n/a""#;
    let angles = [
        json!("-13 1"),
        json!("25 1"),
        json!("0 1"),
        json!("0 0"),
        json!("0"),
        Value::Null,
    ];
    let cases = [
        conv(
            "ValueConv",
            area_value,
            &[
                json!("undef 0.5 0.5 0.25 0.75"),
                json!("one"),
                json!(""),
                Value::Null,
            ],
            true,
        ),
        conv(
            "PrintConv",
            area,
            &[
                json!("0.5 0.5 0.29 0.75"),
                json!("undef undef undef undef"),
                json!("0 0 1 1"),
            ],
            true,
        ),
        conv(
            "PrintConv",
            area,
            &[json!("0.5 0.5"), json!("0 0 0 0 0"), Value::Null],
            false,
        ),
        conv(
            "PrintConv",
            range,
            &[
                json!("0 -2 2"),
                json!("1 2"),
                json!("1 2 3 4"),
                json!(""),
                Value::Null,
            ],
            true,
        ),
        conv(
            "PrintConv",
            panorama,
            &[
                json!("0 0"),
                json!("1 3"),
                json!("4 1"),
                json!("9 2"),
                iv(2),
                Value::Null,
            ],
            true,
        ),
        conv(
            "ValueConv",
            reading,
            &[json!("12 39"), json!("-5 0"), iv(7), json!(""), Value::Null],
            true,
        ),
        conv(
            "PrintConv",
            reading_print,
            &[json!("1.2 3.9"), json!("7"), iv(7), Value::Null],
            true,
        ),
        conv("ValueConv", roll, &angles, true),
        conv("ValueConv", pitch, &angles, true),
        conv("ValueConv", roll, &[json!("x 1")], false),
        conv("PrintConv", "\"Partial Color $val\"", &[iv(3)], true),
        conv(
            "PrintConv",
            r#"$val ? $val : "Auto""#,
            &[iv(0), iv(5300)],
            true,
        ),
    ]
    .concat_cases();
    check_cases(&cases);
}

const DRIVE_MODE: &str = r#"
            my ($a,$b,$c,$d,$e,$f) = split ' ',$val;
            if ($b) {
                $b = ', Shot ' . $b;
            } else {
                $b = '';
            }
            if (not defined $e or $e == 4) {   #KG: personally, I'd like to skip 'Electronic shutter' since this is the defacto default setting
                $e = '';
            } else {
                $e = '; ' . ({ 0 => 'Mechanical shutter' , 2 => 'Anti-shock' }->{$e} || "Unknown ($e)");
            }
            if ($a == 5 and defined $c) {
                $a = DecodeBits($c, { #6
                    0 => 'AE',
                    1 => 'WB',
                    2 => 'FL',
                    3 => 'MF',
                    4 => 'ISO', #forum8906
                    5 => 'AE Auto', #forum8906
                    6 => 'Focus', #PH
                }) . ' Bracketing';
                $a =~ s/, /+/g;
            } elsif ($f) { #25
                  # for newer models (E-M1 and later) look at byte 6 for other shooting modes
                  my %f = (
                      # Mechanical shutter modes
                      0x01 => 'Single Shot',
                      0x02 => 'Sequential L',
                      0x03 => 'Sequential H',
                      0x07 => 'Sequential',
                      # Anti-shock modes
                      0x11 => 'Single Shot',
                      0x12 => 'Sequential L',
                      0x13 => 'Sequential H',
                      0x14 => 'Self-Timer 12 sec',
                      0x15 => 'Self-Timer 2 sec',
                      0x16 => 'Custom Self-Timer',
                      0x17 => 'Sequential',
                      # Electronical shutter modes
                      0x21 => 'Single Shot',
                      0x22 => 'Sequential L',
                      0x23 => 'Sequential H',
                      0x24 => 'Self-Timer 2 sec',
                      0x25 => 'Self-Timer 12 sec',
                      0x26 => 'Custom Self-Timer',
                      0x27 => 'Sequential',
                      0x28 => 'Sequential SH1',
                      0x29 => 'Sequential SH2',
                      0x30 => 'HighRes Shot',  # only E-M models
                      0x41 => 'ProCap H',
                      0x42 => 'ProCap L',
                      0x43 => 'ProCap',
                      0x48 => 'ProCap SH1',
                      0x49 => 'ProCap SH2',
                  );
                  $a = $f{$f} || "Unknown ($f)";
            } else {
                  my %a = (
                      0 => 'Single Shot',
                      1 => 'Continuous Shooting',
                      2 => 'Exposure Bracketing',
                      3 => 'White Balance Bracketing',
                      4 => 'Exposure+WB Bracketing', #6
                  );
                  $a = $a{$a} || "Unknown ($a)";
            }
            return "$a$b$e";
        "#;

#[test]
fn drive_mode_matches_perl() {
    let mut values: Vec<Value> = [
        "",
        "0",
        "1 2",
        "5",
        "5 1",
        "5 3 3",
        "5 0 0",
        "5 2 255",
        "6 1",
        "0 0 0 0 0",
        "0 1 0 0 2",
        "0 0 0 0 3",
        "5 1 9 0 4 17",
    ]
    .iter()
    .map(|s| json!(s))
    .collect();
    values.push(Value::Null);
    // every shooting mode, and the numbers between them
    values.extend((0..0x50).map(|mode| json!(format!("1 0 0 0 4 {mode}"))));
    let mut cases = conv("PrintConv", DRIVE_MODE, &values, true);
    let words = [json!("x 0"), json!("0 0 0 0 x")];
    cases.extend(conv("PrintConv", DRIVE_MODE, &words, false));
    check_cases(&cases);
}

#[test]
fn custom_saturation_matches_perl() {
    let text = r#"
            my ($a,$b,$c)=split ' ',$val;
            if ($self->{Model} =~ /^E-1\b/) {
                $a-=$b; $c-=$b;
                return "CS$a (min CS0, max CS$c)";
            } else {
                return "$a (min $b, max $c)";
            }
        "#;
    let mut cases = Vec::new();
    for (model, val, runs) in [
        (json!("E-1"), json!("2 0 4"), true),
        (json!("E-1"), json!("1 -1 3"), true),
        (json!("E-1"), json!("1 2"), false),
        (json!("E-10"), json!("1 -1 3"), true),
        (json!("E-M1"), json!("0 -2 2"), true),
        (json!("E-M1"), json!("0 -2"), true),
        (json!("E-M1"), json!(""), true),
        (json!("E-M1"), Value::Null, true),
        (Value::Null, json!("0 -2 2"), true),
    ] {
        cases.push(ExprCase {
            kind: "PrintConv",
            sub: GET_VALUE,
            text,
            vars: json!({ "$val": val }),
            members: json!({ "Model": model }),
            runs,
        });
    }
    check_cases(&cases);
}

#[test]
fn focus_info_strings_match_perl() {
    let distance = r#"
            my ($a,$b) = split ' ',$val;
            return 0 if $a == 0xffffffff;
            return $a / 1000;
        "#;
    let flash = r#"
            my ($a,$b) = split ' ',$val;
            return 'Off' unless $a;
            $b = ($b == 1) ? 'Full' : "1/$b";
            return "On ($b strength)";
        "#;
    let stabilization = r#"
            $val =~ /^\0{4}/ ? 'Off' : 'On, ' .
            (unpack('x44C',$val) & 0x01 ? 'Mode 1' : 'Mode 2')
        "#;
    let details = r#"(($val >> 13) & 0x7) . " " . (($val >> 12) & 0x1) . " " .  (($val >> 11) & 0x1) . " " .
            #               subject detect               face and eye                  half press
                          (($val >> 8) & 0x3) . " " . (($val >> 7) & 0x1) . " " . (($val >> 5) & 0x1) . " " .
            #               eye AF                      face detect                 x-AF with MF
                          (($val >> 4) & 0x1) . " " . (($val >> 3) & 0x1) . " " . ($val & 0x7)"#;
    let block = |last: u8| {
        let mut b = vec![1; 44];
        b.push(last);
        bytes(&b)
    };
    let mut cases = [
        conv(
            "ValueConv",
            distance,
            &[
                json!("4294967295 1"),
                json!("1230 10"),
                json!("0 1"),
                iv(5),
                Value::Null,
            ],
            true,
        ),
        conv("ValueConv", distance, &[json!("x 1")], false),
        conv(
            "PrintConv",
            flash,
            &[
                json!("0 0"),
                json!("1 1"),
                json!("1 64"),
                iv(1),
                Value::Null,
            ],
            true,
        ),
        conv(
            "PrintConv",
            r#"$val=~s/ 0 0$//; "$val C""#,
            &[json!("34 0 0"), json!("34 0 1"), iv(30), Value::Null],
            true,
        ),
        conv(
            "PrintConv",
            stabilization,
            &[block(0), block(1), bytes(&[0; 45])],
            true,
        ),
        conv(
            "ValueConv",
            details,
            &[iv(0), iv(0xffff), iv(0x2911), iv(0xa8a2)],
            true,
        ),
        conv(
            "ValueConv",
            r#"($val & 0x1f) . " " . ($val & 0xffe0)"#,
            &[iv(0), iv(0x46), iv(0xffff)],
            true,
        ),
        conv("ValueConv", "84 - 3 * $val / 26", &[iv(534), iv(900)], true),
        conv("ValueConv", "$val ? $val : undef", &[iv(0), iv(9)], true),
    ]
    .concat_cases();
    for (kind, text, members, vars) in [
        (
            "RawConv",
            r#"($val or $$self{Model} ne "E-P1") ? $val : undef"#,
            json!({"Model": "E-P1"}),
            json!({"$val": iv(0)}),
        ),
        (
            "RawConv",
            r#"($val or $$self{Model} ne "E-P1") ? $val : undef"#,
            json!({"Model": "E-P2"}),
            json!({"$val": iv(0)}),
        ),
        (
            "RawConv",
            r#"($val and $val ne "-32768") ? $val : undef"#,
            json!({}),
            json!({"$val": iv(-32768)}),
        ),
        (
            "RawConv",
            "$$self{ImageStabilization} = $val",
            json!({}),
            json!({"$val": iv(2)}),
        ),
    ] {
        cases.push(ExprCase {
            kind,
            sub: "Image::ExifTool::FoundTag",
            text,
            vars,
            members,
            runs: true,
        });
    }
    check_cases(&cases);
}

/// Call an anonymous sub of Olympus.pm for each value, in Perl (`text`
/// names it) and through its port.
fn check_code(
    line: u32,
    site: EvalSite,
    text: &'static str,
    conv: &Scalar,
    camera_type: Option<&str>,
    values: &[Value],
) {
    let members = match camera_type {
        Some(t) => json!({ "CameraType": t }),
        None => json!({}),
    };
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind: "PrintConv",
            sub: GET_VALUE,
            text,
            vars: json!({"$val": v}),
            members: members.clone(),
            runs: true,
        })
        .collect();
    let none = Path::new("/nonexistent");
    for (v, perl) in values.iter().zip(perl_expr_results(&cases)) {
        assert!(perl.get("die").is_none(), "{text} {v}: {perl}");
        let val = decode(v, none).unwrap();
        let mut reader = TestReader::new(argv_options());
        reader.all_recorded = true;
        if let Some(t) = camera_type {
            expr::Reader::set_member(&mut reader, b"CameraType", Scalar::from(t));
        }
        let mut env = EvalEnv {
            reader: &mut reader,
            vars: match site {
                EvalSite::Other => Vars::Other {
                    val,
                    conv: conv.clone(),
                },
                _ => Vars::Conv {
                    val,
                    tag: Scalar::Undef,
                    val_list: vec![],
                    prt: vec![],
                    raw: vec![],
                },
            },
        };
        let code = CodeRef::Anon {
            file: "Image/ExifTool/Olympus.pm".into(),
            line,
        };
        let result = expr::call_code(site, &code, &mut env);
        drop(env);
        let warnings: Vec<String> = perl["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| strip_location(w.as_str().unwrap()))
            .collect();
        let expected = decode(&perl["result"], none).unwrap();
        match &result {
            Ok(r) => assert!(
                same_value(r, &expected) && warnings == reader.warnings,
                "{text} {v}: {r:?} {:?}; Perl {perl}",
                reader.warnings
            ),
            Err(PerlError::Unsupported(why)) => panic!("{text} {v}: Unsupported {why}"),
            Err(e) => panic!("{text} {v}: {e:?}; Perl {perl}"),
        }
    }
}

#[test]
fn main_subs_match_perl() {
    let mut values: Vec<Value> = [
        "0 0 0", "1 2 3", "2 5 4", "3 1 2", "4 0 5", "1 2", "0 0 0 7",
    ]
    .iter()
    .map(|s| json!(s))
    .collect();
    values.push(Value::Null);
    check_code(
        685,
        EvalSite::PrintConv,
        "require Image::ExifTool::Olympus; \
         &{$Image::ExifTool::Olympus::Main{0x200}{PrintConv}}($val, $self)",
        &Scalar::Undef,
        None,
        &values,
    );
    let mut values: Vec<Value> = (0..40).map(iv).collect();
    values.extend([json!("1 2"), Value::Null]);
    for camera_type in ["", "SX756", "SX151", "SX1512", "D4322", "D4321", "SR84"] {
        check_code(
            709,
            EvalSite::PrintConv,
            "require Image::ExifTool::Olympus; \
             &{$Image::ExifTool::Olympus::Main{0x201}{PrintConv}}($val, $self)",
            &Scalar::Undef,
            Some(camera_type),
            &values,
        );
    }
}

#[test]
fn other_subs_match_perl() {
    let values = [json!("0 1 undef"), json!(""), Value::Null];
    for (line, text) in [
        (
            2032,
            "require Image::ExifTool::Olympus; \
             &{$Image::ExifTool::Olympus::CameraSettings{0x405}{PrintConv}{OTHER}}($val, undef, undef)",
        ),
        (
            2043,
            "require Image::ExifTool::Olympus; \
             &{$Image::ExifTool::Olympus::CameraSettings{0x406}{PrintConv}{OTHER}}($val, undef, undef)",
        ),
    ] {
        check_code(line, EvalSite::Other, text, &Scalar::Undef, None, &values);
    }
    // (the entries of the table's PrintConv with a "*")
    let conv = PerlHash::from([
        (b"1 *".to_vec(), Scalar::from("Live Composite (* images)")),
        (b"4 *".to_vec(), Scalar::from("Live Time/Bulb (* images)")),
        (b"9 *".to_vec(), Scalar::from("Focus-stacked (* images)")),
    ]);
    let mut values: Vec<Value> = ["1 12", "4 3", "9 15", "2 3", "9", "1 2 3", "", "9 x"]
        .iter()
        .map(|s| json!(s))
        .collect();
    values.push(Value::Null);
    check_code(
        2659,
        EvalSite::Other,
        "require Image::ExifTool::Olympus; \
         my $conv = $Image::ExifTool::Olympus::CameraSettings{0x804}{PrintConv}; \
         &{$$conv{OTHER}}($val, undef, $conv)",
        &Scalar::new_hash(conv),
        None,
        &values,
    );
}

fn check_sub(sub: &'static str, args: &[Value], unsupported: usize) {
    let cases: Vec<HarnessCase> = args.iter().map(|a| case(sub, a.clone())).collect();
    let (failures, count) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(count, unsupported);
}

#[test]
fn subs_match_perl() {
    let zuiko = "Olympus Zuiko Digital ED 50-200mm F2.8-3.5";
    check_sub(
        "Image::ExifTool::Olympus::ExtenderStatus",
        &[
            json!(["0 00", zuiko, "2.8"]),
            json!(["0", zuiko, "2.8"]),
            json!(["", zuiko, "2.8"]),
            json!([null, zuiko, "2.8"]),
            json!(["0 10", zuiko, "2.8"]),
            json!(["0 04", zuiko, "2.8"]),
            json!(["0 04", zuiko, "3.0"]),
            json!(["0 04", zuiko, "3.01"]),
            json!(["0 04", zuiko, "4.9"]),
            json!(["0 04", "Unknown (0 99 10)", "4.9"]),
            json!(["0 04", null, "4.9"]),
            json!(["0 04", zuiko, null]),
            // not up to 8 hex digits, and not a number
            json!(["0 zz", zuiko, "2.8"]),
            json!(["0 123456789", zuiko, "2.8"]),
            json!(["0 04", zuiko, "x"]),
        ],
        3,
    );
    check_sub(
        "Image::ExifTool::Olympus::PrintAFAreas",
        &[
            json!(["0 0 0"]),
            json!([""]),
            json!([null]),
            json!(["913916549"]),
            json!(["913916549 0 2038007173 3178875269"]),
            json!(["1 4294967295 16909060"]),
            json!(["5000000000 -1"]),
            json!(["x"]),
        ],
        1,
    );
}
