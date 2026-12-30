//! Ports of ExifTool.pm subs that table code calls, against the subs
//! themselves through tools/perl-differential/call-harness.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use exif_oxide_engine::exiftool::to_float;
use exif_oxide_engine::perl::Scalar;
use harness::{case, check, perl_call};
use serde_json::{json, Value};
use support::{decode, same_value};

#[test]
fn is_float_and_is_int_match_perl() {
    let values = [
        json!("1.5"),
        json!("-.5"),
        json!("+3e-2"),
        json!("1e"),
        json!("."),
        json!(""),
        json!(" 1"),
        json!("1 "),
        json!("12abc"),
        json!("0x1A"),
        json!({"iv": "42"}),
        json!({"nv": "0.25"}),
        json!("inf"),
        json!("-7"),
        json!("1\n"),
        Value::Null,
    ];
    let mut cases = Vec::new();
    for v in &values {
        cases.push(case("Image::ExifTool::IsFloat", json!([v])));
        cases.push(case("Image::ExifTool::IsInt", json!([v])));
    }
    let (failures, unsupported) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 0);
    // a comma decimal separator: IsFloat changes its caller's variable,
    // which a call from table code with a copy can't reproduce
    let (failures, unsupported) = check(&[case("Image::ExifTool::IsFloat", json!(["1,5"]))]);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, 1);
}

/// ToFloat changes its arguments in place and returns the last one.
#[test]
fn to_float_matches_perl() {
    let lists = [
        json!(["2.8", "f/4", null, "abc", "1.0", " -3e2x"]),
        json!([{"iv": "5"}, "0.0"]),
        json!([]),
        json!(["10mm"]),
    ];
    let requests: Vec<Value> = lists
        .iter()
        .map(|l| json!({"sub": "Image::ExifTool::ToFloat", "args": l}))
        .collect();
    let responses = perl_call(&requests);
    let none = std::path::Path::new("/nonexistent");
    for (list, resp) in lists.iter().zip(&responses) {
        let mut vals: Vec<Scalar> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|v| decode(v, none).unwrap())
            .collect();
        let result = to_float(&mut vals).unwrap();
        assert!(
            same_value(&result, &decode(&resp["result"], none).unwrap()),
            "{list}: {result:?}, Perl {resp}"
        );
        let mut expected: Vec<Scalar> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|v| decode(v, none).unwrap())
            .collect();
        for ch in resp["args_after"].as_array().unwrap() {
            expected[ch["index"].as_u64().unwrap() as usize] = decode(&ch["after"], none).unwrap();
        }
        for (got, want) in vals.iter().zip(&expected) {
            assert!(same_value(got, want), "{list}: {vals:?}, Perl {resp}");
        }
    }
}

fn obj() -> Value {
    json!({"object": "Image::ExifTool"})
}

