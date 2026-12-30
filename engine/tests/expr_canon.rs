//! Ports of Canon.pm and CanonCustom.pm subs, and the hand ports of Canon.pm
//! table strings, against Perl: the subs through
//! tools/perl-differential/call-harness.pl, the table strings through
//! tests/perl/expr_eval.pl (as engine/tests/expr_synthetic.rs does).

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use std::path::Path;

use exif_oxide_engine::expr::{self, registry, EvalEnv, EvalSite, Vars};
use exif_oxide_engine::perl::{PerlError, Scalar};
use exif_oxide_engine::tables::CodeRef;
use harness::{case, check, perl_call};
use serde_json::{json, Value};
use support::{
    argv_options, check_expr_cases, decode, hex_encode, same_value, strip_location, ExprCase,
    TestReader,
};

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn nv(f: f64) -> Value {
    json!({ "nv": format!("{f}") })
}

fn bytes(b: &[u8]) -> Value {
    json!({ "bytes": hex_encode(b) })
}

fn arr(items: Value) -> Value {
    json!({ "array": items })
}

fn assert_ok((failures, unsupported): (Vec<String>, usize), expected_unsupported: usize) {
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(unsupported, expected_unsupported, "Unsupported results");
}

#[test]
fn canon_ev_matches_perl() {
    let mut cases = Vec::new();
    for v in [
        iv(0),
        iv(0x0c),
        iv(0x10),
        iv(0x14),
        iv(0x20),
        iv(0x2c),
        iv(-0x0c),
        iv(-0x34),
        iv(100),
        iv(-1),
        nv(7.5),
        nv(-44.25),
        json!("12"),
        json!(" -20 "),
        Value::Null,
        json!("abc"),
    ] {
        cases.push(case("Image::ExifTool::Canon::CanonEv", json!([v])));
    }
    // "abc": Perl's "isn't numeric" warning
    assert_ok(check(&cases), 1);
}

#[test]
fn camera_iso_matches_perl() {
    let mut cases = Vec::new();
    for v in [
        iv(0),
        iv(13),
        iv(14),
        iv(15),
        iv(16),
        iv(17),
        iv(18),
        iv(19),
        iv(20),
        iv(21),
        iv(0x7fff),
        iv(0x4064),
        iv(0x7ffe),
        iv(-5),
        nv(16.0),
        nv(16.5),
        json!("17"),
        Value::Null,
        json!("abc"),
    ] {
        cases.push(case("Image::ExifTool::Canon::CameraISO", json!([v])));
    }
    // the inverse conversion
    cases.push(case(
        "Image::ExifTool::Canon::CameraISO",
        json!(["100", iv(1)]),
    ));
    assert_ok(check(&cases), 2);
}

#[test]
fn print_focal_range_matches_perl() {
    let cases: Vec<_> = [
        json!([nv(35.0), nv(35.0)]),
        json!([iv(24), iv(105)]),
        json!([iv(24), iv(105), nv(1.6)]),
        json!([iv(24), iv(105), iv(0)]),
        json!([iv(18), iv(55), "1.6", "ignored"]),
        json!([nv(17.5), iv(17), nv(1.62)]),
        json!([null, null]),
        json!([null, iv(50)]),
        json!([iv(50)]),
        json!(["abc", iv(1)]),
        json!([iv(1), iv(2), "x"]),
    ]
    .into_iter()
    .map(|a| case("Image::ExifTool::Canon::PrintFocalRange", a))
    .collect();
    // "abc" and the scale "x" aren't numeric
    assert_ok(check(&cases), 2);
}

