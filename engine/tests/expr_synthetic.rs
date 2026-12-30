//! The expression evaluator against Perl on inputs the corpus doesn't reach:
//! undefined operands (Perl's `Use of uninitialized value` warnings, with
//! their variable names), dies, missing and redundant `sprintf` arguments,
//! string negation, member assignment through `?:`, and near misses of the
//! corpus expressions.
//!
//! Perl's side is `tests/perl/expr_eval.pl`, which evaluates each text with
//! `eval STRING` in the site's package under `use strict` and `$^W = 1`, as
//! vendored ExifTool does. Each case is replayed through the same
//! comparison as the trace goldens (`tests/expr/support.rs`).

#[path = "expr/support.rs"]
mod support;

use std::rc::Rc;

use serde_json::{json, Value};
use support::{argv_options, check_expr_cases, project_root, replay, ExprCase, Outcome};

fn conv(text: &'static str, vars: Value, runs: bool) -> ExprCase {
    ExprCase {
        kind: "PrintConv",
        sub: "Image::ExifTool::GetValue",
        text,
        vars,
        members: json!({}),
        runs,
    }
}

fn rawconv(text: &'static str, vars: Value, members: Value, runs: bool) -> ExprCase {
    ExprCase {
        kind: "RawConv",
        sub: "Image::ExifTool::FoundTag",
        text,
        vars,
        members,
        runs,
    }
}

fn condition(text: &'static str, vars: Value, members: Value, runs: bool) -> ExprCase {
    ExprCase {
        kind: "Condition",
        sub: "Image::ExifTool::GetTagInfo",
        text,
        vars,
        members,
        runs,
    }
}

fn hook(text: &'static str, vars: Value, members: Value, runs: bool) -> ExprCase {
    ExprCase {
        kind: "Hook",
        sub: "Image::ExifTool::ProcessBinaryData",
        text,
        vars,
        members,
        runs,
    }
}

fn site_case(
    kind: &'static str,
    sub: &'static str,
    text: &'static str,
    vars: Value,
    runs: bool,
) -> ExprCase {
    ExprCase {
        kind,
        sub,
        text,
        vars,
        members: json!({}),
        runs,
    }
}

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn nv(f: f64) -> Value {
    json!({ "nv": format!("{f}") })
}

fn arr(items: Value) -> Value {
    json!({ "array": items })
}