/// JSON numbers in `v` as the harness's `{"iv": ...}`/`{"nv": ...}`.
fn encode_numbers(v: &Value) -> Value {
    match v {
        Value::Number(n) if n.is_i64() => json!({"iv": n.to_string()}),
        Value::Number(n) => json!({"nv": n.to_string()}),
        Value::Array(items) => Value::Array(items.iter().map(encode_numbers).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), encode_numbers(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Run `cases` (with bare JSON numbers allowed in their arguments and
/// options), require no differences and `unsupported` Unsupported results.
fn expect(mut cases: Vec<harness::HarnessCase>, unsupported: usize) {
    for c in cases.iter_mut() {
        c.args = encode_numbers(&c.args);
        c.options = encode_numbers(&c.options);
    }
    let (failures, got) = check(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(got, unsupported, "Unsupported results");
}

fn with_options(mut c: harness::HarnessCase, options: Value) -> harness::HarnessCase {
    c.options = options;
    c
}

#[test]
fn convert_unix_time_matches_perl() {
    let s = "Image::ExifTool::ConvertUnixTime";
    let utc = json!({"KeepUTCTime": null, "SystemTimeRes": 0});
    let mut cases: Vec<_> = [
        json!([0]),
        json!([null]),
        json!(["0.0"]),
        json!([{"iv": "1753680514"}]),
        json!([{"iv": "1753680514"}, 0]),
        json!([{"nv": "1753680514.9996"}, 0, 3]),
        json!([{"nv": "1753680514.25"}, 0, -3]),
        json!([{"nv": "1753680514.5"}, 0, -3]),
        json!([{"nv": "1753680514.9999"}, 0, 2]),
        json!([{"nv": "-1.5"}, 0, 1]),
        json!([{"iv": "-86400"}]),
        json!([{"iv": "951782400"}]),
        json!([{"iv": "4107542400"}]),
        json!([{"iv": "-62135596800"}]),
        json!(["1234567890.5"]),
    ]
    .into_iter()
    .map(|a| with_options(case(s, a), utc.clone()))
    .collect();
    // SystemTimeRes as the default number of decimals
    cases.push(with_options(
        case(s, json!([{"nv": "1.123456"}])),
        json!({"KeepUTCTime": null, "SystemTimeRes": 3}),
    ));
    // local time with KeepUTCTime: UTC with a Z
    cases.push(with_options(
        case(s, json!([{"iv": "1753680514"}, 1])),
        json!({"KeepUTCTime": 1, "SystemTimeRes": 0}),
    ));
    // local time, through the C library's localtime_r (exiftool::localtime)
    cases.push(with_options(
        case(s, json!([{"iv": "1753680514"}, 1])),
        utc.clone(),
    ));
    expect(cases, 0);
}

#[test]
fn convert_date_time_and_time_zone_string_match_perl() {
    let cdt = "Image::ExifTool::ConvertDateTime";
    let tzs = "Image::ExifTool::TimeZoneString";
    let mut cases = vec![
        case(cdt, json!([obj(), "2025:07:27 22:28:34-07:00"])),
        case(cdt, json!([obj(), null])),
        case(cdt, json!([obj(), "garbage"])),
        // DateFormat and GlobalTimeShift are unported
        with_options(
            case(cdt, json!([obj(), "2025:07:27 22:28:34"])),
            json!({"DateFormat": "%Y"}),
        ),
        with_options(
            case(cdt, json!([obj(), "2025:07:27 22:28:34"])),
            json!({"GlobalTimeShift": "1"}),
        ),
    ];
    for v in [
        json!(-480),
        json!(330),
        json!(0),
        Value::Null,
        json!("-90.7"),
        json!({"nv": "59.6"}),
        json!(-0.4),
        json!(1500),
    ] {
        cases.push(case(tzs, json!([v])));
    }
    cases.push(case(
        tzs,
        json!([{"array": [0, 0, 17, 27, 6, 125, 0, 207, 1]}, {"iv": "1753680514"}]),
    ));
    cases.push(case(
        tzs,
        json!([{"array": [0, 30, 5, 1, 7, 125, 0, 207, 1]}, {"iv": "1753943400"}]),
    ));
    expect(cases, 2);
}

#[test]
fn printable_matches_perl() {
    let sub = "Image::ExifTool::Printable";
    let long = "abcdefghij".repeat(7);
    let cases = vec![
        case(sub, json!([obj(), "Leica CL", 0])),
        case(sub, json!([obj(), "a\u{0}b\tc\u{7f}\u{0}\n", 0])),
        case(sub, json!([obj(), { "bytes": "c3a9ff" }, 0])),
        case(sub, json!([obj(), long, 0])),
        case(sub, json!([obj(), long])),
        case(sub, json!([obj(), long[..60], null])),
        case(sub, json!([obj(), long, 5])),
        case(sub, json!([obj(), long, 64])),
        case(sub, json!([obj(), "", 0])),
        case(sub, json!([obj(), null, 0])),
        case(sub, json!([obj(), { "scalar_ref": "abc" }, 0])),
        with_options(case(sub, json!([obj(), long, 0])), json!({ "Verbose": 5 })),
    ];
    expect(cases, 1);
}

#[test]
fn decode_bits_matches_perl() {
    let s = "Image::ExifTool::DecodeBits";
    let lookup = json!({"hash": [["0", "Zero"], ["2", "Two"], ["17", "Seventeen"], ["3", "0"]]});
    let cases: Vec<_> = [
        json!(["5 3", null, null]),
        json!(["0", null, 16]),
        json!([null, null, 16]),
        json!(["65535", null, 16]),
        json!(["4294967295 1"]),
        json!(["1 2", null, 16]),
        json!(["13", lookup.clone()]),
        json!(["13 2", lookup.clone(), 16]),
        json!(["0", lookup.clone()]),
        json!(["3.7", null, 8]),
        json!(["-1", null, 4]),
        json!([{"iv": "6"}, null, 0]),
    ]
    .into_iter()
    .map(|a| case(s, a))
    .collect();
    expect(cases, 0);
    // a value that isn't a number: Perl warns on its first numification
    expect(vec![case(s, json!(["abc", null, 8]))], 1);
}

#[test]
fn convert_file_size_matches_perl() {
    let s = "Image::ExifTool::ConvertFileSize";
    let mut cases: Vec<_> = [
        json!(0),
        json!(1999),
        json!(2000),
        json!({"nv": "9999.5"}),
        json!(10000),
        json!(1999999),
        json!(5200000),
        json!("1999999999"),
        json!({"iv": "2000000000"}),
        json!({"nv": "9999999999"}),
        json!({"nv": "1e11"}),
        Value::Null,
        json!("12 "),
    ]
    .into_iter()
    .map(|v| case(s, json!([v])))
    .collect();
    cases.push(case(s, json!(["abc"])));
    expect(cases, 1);
}

#[test]
fn gps_subs_match_perl() {
    let cts = "Image::ExifTool::GPS::ConvertTimeStamp";
    let pts = "Image::ExifTool::GPS::PrintTimeStamp";
    let deg = "Image::ExifTool::GPS::ToDegrees";
    let dms = "Image::ExifTool::GPS::ToDMS";
    let mut cases = Vec::new();
    for v in [
        json!("12 34 56.789"),
        json!("23 59 59.9999999999"),
        json!("1.5 0 0"),
        json!("10 20"),
        json!(""),
        Value::Null,
        json!("0 0 0"),
        json!("12 30 15.5000000001"),
    ] {
        cases.push(case(cts, json!([v])));
    }
    for v in [
        json!("12:34:56.1234567"),
        json!("12:34:05.1"),
        json!("12:34:56"),
        json!("01:02:03.9999999"),
        json!("01:02:09.9999999"),
        Value::Null,
    ] {
        cases.push(case(pts, json!([v])));
    }
    for args in [
        json!(["48 41 0.06"]),
        json!(["48,41.001N", 1]),
        json!(["122 deg 57' 40.68\" W", 1]),
        json!(["122 deg 57' 40.68\" W"]),
        json!(["inf"]),
        json!(["undef 1"]),
        json!([null]),
        json!([null, 1]),
        json!(["abc"]),
        json!(["-12.5"]),
        json!(["48.5 N, 122.9 W", 1, "lat"]),
        json!(["48.5 N, 122.9 W", 1, "lon"]),
        json!(["48.5 South", 1]),
        json!(["1e+2 30"]),
    ] {
        cases.push(case(deg, args));
    }
    for args in [
        json!([{"nv": "48.68335"}, 1, "N"]),
        json!([{"nv": "-122.9613"}, 1, "E"]),
        json!([5, 1, "X"]),
        json!([-5, 1, "X"]),
        json!([{"nv": "35.5"}, 2, "N"]),
        json!([{"nv": "-35.25"}, 2, "E"]),
        json!([{"nv": "59.999999999"}, 1]),
        json!([{"nv": "72.99999999"}, 1, "N"]),
        json!([{"nv": "10.5"}, 0]),
        json!([{"nv": "-10.5"}, 3]),
        json!([{"nv": "-10.5"}]),
        json!(["", 1]),
        json!([null, 1]),
        json!(["", 0]),
        json!(["12.5", 2]),
    ] {
        let mut a = vec![obj()];
        a.extend(args.as_array().unwrap().iter().cloned());
        cases.push(case(dms, Value::Array(a)));
    }
    for (fmt, r) in [
        ("%.6f", "N"),
        ("%+.6f", "N"),
        ("%-.6f deg", "E"),
        ("%d deg %.4f min", "E"),
        ("%.6f", ""),
    ] {
        for v in ["48.68335", "-122.9613"] {
            cases.push(with_options(
                case(dms, json!([obj(), {"nv": v}, 1, r])),
                json!({"CoordFormat": fmt}),
            ));
        }
    }
    // a seconds value of inf: Perl numifies "000000000NaN" in `$ss >= 60`
    // and warns "isn't numeric", which a port can't tell from a first use
    cases.push(case(cts, json!(["12 34 inf"])));
    // the 10 CoordFormat cases are Unsupported: a user's format can draw
    // sprintf warnings the port doesn't reproduce
    expect(cases, 11);
}

#[test]
fn icc_iptc_and_xmp_subs_match_perl() {
    let hex = "Image::ExifTool::ICC_Profile::HexID";
    let crl = "Image::ExifTool::XMP::ConvertRationalList";
    let mut cases = Vec::new();
    for v in [
        json!("0 0 0"),
        json!("1 2 255 16"),
        json!("01 2"),
        Value::Null,
        json!(""),
    ] {
        cases.push(case(hex, json!([v])));
    }
    for v in [
        json!("1/2 3/0 0/0 -4/2"),
        json!("1/2 3/4"),
        json!("1/2 a 3/4 5/6"),
        Value::Null,
        json!("-0/0 1/1 1/1 1/1"),
        json!("24/1 70/1 28/10 28/10"),
    ] {
        cases.push(case(crl, json!([v])));
    }
    expect(cases, 0);
    let pcc = "Image::ExifTool::IPTC::PrintCodedCharset";
    expect(
        vec![
            case(pcc, json!(["\u{1b}%G"])),
            case(pcc, json!(["\u{1b}-A"])),
            case(pcc, json!(["abc"])),
            case(pcc, json!([""])),
        ],
        0,
    );
}