#[test]
fn print_af_points_1d_matches_perl() {
    let cases: Vec<_> = [
        bytes(&[0x04, 0x01, 0, 0, 0, 0, 0, 0]),
        bytes(&[0x4c, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
        bytes(&[0xff, 0, 0x10, 0, 0x80, 0, 0, 0x01]),
        bytes(&[0x00, 0, 0, 0, 0, 0, 0, 0]),
        bytes(&[0x05, 0, 0, 0, 0, 0, 0, 0x80]),
        bytes(&[0x90, 0x55, 0xaa, 0x55, 0xaa, 0x55, 0xaa, 0x55]),
        json!("short"),
        json!("12345678"),
        iv(12345678),
        Value::Null,
    ]
    .into_iter()
    // every focus byte, each with one of the 56 point bits set (byte b sets
    // bit b % 56), so every @focusPts value and every point position is
    // compared with Perl
    .chain((0..=255u8).map(|b| {
        let bit = usize::from(b) % 56;
        let mut v = [0u8; 8];
        v[0] = b;
        v[1 + bit / 8] = 1 << (bit % 8);
        bytes(&v)
    }))
    .map(|v| case("Image::ExifTool::Canon::PrintAFPoints1D", json!([v])))
    .collect();
    assert_ok(check(&cases), 0);
}

#[test]
fn calc_sensor_diag_matches_perl() {
    let et = json!({"object": "Image::ExifTool"});
    let extra = |x: Value, y: Value| {
        let entry = |r: Value| match r {
            Value::Null => Value::Null,
            r => json!({"hash": [["Rational", r]]}),
        };
        let mut pairs = Vec::new();
        if !x.is_null() {
            pairs.push(json!(["FocalPlaneXResolution", entry(x)]));
        }
        if !y.is_null() {
            pairs.push(json!(["FocalPlaneYResolution", entry(y)]));
        }
        json!({"TAG_EXTRA": {"hash": pairs}})
    };
    let mut cases = Vec::new();
    for (x, y) in [
        (json!("3888000/1068"), json!("2592000/710")),
        (json!("3888000/1068"), json!("2592000/1068")),
        (json!("3888000 1068"), json!("2592000 710")),
        (json!("3888001/1068"), json!("2592000/710")),
        (json!("600000/1068"), json!("2592000/710")),
        (json!("3888000/60"), json!("2592000/710")),
        (json!("3888000"), json!("2592000/710")),
        (json!("0"), json!("2592000/710")),
        (json!("3888000/1068"), Value::Null),
        (Value::Null, Value::Null),
    ] {
        let mut c = case(
            "Image::ExifTool::Canon::CalcSensorDiag",
            json!([et.clone()]),
        );
        c.members = extra(x, y);
        cases.push(c);
    }
    // no TAG_EXTRA member at all: reading it autovivifies it
    cases.push(case(
        "Image::ExifTool::Canon::CalcSensorDiag",
        json!([et.clone()]),
    ));
    assert_ok(check(&cases), 0);
}

/// Validate and ValidateAFInfo read 16-bit words in the current byte order;
/// these data read the same in both orders, which the call harness's
/// default (MM) and the test reader's (II) need.
#[test]
fn validate_matches_perl_on_byte_order_free_data() {
    let data = |b: &[u8]| json!({"scalar_ref": bytes(b)});
    let cases: Vec<_> = [
        json!([data(&[0x2c, 0x2c, 0, 0]), iv(0), iv(0x2c2c)]),
        json!([data(&[0x2c, 0x2c, 0, 0]), iv(0), iv(5), iv(0x2c2c)]),
        json!([data(&[0x2c, 0x2c, 0, 0]), iv(0), iv(5)]),
        json!([data(&[0x2c, 0x2c, 0, 0]), iv(2), iv(0)]),
        json!([data(&[0x2c, 0x2c, 0, 0]), iv(3), iv(0)]),
        json!([data(&[0x2c, 0x2c, 0, 0]), iv(9), iv(0)]),
        json!([data(&[0x2c, 0x2c]), iv(0)]),
        json!([data(&[]), iv(0), iv(1)]),
        json!([data(&[0x2c, 0x2c]), iv(0), Value::Null]),
    ]
    .into_iter()
    .map(|a| case("Image::ExifTool::Canon::Validate", a))
    .collect();
    assert_ok(check(&cases), 0);
    let af: Vec<_> = [
        json!([data(&[0; 30]), iv(0), iv(20)]),
        json!([data(&[0; 30]), iv(0), iv(30)]),
        json!([data(&[1, 1, 0, 0]), iv(0), iv(30)]),
        json!([data(&[0; 30]), iv(0), Value::Null]),
    ]
    .into_iter()
    .map(|a| case("Image::ExifTool::Canon::ValidateAFInfo", a))
    .collect();
    assert_ok(check(&af), 0);
}

/// Calls a helper with the call harness set to little-endian byte order,
/// which the test reader reports, and compares the result, die and
/// warnings.
fn check_little_endian(sub: &'static str, arg_lists: &[Value]) -> Vec<String> {
    let requests: Vec<Value> = arg_lists
        .iter()
        .enumerate()
        .map(|(i, a)| json!({"id": i, "sub": sub, "args": a, "byte_order": "II", "require": ["Image::ExifTool::Canon"]}))
        .collect();
    let responses = perl_call(&requests);
    let helper = registry::helper(sub).expect("ported");
    let none = Path::new("/nonexistent");
    let mut failures = Vec::new();
    for (a, resp) in arg_lists.iter().zip(&responses) {
        let args: Vec<Scalar> = a
            .as_array()
            .unwrap()
            .iter()
            .map(|v| decode(v, none).unwrap())
            .collect();
        let mut reader = TestReader::new(argv_options());
        reader.all_recorded = true;
        let mut env = EvalEnv {
            reader: &mut reader,
            vars: Vars::SelfOnly,
        };
        let result = expr::at_site(EvalSite::PrintConv, || (helper.port)(&mut env, &args));
        drop(env);
        let perl_warnings: Vec<String> = resp["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| strip_location(w.as_str().unwrap()))
            .collect();
        let same = match (&result, resp.get("die")) {
            (Ok(v), None) => same_value(v, &decode(&resp["result"], none).unwrap()),
            (Err(PerlError::Die(m)), Some(d)) => *m == strip_location(d.as_str().unwrap()),
            _ => false,
        };
        if !same || perl_warnings != reader.warnings {
            failures.push(format!(
                "{sub} {a}: {result:?} {:?}; Perl {resp}",
                reader.warnings
            ));
        }
    }
    failures
}

#[test]
fn validate_matches_perl_little_endian() {
    let data = |b: &[u8]| json!({"scalar_ref": bytes(b)});
    let mut failures = check_little_endian(
        "Image::ExifTool::Canon::Validate",
        &[
            json!([data(&[0x2c, 0x00, 0, 0]), iv(0), iv(0x2c)]),
            json!([data(&[0, 0, 0x5c, 0x01]), iv(2), iv(0x15c), iv(0x2c)]),
            json!([data(&[0, 0, 0x5c, 0x01]), iv(2), iv(0x5c)]),
            json!([data(&[0x2c, 0x00]), iv(5), iv(0x2c)]),
        ],
    );
    // AFInfo: NumAFPoints, ValidAFPoints, CanonImageWidth/Height,
    // AFImageWidth/Height
    let af = |words: [u16; 6], size: i64| {
        let b: Vec<u8> = words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .chain([0u8; 12])
            .collect();
        json!([data(&b), iv(0), iv(size)])
    };
    failures.extend(check_little_endian(
        "Image::ExifTool::Canon::ValidateAFInfo",
        &[
            af([9, 9, 3072, 2304, 3072, 2304], 24),
            af([9, 9, 3000, 2000, 3000, 2000], 24),
            af([9, 9, 2304, 3072, 0, 0], 24),
            af([7, 7, 1600, 1200, 400, 300], 24),
            af([7, 7, 1601, 1100, 1601, 1100], 24),
            af([7, 7, 1601, 1100, 1100, 1601], 24),
            af([7, 7, 1601, 1100, 0, 1100], 24),
            af([7, 7, 1601, 1601, 50, 60], 24),
            af([7, 7, 1601, 1100, 50, 60], 24),
            af([7, 7, 0, 1100, 50, 60], 24),
            af([8, 7, 1600, 1200, 400, 300], 24),
            af([45, 45, 1600, 1200, 400, 300], 23),
        ],
    ));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Calls a named code reference through the call harness and through
/// `expr::call_code` at a conversion site, and compares the result and
/// warnings.
fn check_code_ref(sub: &'static str, site: EvalSite, values: &[Value]) -> (Vec<String>, usize) {
    let module = sub.rsplit_once("::").unwrap().0;
    let requests: Vec<Value> = values
        .iter()
        .enumerate()
        .map(|(i, v)| json!({"id": i, "sub": sub, "args": [v], "require": [module]}))
        .collect();
    let responses = perl_call(&requests);
    let none = Path::new("/nonexistent");
    let (mut failures, mut unsupported) = (Vec::new(), 0);
    for (v, resp) in values.iter().zip(&responses) {
        let mut reader = TestReader::new(argv_options());
        reader.all_recorded = true;
        let mut env = EvalEnv {
            reader: &mut reader,
            vars: Vars::Conv {
                val: decode(v, none).unwrap(),
                tag: Scalar::Undef,
                val_list: vec![],
                prt: vec![],
                raw: vec![],
            },
        };
        let result = expr::call_code(site, &CodeRef::Named(sub.into()), &mut env);
        drop(env);
        let perl_warnings: Vec<String> = resp["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| strip_location(w.as_str().unwrap()))
            .collect();
        match &result {
            Err(PerlError::Unsupported(_)) => unsupported += 1,
            Ok(r)
                if resp.get("die").is_none()
                    && same_value(r, &decode(&resp["result"], none).unwrap())
                    && perl_warnings == reader.warnings => {}
            _ => failures.push(format!(
                "{sub} {v}: {result:?} {:?}; Perl {resp}",
                reader.warnings
            )),
        }
    }
    (failures, unsupported)
}

#[test]
fn swap_words_matches_perl() {
    let values = [
        json!("65536 1 0"),
        json!("4294967295 305419896"),
        json!("  12  34 "),
        json!(""),
        iv(65536),
        nv(65536.5),
        json!("-1"),
        Value::Null,
        json!("1 abc"),
    ];
    assert_ok(
        check_code_ref(
            "Image::ExifTool::Canon::SwapWords",
            EvalSite::ValueConv,
            &values,
        ),
        1,
    );
}

#[test]
fn convert_pfn_matches_perl() {
    let values = [
        iv(0),
        iv(1),
        iv(2),
        json!("1.0"),
        json!("0.0"),
        json!(""),
        json!("0"),
        nv(1.5),
        Value::Null,
        json!("abc"),
    ];
    assert_ok(
        check_code_ref(
            "Image::ExifTool::CanonCustom::ConvertPfn",
            EvalSite::PrintConv,
            &values,
        ),
        1,
    );
}

// ----- table strings --------------------------------------------------------

const GET_VALUE: &str = "Image::ExifTool::GetValue";
const FOUND_TAG: &str = "Image::ExifTool::FoundTag";
const BINARY: &str = "Image::ExifTool::ProcessBinaryData";

fn at(
    kind: &'static str,
    sub: &'static str,
    text: &'static str,
    vars: Value,
    members: Value,
    runs: bool,
) -> ExprCase {
    ExprCase {
        kind,
        sub,
        text,
        vars,
        members,
        runs,
    }
}

const FILE_NUMBER_MAIN: &str = r#"$_=$val,s/(\d+)(\d{4})/$1-$2/,$_"#;
const FILE_NUMBER_COMPOSITE: &str = r#"$_=$val;s/(\d+)(\d{4})/$1-$2/;$_"#;
const FIRMWARE_REVISION: &str = r#"
            my $rev = sprintf("%.8x", $val);
            my ($rel, $v1, $v2, $r1, $r2) = ($rev =~ /^(.)(.)(..)0?(.+)(..)$/);
            my %r = ( a => 'Alpha ', b => 'Beta ', '0' => '' );
            $rel = defined $r{$rel} ? $r{$rel} : "Unknown($rel) ";
            return "$rel$v1.$v2 rev $r1.$r2",
        "#;
const CATEGORIES: &str = r#"$val =~ s/^8 //; $val"#;
const SERIAL: &str = r#"$val=~s/\xff+$//; $val"#;
const SELF_TIMER: &str = r#"
            return 'Off' unless $val;
            return (($val&0xfff) / 10) . ' s' . ($val & 0x4000 ? ', Custom' : '');
        "#;
const FIRMWARE_7D: &str = r#"
            my $t = substr($val, 0x1a8, 6); # 1 = firmware 3.7.5
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x1ac, 6);    # 2 = firmware 1.0.7/1.0.8/1.1.0/1.2.1/1.2.2
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $self->Warn('Unrecognized CameraInfo7D firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#;
const FIRMWARE_5D2: &str = r#"
            my $t = substr($val, 0x15a, 6); # 1 = firmware 3.4.6/3.6.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x17e, 6);    # 2 = firmware 4.1.1/1.0.6
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $self->Warn('Unrecognized CameraInfo5DmkII firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#;
const HOOKS: [&str; 11] = [
    r#"$varSize += ($$self{CanonFirm} ? -36 : 0x10000) if $$self{CanonFirm} < 2"#,
    r#"$varSize += ($$self{CanonFirm} ? -1 : 0x10000) if $$self{CanonFirm} < 2"#,
    r#"$varSize -= 4 if $$self{CanonFirm} < 2"#,
    r#"$varSize -= 3 if $$self{CanonFirm} < 3"#,
    r#"$varSize -= 4 if $$self{CanonFirm} < 3; $varSize += 5 if $$self{CanonFirm} == 4"#,
    r#"$varSize += ($$self{CanonFirm} ? -8 : 0x10000) if $$self{CanonFirm} < 2"#,
    r#"$varSize += ($$self{CanonFirm} ? -1 : 0x10000) if $$self{CanonFirm} < 3"#,
    r#"
            $varSize -= 3 if $$self{CanonFirm} == 1;
            $varSize -= 2 if $$self{CanonFirm} == 2;
            $varSize += 6 if $$self{CanonFirm} >= 4;
        "#,
    r#"
            $varSize -= 4 if $$self{CanonFirm} < 3;
            $varSize += 5 if $$self{CanonFirm} > 4;
        "#,
    r#"$varSize -= 8 if $$self{CanonFirm} < 3"#,
    r#"$varSize += ($$self{CanonFirm} ? -4 : 0x10000) if $$self{CanonFirm} < 2"#,
];
const FILE_INFO_FILE_NUMBER: &str = r#"
                my $d = ($val & 0xffc00) >> 10;
                # we know there are missing bits if directory number is < 100
                $d += 0x40 while $d < 100;  # (repair the damage as best we can)
                return $d*10000 + (($val&0x3ff)<<4) + (($val>>20)&0x0f);
            "#;
const ROLL: &str = r#"$val > 1800 and $val -= 3600; -$val / 10"#;
const PITCH: &str = r#"$val > 1800 and $val -= 3600; $val / 10"#;
const ISO: &str = r#"
            return $val[0] if $val[0] and $val[0] =~ /^\d+$/;
            return undef unless $val[1] and $val[2];
            return $val[1] * $val[2] / 100;
        "#;
const DIGITAL_ZOOM: &str = r#"
            ToFloat(@val);
            return undef unless $val[2] and $val[2] == 3 and $val[0] and $val[1];
            return $val[1] / $val[0];
        "#;
const FILE_NUMBER_VALUE: &str = r#"
            # fix the funny things that these numbers do when they wrap over 9999
            # (it seems that FileIndex and DirectoryIndex actually store the
            #  numbers from the previous image, so we need special logic
            #  to handle the FileIndex wrap properly)
            $val[1] == 10000 and $val[1] = 1, ++$val[0];
            return sprintf("%.3d%.4d",@val);
        "#;

fn table_cases() -> Vec<ExprCase> {
    let none = json!({});
    let pc = |text, v: Value, runs| {
        at(
            "PrintConv",
            GET_VALUE,
            text,
            json!({"$val": v}),
            json!({}),
            runs,
        )
    };
    let vc = |text, v: Value, runs| {
        at(
            "ValueConv",
            GET_VALUE,
            text,
            json!({"$val": v}),
            json!({}),
            runs,
        )
    };
    let vcl = |text, v: Value, runs| {
        at(
            "ValueConv",
            GET_VALUE,
            text,
            json!({"@val": arr(v)}),
            json!({}),
            runs,
        )
    };
    let mut cases = Vec::new();
    for text in [FILE_NUMBER_MAIN, FILE_NUMBER_COMPOSITE] {
        for v in [
            iv(1234567),
            iv(1001234),
            iv(123),
            json!("abc12345x"),
            json!("100-0001"),
            Value::Null,
        ] {
            cases.push(pc(text, v, true));
        }
    }
    for v in [
        iv(0x01120000),
        iv(0x10000103),
        iv(0xa1020304),
        iv(0xb3004502),
        iv(0x21000506),
        iv(-1),
        nv(1.5),
        Value::Null,
    ] {
        cases.push(pc(FIRMWARE_REVISION, v, true));
    }
    cases.push(pc(FIRMWARE_REVISION, json!("abc"), false));
    // a float or N/0 rational in the maker note: sprintf("%.8x") gives "Inf",
    // which the pattern doesn't match, so Perl warns six times
    cases.push(pc(FIRMWARE_REVISION, json!({"nv": "Inf"}), false));
    for v in [
        json!("8 People"),
        json!("People"),
        json!("88 x"),
        iv(8),
        Value::Null,
    ] {
        cases.push(vc(CATEGORIES, v, true));
    }
    for v in [
        bytes(b"1234\xff\xff"),
        bytes(b"\xff"),
        bytes(b"12\xff34"),
        json!("abc"),
        Value::Null,
    ] {
        cases.push(vc(SERIAL, v, true));
    }
    for v in [
        iv(0),
        iv(100),
        iv(0x4064),
        iv(0x4000),
        nv(12.5),
        json!("0"),
        json!(""),
        Value::Null,
    ] {
        cases.push(pc(SELF_TIMER, v, true));
    }
    cases.push(pc(SELF_TIMER, json!("abc"), false));
    // the CameraInfo firmware look-ahead: a version at the first or second
    // offset; with neither, $self->Warn (a reader call the test reader
    // doesn't have)
    let mut block = vec![b'x'; 0x1c0];
    block[0x1a8..0x1ae].copy_from_slice(b"3.7.5\0");
    cases.push(at(
        "RawConv",
        FOUND_TAG,
        FIRMWARE_7D,
        json!({"$val": bytes(&block)}),
        none.clone(),
        true,
    ));
    let mut block = vec![b'x'; 0x1c0];
    block[0x1ac..0x1b2].copy_from_slice(b"1.2.12");
    cases.push(at(
        "RawConv",
        FOUND_TAG,
        FIRMWARE_7D,
        json!({"$val": bytes(&block)}),
        none.clone(),
        true,
    ));
    cases.push(at(
        "RawConv",
        FOUND_TAG,
        FIRMWARE_7D,
        json!({"$val": bytes(&[b'x'; 0x1c0])}),
        none.clone(),
        false,
    ));
    cases.push(at(
        "RawConv",
        FOUND_TAG,
        FIRMWARE_7D,
        json!({"$val": "short"}),
        none.clone(),
        false,
    ));
    for (offset, version) in [(0x15a, b"3.4.6\0"), (0x17e, b"1.0.6\0")] {
        let mut block = vec![b'x'; 0x184];
        block[offset..offset + 6].copy_from_slice(version);
        cases.push(at(
            "RawConv",
            FOUND_TAG,
            FIRMWARE_5D2,
            json!({"$val": bytes(&block)}),
            none.clone(),
            true,
        ));
    }
    for text in HOOKS {
        for firm in [0, 1, 2, 3, 4, 5] {
            cases.push(at(
                "Hook",
                BINARY,
                text,
                json!({"$varSize": iv(0)}),
                json!({"CanonFirm": iv(firm)}),
                true,
            ));
        }
        // no CanonFirm: Perl's warning goes to stderr at this site
        cases.push(at(
            "Hook",
            BINARY,
            text,
            json!({"$varSize": iv(0)}),
            none.clone(),
            false,
        ));
    }
    for v in [
        iv(0x123456),
        iv(0),
        iv(0x0f_ffff),
        iv(0x1abcdef),
        nv(1000.5),
        json!("4096"),
        Value::Null,
    ] {
        cases.push(vc(FILE_INFO_FILE_NUMBER, v, true));
    }
    for text in [ROLL, PITCH] {
        for v in [
            iv(100),
            iv(1800),
            iv(1801),
            iv(3599),
            nv(1900.5),
            json!("2000"),
            Value::Null,
        ] {
            cases.push(vc(text, v, true));
        }
        cases.push(vc(text, json!("abc"), false));
    }
    for v in [
        json!([iv(100), iv(200), iv(150)]),
        json!(["Auto", iv(100), iv(150)]),
        json!(["Auto", iv(100), iv(0)]),
        json!([iv(0), iv(100), nv(125.5)]),
        json!(["100\n", null, null]),
        json!([null, null, null]),
        json!([]),
    ] {
        cases.push(vcl(ISO, v, true));
    }
    cases.push(vcl(ISO, json!(["Auto", "x", iv(100)]), false));
    for v in [
        json!(["640", "320", "3"]),
        json!([iv(640), iv(320), iv(2)]),
        json!(["640 px", "1280", "3.0"]),
        json!([iv(0), iv(320), iv(3)]),
        json!(["abc", null, iv(3)]),
        json!([]),
    ] {
        cases.push(at(
            "RawConv",
            FOUND_TAG,
            DIGITAL_ZOOM,
            json!({"@val": arr(v)}),
            none.clone(),
            true,
        ));
    }
    for v in [
        json!([iv(100), iv(10000)]),
        json!([iv(100), iv(5)]),
        json!([nv(100.0), iv(10000)]),
        json!([null, iv(10000)]),
        json!([null, null]),
    ] {
        cases.push(vcl(FILE_NUMBER_VALUE, v, true));
    }
    // Perl's string increment, and a redundant sprintf argument
    cases.push(vcl(FILE_NUMBER_VALUE, json!(["099", iv(10000)]), false));
    cases.push(vcl(
        FILE_NUMBER_VALUE,
        json!([iv(100), iv(5), iv(1)]),
        false,
    ));
    cases
}

#[test]
fn table_strings_match_perl() {
    let failures = check_expr_cases(&table_cases());
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