fn cases() -> Vec<ExprCase> {
    let undef = Value::Null;
    vec![
        conv("$val + 4", json!({"$val": undef}), true),
        conv("$val + 4", json!({"$val": "abc"}), false),
        conv("$val + 4", json!({"$val": " 12 "}), true),
        conv(
            "$val[1] * ($val[2] ? $val[2] : 1)",
            json!({"@val": arr(json!([null, null, null]))}),
            true,
        ),
        conv(
            "$val[1] * ($val[2] ? $val[2] : 1)",
            json!({"@val": arr(json!([null, iv(3), iv(0)]))}),
            true,
        ),
        conv(
            "sprintf(\"%.1f mm\", $val[0])",
            json!({"@val": arr(json!([null]))}),
            true,
        ),
        conv(
            "sprintf(\"%d.%.2d\", split(\" \",$val))",
            json!({"$val": "1 2 3"}),
            true,
        ),
        conv(
            "sprintf(\"%d.%.2d\", split(\" \",$val))",
            json!({"$val": "7"}),
            true,
        ),
        conv(
            "sprintf(\"%d.%.2d\", split(\" \",$val))",
            json!({"$val": "  4   5 "}),
            true,
        ),
        conv(
            "\"$val[0] $val[1]\"",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "\"$val[0] $val[1]Z\"",
            json!({"@val": arr(json!(["2020:01:02", "03:04:05"]))}),
            true,
        ),
        conv("$val == 3 or $val == 4", json!({"$val": undef}), true),
        conv(
            "$val > 655.345 ? \"inf\" : \"$val m\"",
            json!({"$val": iv(700)}),
            true,
        ),
        conv(
            "$val > 655.345 ? \"inf\" : \"$val m\"",
            json!({"$val": nv(3.5)}),
            true,
        ),
        conv(
            "$val > 655.345 ? \"inf\" : \"$val m\"",
            json!({"$val": undef}),
            true,
        ),
        conv("2 ** ($val / 2)", json!({"$val": iv(-3)}), true),
        conv("2 ** ($val / 2)", json!({"$val": undef}), true),
        conv("exp($val/32*log(2))*100", json!({"$val": iv(64)}), true),
        conv("exp($val/32*log(2))*100", json!({"$val": iv(-32)}), true),
        conv("log($val)", json!({"$val": iv(0)}), true),
        conv("$val / 0", json!({"$val": iv(1)}), true),
        conv(
            "abs($val)<100 ? 1/(2**$val) : 0",
            json!({"$val": iv(3)}),
            true,
        ),
        conv(
            "int($val * 100 + 0.5) / 100",
            json!({"$val": nv(1.005)}),
            true,
        ),
        conv(
            "$val & 0x01 ? \"Embedded, \" : \"Not Embedded, \"",
            json!({"$val": iv(3)}),
            true,
        ),
        conv(
            "($val >> 8).\".\".(($val & 0xf0)>>4).\".\".($val & 0x0f)",
            json!({"$val": iv(0x1234)}),
            true,
        ),
        conv(
            "join(\" \",unpack(\"C*\", $val))",
            json!({"$val": {"bytes": "0102ff"}}),
            true,
        ),
        conv(
            "unpack(\"N\",$val)",
            json!({"$val": {"bytes": "000102ff05"}}),
            true,
        ),
        conv("unpack(\"H*\", $val)", json!({"$val": undef}), true),
        conv(
            "$val[1] ? $val[1] : $val[($val[0] || 0) + 2]",
            json!({"@val": arr(json!([iv(1), iv(0), iv(5), iv(6)]))}),
            true,
        ),
        conv(
            "$val[1] ? $val[1] : $val[($val[0] || 0) + 2] + 1",
            json!({"@val": arr(json!([iv(9), iv(0)]))}),
            true,
        ),
        conv(
            "sprintf(\"%.*f\", ($val >= 1 ? 1 : ($val >= 0.001 ? 3 : 6)), $val)",
            json!({"$val": nv(0.0123)}),
            true,
        ),
        conv("-$val", json!({"$val": "abc"}), true),
        conv("-$val", json!({"$val": "-abc"}), true),
        conv("-$val", json!({"$val": undef}), true),
        conv("-$val", json!({"$val": "12"}), true),
        conv("\"\\0\" x 16", json!({}), true),
        conv("$val x 2", json!({"$val": undef}), true),
        conv("lc $val", json!({"$val": "ABC"}), true),
        conv("lc $val", json!({"$val": undef}), true),
        conv(
            "defined $val[1] ? 1 : 0",
            json!({"@val": arr(json!([iv(1)]))}),
            true,
        ),
        conv(
            "$val eq \"7\" ? \"Bulb\" : ($val[0] ? $prt[0] : $prt[1])",
            json!({"$val": undef, "@val": arr(json!([iv(0)])), "@prt": arr(json!(["a", "b"]))}),
            true,
        ),
        conv("\\$val", json!({"$val": "x"}), true),
        conv(
            "length($val) > 32 ? \\$val : $val",
            json!({"$val": "short"}),
            true,
        ),
        conv("substr($val, 10)", json!({"$val": "short"}), true),
        conv("$val ? $val : undef", json!({"$val": "0.0"}), true),
        conv("undef", json!({}), true),
        conv("0x7fff + 1e10", json!({}), true),
        conv("$val - 128", json!({"$val": iv(0)}), true),
        conv(
            "sqrt(24*24+36*36) / ($val * 1440)",
            json!({"$val": nv(0.5)}),
            true,
        ),
        conv("$val * 25.4 / 1000", json!({"$val": iv(7)}), true),
        conv(
            "100*exp((($val-411)/96)*log(2))",
            json!({"$val": iv(500)}),
            true,
        ),
        conv(
            "sprintf(\"%.4x%.5d\",$val>>16,$val&0xffff)",
            json!({"$val": iv(0x12345678)}),
            true,
        ),
        conv(
            "$val[0]&(1<<14)? 1 : 0",
            json!({"@val": arr(json!([iv(0x4000)]))}),
            true,
        ),
        conv(
            "$val =~ /^(inf|undef)$/ ? $val : \"${val} m\"",
            json!({"$val": "inf"}),
            true,
        ),
        conv(
            "$val =~ /^(inf|undef)$/ ? $val : \"${val} m\"",
            json!({"$val": "inf\n"}),
            true,
        ),
        conv(
            "$val =~ /^(inf|undef)$/ ? $val : \"${val} m\"",
            json!({"$val": undef}),
            true,
        ),
        conv(
            "$val[1] =~ /^S/i ? -$val[0] : $val[0]",
            json!({"@val": arr(json!([nv(1.5), "s"]))}),
            true,
        ),
        conv(
            "$val=~/^.{4}([^\\0]+)/s ? $1 : undef",
            json!({"$val": {"bytes": "41424344450a4600"}}),
            true,
        ),
        conv("$val % 0", json!({"$val": iv(5)}), true),
        conv(
            "Image::ExifTool::Exif::NoSuchSub($val)",
            json!({"$val": iv(5)}),
            false,
        ),
        // nonexistent elements read as the shared undef, which Perl names only
        // when no other operand involves a variable
        conv(
            "\"$val[5] $val[6]\"",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "\"$val[5] $val[0]\"",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "\"$val[0] $val[9]\"",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "sprintf(\"%s %s\", $val[7], $val[8])",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "sprintf(\"%s %s\", $val[0], $val[8])",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "join(\" \", $val[7], $val[8])",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$val[7] + $val[8]",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$val[0] + $val[1]",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$val + $val[0]",
            json!({"$val": null, "@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$val[5] + 1",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$val[5] * ($val[6] ? 1 : 2)",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$val[3] * ($val[2] ? $val[2] : 1)",
            json!({"@val": arr(json!([null, "x"]))}),
            true,
        ),
        conv(
            "$val[0] * ($val[1] ? $val[1] : 1)",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$val[($val[0]||0)+3] * 2",
            json!({"@val": arr(json!([null, null]))}),
            true,
        ),
        conv(
            "$prt[3] . ($val[2] ? \" x\" : \"\")",
            json!({"@val": arr(json!([null, null])), "@prt": arr(json!([]))}),
            true,
        ),
        conv(
            "sprintf(\"%.4d:%.2d:%.2d %.2d:%.2d:%.2d\",split(\" \",$val));",
            json!({"$val": "2020 1"}),
            true,
        ),
        // found in review: Perl's sprintf reads an undefined argument twice
        // when the whole format is "%.0f"; length() of undef is named after
        // its operand; `${name}` ends the interpolation
        conv("sprintf(\"%.0f\",$val)", json!({"$val": null}), true),
        conv("sprintf(\"%.0f%%\",$val)", json!({"$val": null}), true),
        conv(
            "length($val) > 32 ? \\$val : $val",
            json!({"$val": null}),
            true,
        ),
        conv(
            "length($val[1]) + 1",
            json!({"@val": arr(json!([iv(1)]))}),
            true,
        ),
        conv("\"(${val}[1])\"", json!({"$val": "S"}), true),
        conv("$val x 0", json!({"$val": null}), true),
        conv(
            "$val x $val[0]",
            json!({"$val": null, "@val": arr(json!([iv(0)]))}),
            true,
        ),
        conv("$val x -1", json!({"$val": "a"}), false),
        conv("join(\",\", ($val) x 3)", json!({"$val": "a"}), false),
        conv(
            "join(\" \", reverse split(\" \", $val))",
            json!({"$val": "3 2 1"}),
            true,
        ),
        conv(
            "join(\" \", reverse split(\" \", $val))",
            json!({"$val": ""}),
            true,
        ),
        conv(
            "join(\" \", reverse split(\" \", $val))",
            json!({"$val": null}),
            false,
        ),
        conv("reverse(\"ab\", $val)", json!({"$val": "cd"}), false),
        conv("($val, 1)", json!({"$val": "a"}), false),
        conv("\"x$#val\"", json!({"@val": arr(json!([iv(1)]))}), false),
        conv("\"a$ b\"", json!({}), false),
        conv("1.2.3", json!({}), false),
        rawconv(
            "$$val{0}",
            json!({"$val": arr(json!([iv(1)]))}),
            json!({}),
            true,
        ),
        rawconv(
            "$$val{0}",
            json!({"$val": "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}),
            json!({}),
            true,
        ),
        rawconv("$$val{0}", json!({"$val": "short"}), json!({}), true),
        site_case(
            "RawConv",
            "Image::ExifTool::HandleTag",
            "$val[0]",
            json!({"@val": arr(json!([iv(1)]))}),
            false,
        ),
        site_case(
            "ChangeBase",
            "Image::ExifTool::Exif::ProcessExif",
            "$dirStart + $dataPos",
            json!({"$dirStart": iv(10), "$dataPos": iv(3)}),
            true,
        ),
        rawconv(
            "$$self{FocalUnits} = $val",
            json!({"$val": iv(1)}),
            json!({}),
            true,
        ),
        rawconv(
            "$val ? $$self{LensType}=$val : undef",
            json!({"$val": iv(0)}),
            json!({}),
            true,
        ),
        rawconv(
            "$$self{Make} ? $val : $$self{Make} = $val",
            json!({"$val": "Canon"}),
            json!({"Make": ""}),
            true,
        ),
        rawconv(
            "$$self{Make} ? $val : $$self{Make} = $val",
            json!({"$val": "Other"}),
            json!({"Make": "Canon"}),
            true,
        ),
        rawconv(
            "($$self{FocusDistanceUpper} = $val) || undef",
            json!({"$val": iv(0)}),
            json!({}),
            true,
        ),
        rawconv(
            "$$self{FacesDetected} < 3 ? undef : $val",
            json!({"$val": iv(2)}),
            json!({}),
            true,
        ),
        rawconv(
            "$val ? $$self{JFIFThumbnailWidth} = $val : undef",
            json!({"$val": iv(160)}),
            json!({}),
            true,
        ),
        // QuickTime MovieHeader's Hook (both versions); a Hook's warnings go
        // to stderr, so an undefined $varSize would be Unsupported
        hook(
            "$$self{MovieHeaderVersion} and $format = \"int64u\", $varSize += 4",
            json!({"$format": "int32u", "$varSize": iv(0)}),
            json!({"MovieHeaderVersion": iv(1)}),
            true,
        ),
        hook(
            "$$self{MovieHeaderVersion} and $format = \"int64u\", $varSize += 4",
            json!({"$format": "int32u", "$varSize": iv(0)}),
            json!({"MovieHeaderVersion": iv(0)}),
            true,
        ),
        hook(
            "$$self{MovieHeaderVersion} and $format = \"int64u\", $varSize += 4",
            json!({"$format": "int32u", "$varSize": null}),
            json!({"MovieHeaderVersion": iv(1)}),
            true,
        ),
        conv("$val .= \"x\"", json!({"$val": null}), true),
        condition("$count == 582", json!({"$count": undef}), json!({}), true),
        condition(
            "$format eq \"int32u\" and ($count == 138 or $count == 148)",
            json!({"$format": "int32u", "$count": iv(148)}),
            json!({}),
            true,
        ),
        condition(
            "$$self{ColorDataVersion} == 4 or $$self{ColorDataVersion} == 5",
            json!({}),
            json!({"ColorDataVersion": iv(5)}),
            true,
        ),
        condition(
            "($$self{CameraInfoCount} = $count) and $$self{Model} =~ /\\b1DS?$/",
            json!({"$count": iv(10)}),
            json!({"Model": "Canon EOS-1DS"}),
            true,
        ),
        condition(
            "$$self{Model} =~ /EOS/ and $$self{Model} !~ /EOS-1DS?$/",
            json!({}),
            json!({"Model": "Canon EOS 5D"}),
            true,
        ),
        condition("$$self{Model} =~ /EOS/", json!({}), json!({}), true),
        condition(
            "$$valPt =~ /^\\0/ and $$valPt !~ /^(\\0\\0\\0\\0|\\x00\\x40\\xdc\\x05)/",
            json!({"$valPt": {"scalar_ref": {"bytes": "000102"}}}),
            json!({}),
            true,
        ),
        condition(
            "$$self{LensType} and $$self{LensType} == 124",
            json!({}),
            json!({"LensType": "124"}),
            true,
        ),
        // || and && in list context: the left operand is one scalar, and the
        // right one can be a list
        conv(
            r#"join("-", $val || split(" ", "1 2"))"#,
            json!({"$val": ""}),
            true,
        ),
        conv(
            r#"join("-", $val || split(" ", "1 2"))"#,
            json!({"$val": "a b"}),
            true,
        ),
        conv(
            r#"join("-", split(" ", $val) && split(" ", "1 2"))"#,
            json!({"$val": "a b"}),
            true,
        ),
        conv(
            r#"join("-", $val && split(" ", "1 2"))"#,
            json!({"$val": iv(0)}),
            true,
        ),
        conv(
            r#"ConvertUnixTime($val, $self->Options("QuickTimeUTC") || $$self{FileType} eq "CR3")"#,
            json!({"$val": iv(1_700_000_000)}),
            true,
        ),
        // Composite Megapixels (a hand port) with fewer than two digit runs,
        // as from a nonfinite ImageSize: the missing elements of @d are past
        // its end beside another variable, so Perl names neither
        site_case(
            "ValueConv",
            "Image::ExifTool::GetValue",
            r#"my @d = ($val =~ /\d+/g); $d[0] * $d[1] / 1000000"#,
            json!({"$val": "Inf Inf"}),
            true,
        ),
        site_case(
            "ValueConv",
            "Image::ExifTool::GetValue",
            r#"my @d = ($val =~ /\d+/g); $d[0] * $d[1] / 1000000"#,
            json!({"$val": "100 Inf"}),
            true,
        ),
        site_case(
            "ValueConv",
            "Image::ExifTool::GetValue",
            r#"my @d = ($val =~ /\d+/g); $d[0] * $d[1] / 1000000"#,
            json!({"$val": "3000 2000"}),
            true,
        ),
    ]
}

#[test]
fn evaluator_matches_perl_on_synthetic_cases() {
    let failures = check_expr_cases(&cases());
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The comparison itself: a record whose result, warnings, variables or
/// members differ from what the engine computes is reported as wrong.
#[test]
fn replay_reports_each_kind_of_difference() {
    let options = argv_options();
    let blobs = project_root().join(".cache/perl-differential/canon-all/blobs");
    let base = json!({
        "conv_type": "string", "kind": "RawConv", "site": "Image::ExifTool::FoundTag",
        "expr": "$$self{X} = $val + 1", "inputs": {"$val": iv(1)},
        "result": iv(2), "warnings": [],
        "self_reads": [{"path": ["X"], "value": {"absent": true}}],
        "self_changes": [{"path": ["X"], "before": {"absent": true}, "after": iv(2)}],
    });
    assert_eq!(replay(&base, &blobs, &options), Outcome::Pass);
    let mut wrong_result = base.clone();
    wrong_result["result"] = iv(3);
    let mut wrong_warning = base.clone();
    wrong_warning["warnings"] =
        json!(["Use of uninitialized value $val in addition (+) at (eval 1) line 1.\n"]);
    let mut wrong_member = base.clone();
    wrong_member["self_changes"][0]["after"] = iv(5);
    let mut unchanged_member = base.clone();
    unchanged_member["self_changes"] = json!([]);
    let mut wrong_var = base.clone();
    wrong_var["inputs_after"] = json!({"$val": iv(7)});
    for r in [
        wrong_result,
        wrong_warning,
        wrong_member,
        unchanged_member,
        wrong_var,
    ] {
        assert!(
            matches!(replay(&r, &blobs, &options), Outcome::Wrong(_)),
            "{r}"
        );
    }
}

/// A RawConv that returns `$val` returns the same hash, not a copy:
/// FoundTag then changes that hash through COMP_KEYS, and a copy would leave
/// the Composite tag's index pointing at itself (found by T3). Checked for a
/// hand port (Exif.pm's Composite LensID-2 RawConv) and for the evaluator.
#[test]
fn raw_conv_returning_val_keeps_the_reference() {
    use exif_oxide_engine::expr::{self, EvalEnv, EvalSite, Vars};
    use exif_oxide_engine::perl::{PerlHash, Scalar};
    let lens_id2 = r#"
            return undef if defined $val[2] and defined $val[3];
            return $val if defined $val[0] and $val[0] =~ /(mm|\d\/F)/;
            return $val if defined $val[1] and $val[1] =~ /(mm|\d\/F)/;
            return undef;
        "#;
    for text in [lens_id2, "($val[0] || $val[1]) ? $val : undef"] {
        let keys = Scalar::new_hash(PerlHash::new());
        let mut reader = support::TestReader::new(argv_options());
        let mut env = EvalEnv {
            reader: &mut reader,
            vars: Vars::RawConv {
                val: keys.clone(),
                tag: Scalar::from("LensID"),
                tag_info: Scalar::Undef,
                priority: Scalar::Undef,
                grps: Vec::new(),
                val_list: vec![Scalar::from("EF24-70mm f/2.8L USM"), Scalar::Undef],
            },
        };
        let result = expr::eval(EvalSite::FoundTagRawConv, text.as_bytes(), &mut env).unwrap();
        match (&result, &keys) {
            (Scalar::HashRef(a), Scalar::HashRef(b)) => {
                assert!(Rc::ptr_eq(a, b), "{text}: a copy of $val")
            }
            other => panic!("{text}: {other:?}"),
        }
    }
}
