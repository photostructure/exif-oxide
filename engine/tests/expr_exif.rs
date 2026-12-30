//! Ports of Exif.pm subs that table code calls, against the subs themselves
//! through tools/perl-differential/call-harness.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use harness::{case, check, HarnessCase};
use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

fn one_arg(sub: &'static str, values: &[Value]) -> Vec<HarnessCase> {
    values.iter().map(|v| case(sub, json!([v]))).collect()
}

fn assert_cases(cases: &[HarnessCase], expected_unsupported: usize) {
    let (failures, unsupported) = check(cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, expected_unsupported);
}

// The Condition of Exif::Main's SRW ThumbnailOffset and ThumbnailLength: a
// match, each part failing, and an undefined file type and parent directory.
#[test]
fn srw_thumbnail_condition_matches_perl() {
    let path = |names: &[&str]| json!({ "array": names });
    let cases: Vec<_> = [
        json!({"TIFF_TYPE": "SRW", "DIR_NAME": "SubIFD", "PATH": path(&["TIFF", "IFD1", "SubIFD"])}),
        json!({"TIFF_TYPE": "SRW", "DIR_NAME": "SubIFD", "PATH": path(&["TIFF", "IFD0", "SubIFD"])}),
        json!({"TIFF_TYPE": "SRW", "DIR_NAME": "SubIFD", "PATH": path(&["SubIFD"])}),
        json!({"TIFF_TYPE": "SRW", "DIR_NAME": "IFD1", "PATH": path(&["TIFF", "IFD1"])}),
        json!({"TIFF_TYPE": "APP1", "DIR_NAME": "SubIFD", "PATH": path(&["IFD1", "SubIFD"])}),
        json!({"DIR_NAME": "SubIFD", "PATH": path(&["IFD1", "SubIFD"])}),
    ]
    .into_iter()
    .map(|members| ExprCase {
        kind: "Condition",
        sub: "Image::ExifTool::GetTagInfo",
        text: r#"
                $$self{TIFF_TYPE} eq 'SRW' and $$self{DIR_NAME} eq 'SubIFD' and
                $$self{PATH}[-2] eq 'IFD1'
            "#,
        vars: json!({}),
        members,
        runs: true,
    })
    .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// The strings of the tags whose values the DiMAGE A200 writes in another byte
// order or from another base.
#[test]
fn a200_strings_match_perl() {
    let values = [
        json!("1048576 1"),
        json!({ "iv": "305419896" }),
        json!("4294967295 0"),
        json!(""),
    ];
    let mut cases: Vec<_> = values
        .iter()
        .map(|val| ExprCase {
            kind: "ValueConv",
            sub: "Image::ExifTool::GetValue",
            text: r#"$val=join(" ",unpack("N*",pack("V*",split(" ",$val))));\$val"#,
            vars: json!({ "$val": val }),
            members: json!({}),
            runs: true,
        })
        .collect();
    let models = ["DiMAGE A200", "DiMAGE A2", "COOLPIX P6000"];
    cases.extend(models.iter().map(|model| ExprCase {
        kind: "WrongBase",
        sub: "Image::ExifTool::Exif::ProcessExif",
        text: "$$self{Model} =~ /^DiMAGE A200/ ? $$self{MRW_WrongBase} : undef",
        vars: json!({}),
        members: json!({ "Model": model, "MRW_WrongBase": { "iv": "-48" } }),
        runs: true,
    }));
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// The PrintConv of Exif::Main's CFAPlaneColor (0xc616): every color, numbers
// past the last and before the first, and texts that Perl warns about or that
// aren't whole numbers.
#[test]
fn cfa_plane_color_matches_perl() {
    let cases: Vec<_> = [
        (json!("0 1 2"), true),
        (json!("0 1 2 3 4 5 6 7 255"), true),
        (json!("-1 -7 -8"), true),
        (json!(" 01  1e0 "), true),
        (json!({ "iv": "4" }), true),
        (json!(""), true),
        (Value::Null, true),
        (json!("0 x 2"), false),
        (json!("1.5"), false),
    ]
    .into_iter()
    .map(|(val, runs)| ExprCase {
        kind: "PrintConv",
        sub: "Image::ExifTool::GetValue",
        text: r#"
            my @cols = qw(Red Green Blue Cyan Magenta Yellow White);
            my @vals = map { $cols[$_] || "Unknown($_)" } split(' ', $val);
            return join(',', @vals);
        "#,
        vars: json!({ "$val": val }),
        members: json!({}),
        runs,
    })
    .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// The Condition of Exif::Main's SubIFD (0x14a): each part that makes it true,
// and the Sony file for which Perl calls Sony.pm's SetARW.
#[test]
fn sub_ifd_condition_matches_perl() {
    let iv = |i: i64| json!({ "iv": i.to_string() });
    let sony = |changes: Value| {
        let mut members = json!({
            "DIR_NAME": "IFD0", "FILE_TYPE": "TIFF", "Make": "SONY", "Model": "DSLR-A200",
            "SubfileType": iv(1), "Compression": iv(6), "VALUE": {"hash": []},
        });
        for (name, value) in changes.as_object().unwrap() {
            members[name] = value.clone();
        }
        members
    };
    let cases: Vec<_> = [
        (json!({"DIR_NAME": "IFD1"}), true),
        (json!({"FILE_TYPE": "JPEG"}), true),
        (json!({"Make": "NIKON CORPORATION"}), true),
        (json!({"SubfileType": null}), true),
        (json!({"SubfileType": iv(0)}), true),
        (json!({"SubfileType": iv(2)}), true),
        (json!({"Compression": null}), true),
        (json!({"Compression": iv(1)}), true),
        (json!({}), false),
    ]
    .into_iter()
    .map(|(changes, runs)| ExprCase {
        kind: "Condition",
        sub: "Image::ExifTool::GetTagInfo",
        text: r#"
                $$self{DIR_NAME} ne 'IFD0' or $$self{FILE_TYPE} ne 'TIFF' or
                $$self{Make} !~ /^SONY/ or
                not $$self{SubfileType} or $$self{SubfileType} != 1 or
                not $$self{Compression} or $$self{Compression} != 6 or
                not require Image::ExifTool::Sony or
                Image::ExifTool::Sony::SetARW($self, $valPt)
            "#,
        vars: json!({"$valPt": {"scalar_ref": "\u{8}\u{0}\u{0}\u{0}"}}),
        members: sony(changes),
        runs,
    })
    .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Photoshop Camera RAW's tags: the text after the last ": " of the first
/// line, if it has one.
#[test]
fn photoshop_raw_value_conv_matches_perl() {
    let values = [
        json!("Owner's Name: A: B"),
        json!("Lens:50mm"),
        json!("a\nLens: 50mm"),
        json!("Lens: 50mm\nb: c"),
        json!({"iv": "5"}),
        json!(""),
        Value::Null,
    ];
    let cases: Vec<_> = ["$val=~s/^.*: //;$val", "$_=$val;s/^.*: //;$_"]
        .into_iter()
        .flat_map(|text| {
            values.iter().map(move |val| ExprCase {
                kind: "ValueConv",
                sub: "Image::ExifTool::GetValue",
                text,
                vars: json!({ "$val": val }),
                members: json!({}),
                runs: true,
            })
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn print_exposure_time_matches_perl() {
    let values = [
        json!("0.004"),
        json!({"nv": "0.004"}),
        json!({"nv": "0.003125"}),
        json!("1/200"),
        Value::Null,
        json!("0.25"),
        json!("0.25001"),
        json!("0.3"),
        json!("2"),
        json!({"iv": "30"}),
        json!("1,5"),
        json!("-1"),
        json!("0"),
        json!("1\n"),
        json!(""),
    ];
    assert_cases(
        &one_arg("Image::ExifTool::Exif::PrintExposureTime", &values),
        0,
    );
}

#[test]
fn print_fnumber_matches_perl() {
    let values = [
        json!("2.8"),
        json!({"nv": "5.656854249492381"}),
        json!("0.95"),
        json!("f/2"),
        Value::Null,
        json!("0"),
        json!("-1"),
        json!({"iv": "4"}),
        json!("1,8"),
        json!("1.05"),
    ];
    assert_cases(&one_arg("Image::ExifTool::Exif::PrintFNumber", &values), 0);
}

#[test]
fn print_fraction_matches_perl() {
    let values = [
        json!("0"),
        json!({"nv": "0.333333333333333"}),
        json!({"nv": "-0.666666666666667"}),
        json!({"iv": "1"}),
        json!("0.5"),
        json!("0.3"),
        json!("-1.5"),
        json!("0.1"),
        json!({"iv": "-2"}),
        Value::Null,
        json!(" 1"),
    ];
    assert_cases(&one_arg("Image::ExifTool::Exif::PrintFraction", &values), 0);
    // a string that isn't a number warns only the first time it's numified
    assert_cases(
        &one_arg("Image::ExifTool::Exif::PrintFraction", &[json!("abc")]),
        1,
    );
}

#[test]
fn print_parameter_matches_perl() {
    let sub = "Image::ExifTool::Exif::PrintParameter";
    let cases = vec![
        case(sub, json!([{"iv": "0"}])),
        case(sub, json!([{"iv": "5"}])),
        case(sub, json!([{"iv": "65535"}])),
        case(sub, json!([{"iv": "65520"}])),
        case(sub, json!([{"iv": "-3"}])),
        case(sub, json!(["2"])),
        case(sub, json!([{"iv": "5"}, {"iv": "1"}])),
        case(sub, json!([null])),
    ];
    assert_cases(&cases, 0);
    assert_cases(&[case(sub, json!(["abc"]))], 1);
}

#[test]
fn calculate_lv_matches_perl() {
    let sub = "Image::ExifTool::Exif::CalculateLV";
    let cases = vec![
        case(sub, json!(["8", "0.003125", "100"])),
        case(sub, json!(["2.8", "0.5", "1600"])),
        case(sub, json!(["8", "0.003125"])),
        case(sub, json!(["8", "0", "100"])),
        case(sub, json!(["8", null, "100"])),
        case(sub, json!(["8", "abc", "100"])),
        case(sub, json!(["-8", "1", "100"])),
    ];
    assert_cases(&cases, 0);
    // replacing an argument with its number changes the caller's variable,
    // which a call with copies can't reproduce
    let cases = vec![
        case(sub, json!(["8", "1/320", {"iv": "100"}])),
        case(sub, json!(["f/8", "1", "100"])),
    ];
    assert_cases(&cases, 2);
}

#[test]
fn calc_scale_factor_35efl_matches_perl() {
    let sub = "Image::ExifTool::Exif::CalcScaleFactor35efl";
    let obj = json!({"object": "Image::ExifTool"});
    let nikon = |args: Value| {
        let mut c = case(sub, args);
        c.members = json!({"Make": "NIKON"});
        c
    };
    let n = Value::Null;
    let cases = vec![
        nikon(json!([obj, {"iv": "38"}, {"iv": "60"}])),
        nikon(json!([obj, {"iv": "38"}])),
        nikon(
            json!([obj, {"nv": "5.1"}, n, n, n, n, n, n, {"iv": "2"}, {"nv": "4000.5"}, {"nv": "4000.5"}, {"iv": "3000"}, {"iv": "2000"}]),
        ),
        nikon(
            json!([obj, {"nv": "5.1"}, n, n, n, n, n, n, {"iv": "3"}, {"nv": "1500.5"}, n, n, n, {"iv": "3000"}, {"iv": "2000"}]),
        ),
        nikon(json!([obj, {"nv": "5.1"}, n, {"iv": "2"}, {"nv": "7.6"}])),
        nikon(json!([obj, {"nv": "5.1"}, n, n, n, n, {"nv": "6.4"}, {"nv": "4.8"}])),
        nikon(json!([obj, {"nv": "5.1"}, n, n, n, n, {"nv": "6.4"}, {"nv": "1.5"}])),
        nikon(json!([obj, {"nv": "5.1"}])),
        nikon(
            json!([obj, {"nv": "5.1"}, n, n, n, n, n, n, {"iv": "2"}, {"nv": "4000.5"}, {"nv": "4000.5"}, {"iv": "100"}, {"iv": "10"}]),
        ),
    ];
    assert_cases(&cases, 0);
    // Canon: the sensor diagonal from Canon::CalcSensorDiag, and without
    // the rationals it needs
    let canon = |args: Value, extra: Value| {
        let mut c = case(sub, args);
        c.members = json!({"Make": "Canon", "TAG_EXTRA": extra});
        c
    };
    let rationals = json!({"hash": [
        ["FocalPlaneXResolution", {"hash": [["Rational", "5184000/879"]]}],
        ["FocalPlaneYResolution", {"hash": [["Rational", "3456000/586"]]}],
    ]});
    let cases = vec![
        canon(
            json!([obj, {"nv": "18.5"}, n, n, n, n, n, n, {"iv": "2"}, {"nv": "5899.5"}, {"nv": "5898.5"}, {"iv": "5184"}, {"iv": "3456"}]),
            rationals,
        ),
        canon(
            json!([obj, {"nv": "18.5"}, n, n, n, n, n, n, {"iv": "2"}, {"nv": "5899.5"}, {"nv": "5898.5"}, {"iv": "5184"}, {"iv": "3456"}]),
            json!({"hash": []}),
        ),
    ];
    assert_cases(&cases, 0);
    // without Make: the uninitialized warning from `eq`
    assert_cases(&[case(sub, json!([obj, {"iv": "38"}, {"iv": "60"}]))], 0);
    // ToFloat changing a string or an integral double to an integer changes
    // the caller's variable
    assert_cases(
        &[
            nikon(json!([obj, "38", "60"])),
            nikon(json!([obj, {"nv": "5.1"}, n, n, n, n, n, n, {"iv": "2"}, {"nv": "4000"}])),
        ],
        2,
    );
}

#[test]
fn red_blue_balance_matches_perl() {
    let sub = "Image::ExifTool::Exif::RedBlueBalance";
    let n = Value::Null;
    let cases = vec![
        case(sub, json!([{"iv": "0"}, "2000 1000 1000 1500"])),
        case(sub, json!([{"iv": "1"}, "2000 1000 1000 1500"])),
        case(sub, json!([{"iv": "0"}, n, "2000 1000 1500 1000"])),
        case(
            sub,
            json!([{"iv": "1"}, n, n, n, n, n, n, "2000 1000 1500"]),
        ),
        case(sub, json!([{"iv": "0"}, n, n, n, n, n, n, n, n, "500 600"])),
        case(sub, json!([{"iv": "1"}, n, n, n, n, n, n, n, n, "2 3"])),
        case(
            sub,
            json!([{"iv": "0"}, n, n, n, n, n, n, n, n, n, {"iv": "300"}, {"iv": "200"}]),
        ),
        case(sub, json!([{"iv": "0"}, "1000"])),
        case(sub, json!([{"iv": "0"}, "0 0 0 0"])),
        case(sub, json!([{"iv": "0"}])),
    ];
    assert_cases(&cases, 0);
    // a level that isn't a number, and a level index past the levels given
    // (GBRG with three levels): Perl warns, with names a port can't be
    // sure of
    let cases = vec![
        case(sub, json!([{"iv": "0"}, "a b c d"])),
        case(sub, json!([{"iv": "1"}, n, n, n, n, n, "2000 1000 1500"])),
    ];
    assert_cases(&cases, 2);
}

#[test]
fn print_lens_info_matches_perl() {
    let values = [
        json!("18 55 3.5 5.6"),
        json!("50 50 1.8 1.8"),
        json!("18 0 3.5 0"),
        json!("inf inf undef undef"),
        json!("1 2 3"),
        Value::Null,
        json!("a b c d"),
        json!("18,5 55 3.5 5.6"),
        json!("24 70 2.8 2.8"),
    ];
    assert_cases(&one_arg("Image::ExifTool::Exif::PrintLensInfo", &values), 0);
}

// Composite DateTimeOriginal: DateTimeCreated with and without a time.
#[test]
fn composite_date_time_original_matches_perl() {
    let text = r#"
            return $val[0] if $val[0] and $val[0]=~/ /;
            return "$val[1] $val[2]";
        "#;
    let cases: Vec<_> = [
        json!(["2005:06:08 10:30:55", "2006:01:02", "03:04:05"]),
        json!(["2005:06:08", "2006:01:02", "03:04:05"]),
        json!([null, "2006:01:02", "03:04:05"]),
    ]
    .into_iter()
    .map(|val| ExprCase {
        kind: "ValueConv",
        sub: "Image::ExifTool::GetValue",
        text,
        vars: json!({ "@val": { "array": val } }),
        members: json!({}),
        runs: true,
    })
    .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn exif_date_and_time_match_perl() {
    let dates = [
        json!("2005:06:08"),
        json!("2005-06-08\u{0}"),
        json!("20050608"),
        Value::Null,
        json!("bad"),
    ];
    assert_cases(&one_arg("Image::ExifTool::Exif::ExifDate", &dates), 0);
    let times = [
        json!("10 30 55"),
        json!("103055"),
        json!("103055+0500"),
        json!("10:30:55\u{0}"),
        Value::Null,
        json!("10:30:55+05:00"),
        json!({"iv": "103055"}),
    ];
    assert_cases(&one_arg("Image::ExifTool::Exif::ExifTime", &times), 0);
}

#[test]
fn convert_exif_text_matches_perl() {
    let obj = json!({"object": "Image::ExifTool"});
    let s = "Image::ExifTool::Exif::ConvertExifText";
    let hex = |b: &[u8]| json!({"bytes": b.iter().map(|x| format!("{x:02x}")).collect::<String>()});
    let mut cases = Vec::new();
    for (val, flex) in [
        (json!("ASCII\u{0}\u{0}\u{0}Hello  "), json!({"iv": "1"})),
        (
            json!("ASCII\u{0}\u{0}\u{0}Hello\u{0}junk"),
            json!({"iv": "1"}),
        ),
        (
            json!("\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}comment  \n"),
            json!({"iv": "1"}),
        ),
        (json!("        text"), Value::Null),
        (json!("short"), json!({"iv": "1"})),
        (hex(b"ASCII\0\0\0\xe9t\xe9"), json!({"iv": "1"})),
        (Value::Null, json!({"iv": "1"})),
    ] {
        cases.push(case(s, json!([obj, val, flex, "UserComment"])));
    }
    // these call ExifTool's Decode or Warn, which the replay reader doesn't
    // have, so the port answers Unsupported
    cases.push(case(
        s,
        json!([obj, "UNICODE\u{0}a\u{0}b\u{0}", {"iv": "1"}, "UserComment"]),
    ));
    cases.push(case(
        s,
        json!([obj, "GARBAGE!text", {"iv": "1"}, "UserComment"]),
    ));
    assert_cases(&cases, 2);
}

#[test]
fn print_lens_id_matches_perl() {
    let obj = json!({"object": "Image::ExifTool"});
    let s = "Image::ExifTool::Exif::PrintLensID";
    let hash = |pairs: &[(&str, &str)]| json!({"hash": pairs.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()});
    let lenses = hash(&[
        ("1", "Canon EF 300mm f/4L"),
        ("2", "Canon EF 28-80mm f/3.5-5.6 or Sigma Lens"),
        ("2.1", "Sigma 24-70mm f/2.8 EX"),
        ("2.2", "Tamron 28-75mm f/2.8"),
        ("2.3", "Sigma 28-80mm f/3.5-5.6 Macro"),
        ("3", "Canon EF 70-200mm f/2.8L or Sigma Lens"),
        ("3.1", "Canon EF 70-200mm f/2.8L + 1.4x"),
        ("3.2", "Canon EF 70-200mm f/2.8L + 2x"),
        ("4", "Sigma 18-35mm f/1.8 DC HSM | A or Sigma Lens"),
        ("4.1", "Sigma 18-35mm f/1.8 DC HSM | C"),
        ("5", "Canon RF 100-500mm F4.5-7.1L or Canon Lens"),
        ("5.1", "Canon RF 100-500mm F4.5-7.1L + RF1.4x"),
        ("6", "Tokina 11-16mm f/2.8 or Tokina Lens"),
        ("6.1", "Tokina 11-16mm f/2.8 II"),
        ("65535", "n/a"),
    ]);
    let canon = json!({"Make": "Canon"});
    // (lensTypePrt, lensType, focalLength, maxAperture, maxApertureValue,
    // shortFocal, longFocal, lensModel, lensFocalRange)
    let rows: Vec<[Value; 9]> = vec![
        // a single lens, with and without a teleconverter
        [
            json!("x"),
            json!("1"),
            json!("300"),
            json!("4"),
            Value::Null,
            json!("300"),
            json!("300"),
            json!("EF300mm f/4L"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("1"),
            json!("420"),
            json!("5.6"),
            Value::Null,
            json!("420"),
            json!("420"),
            json!("EF300mm f/4L"),
            Value::Null,
        ],
        // several lenses share the LensType
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("2.8"),
            Value::Null,
            json!("24"),
            json!("70"),
            json!("24-70mm"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("2.8"),
            Value::Null,
            json!("28"),
            json!("75"),
            Value::Null,
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("4"),
            Value::Null,
            json!("28"),
            json!("80"),
            json!("28-80mm f/3.5-5.6"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("9"),
            Value::Null,
            json!("28"),
            json!("80"),
            json!("EF28-80mm"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("50"),
            Value::Null,
            json!("3.5"),
            json!("28"),
            json!("80"),
            json!("EF28-80mm"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("2.8"),
            Value::Null,
            json!("28"),
            json!("300"),
            json!("EF28-80mm"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("2.8"),
            Value::Null,
            json!("100"),
            json!("300"),
            json!("EF28-80mm"),
            Value::Null,
        ],
        // converter-specific LensTypes
        [
            json!("x"),
            json!("3"),
            json!("100"),
            json!("4"),
            Value::Null,
            json!("98"),
            json!("280"),
            json!("EF70-200mm f/2.8L"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("3"),
            json!("100"),
            json!("2.8"),
            Value::Null,
            json!("70"),
            json!("200"),
            json!("EF70-200mm f/2.8L"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("3"),
            json!("100"),
            json!("5.6"),
            Value::Null,
            json!("140"),
            json!("400"),
            json!("EF70-200mm f/2.8L"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("5"),
            json!("140"),
            json!("6.3"),
            Value::Null,
            json!("140"),
            json!("700"),
            json!("RF100-500mm F4.5-7.1 L IS USM + RF1.4x"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("5"),
            json!("140"),
            json!("4.5"),
            Value::Null,
            json!("100"),
            json!("500"),
            json!("RF100-500mm F4.5-7.1 L IS USM"),
            Value::Null,
        ],
        // Sigma Art/Contemporary/Sports
        [
            json!("x"),
            json!("4"),
            json!("24"),
            json!("1.8"),
            Value::Null,
            json!("18"),
            json!("35"),
            json!("18-35mm F1.8 DC HSM | C"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("4"),
            json!("24"),
            json!("1.8"),
            Value::Null,
            json!("18"),
            json!("35"),
            json!("18-35mm F1.8 DC HSM"),
            Value::Null,
        ],
        // LensModel focal length and aperture
        [
            json!("x"),
            json!("6"),
            json!("12"),
            json!("2.8"),
            Value::Null,
            json!("11"),
            json!("16"),
            json!("11-16mm f/2.8"),
            Value::Null,
        ],
        // unknown LensTypes
        [
            json!("x"),
            json!("99"),
            json!("50"),
            json!("4"),
            Value::Null,
            json!("18"),
            json!("55"),
            json!("EF-S18-55mm"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("99"),
            json!("50"),
            json!("4"),
            Value::Null,
            json!("18"),
            json!("55"),
            json!("Lens"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("65535"),
            json!("50"),
            json!("4"),
            Value::Null,
            json!("50"),
            json!("50"),
            Value::Null,
            Value::Null,
        ],
        [
            json!("x"),
            json!("-1"),
            json!("50"),
            json!("4"),
            Value::Null,
            json!("18.5"),
            json!("55"),
            Value::Null,
            Value::Null,
        ],
        [
            json!("x"),
            json!("99"),
            json!("50"),
            json!("4"),
            Value::Null,
            json!("18"),
            json!("55"),
            Value::Null,
            json!("24 to 70"),
        ],
        // without Min/MaxFocalLength, Exif.pm's own search
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("2.8"),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("40"),
            json!("4"),
            Value::Null,
            Value::Null,
            Value::Null,
            json!("28-80mm"),
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("40"),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
        ],
        [
            json!("x"),
            json!("1"),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
        ],
        [
            json!("lens 50mm"),
            json!("99"),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
        ],
        [
            json!("x"),
            json!("2"),
            json!("50"),
            json!("2.8"),
            Value::Null,
            json!("28"),
            json!("75"),
            json!("TAMRON SP 28-75mm"),
            Value::Null,
        ],
        [
            json!("x"),
            Value::Null,
            json!("50"),
            json!("2.8"),
            Value::Null,
            json!("28"),
            json!("75"),
            Value::Null,
            Value::Null,
        ],
    ];
    let mut cases = Vec::new();
    for r in &rows {
        let [prt, lens_type, fl, ma, mav, sf, lf, model, range] = r.clone();
        let mut c = case(
            s,
            json!([obj, prt, lenses, null, lens_type, fl, ma, mav, sf, lf, model, range]),
        );
        c.members = canon.clone();
        cases.push(c);
    }
    // the LensType PrintConv from the reader's TAG_INFO, a lens-name list,
    // and a reader without Make
    let mut c = case(
        s,
        json!([obj, "x", null, null, "1", "300", "4", null, "300", "300", null, null]),
    );
    c.members = json!({"Make": "Canon", "TAG_INFO": {"hash": [["LensType", {"hash": [["PrintConv", lenses]]}]]}});
    cases.push(c);
    for (prt, pcv) in [
        (json!("12-40mm F2.8; extra"), json!({"array": [lenses]})),
        (json!("Lumix 12/F2.8"), json!({"array": ["a"]})),
        (json!("Lumix"), json!({"array": ["a"]})),
    ] {
        let mut c = case(
            s,
            json!([obj, prt, pcv, null, "2 3", "50", "2.8", null, "28", "75", null, null]),
        );
        c.members = canon.clone();
        cases.push(c);
    }
    cases.push(case(
        s,
        json!([obj, "x", lenses, null, "1", "300", "4", null, null, null, null, null]),
    ));
    assert_cases(&cases, 0);
}

#[test]
fn print_lens_id_for_sony_matches_perl() {
    let n = Value::Null;
    let types = json!({"hash": [
        ["1", "Minolta AF 80-200mm F2.8 HS-APO G"],
        ["25501", "Minolta AF 50mm F1.7"],
        ["18737", "Minolta AF 100mm F2"],
        ["65280", "Sigma lens or Sigma Lens"],
        ["65280.1", "Sigma 50mm F1.4"],
        ["65535", "E-Mount, T-Mount, Other Lens or no lens"],
    ]});
    // (model, LensSpec print value, LensType, FocalLength, MaxAperture,
    // MaxApertureValue, LensModel)
    let rows = [
        // a manual lens
        (
            "ILCE-7M2",
            n.clone(),
            json!("65535"),
            n.clone(),
            json!("1"),
            n.clone(),
            n.clone(),
        ),
        (
            "ILCE-7M2",
            n.clone(),
            json!("65535"),
            json!("0"),
            n.clone(),
            json!("1.0"),
            n.clone(),
        ),
        // an E-mount lens, by LensSpec, by focal length and aperture, and
        // by LensModel
        (
            "ILCE-7M2",
            json!("FE 24-70mm F4 ZA OSS"),
            json!("65535"),
            json!("50"),
            json!("4"),
            n.clone(),
            n.clone(),
        ),
        (
            "NEX-7",
            json!("E 18-55mm F3.5-5.6 OSS"),
            json!({"iv": "65535"}),
            json!("18"),
            json!("3.5"),
            n.clone(),
            n.clone(),
        ),
        (
            "NEX-7",
            n.clone(),
            json!("65535"),
            json!("30"),
            json!("2.8"),
            n.clone(),
            n.clone(),
        ),
        (
            "ILCE-6000",
            n.clone(),
            json!("65535"),
            json!("600"),
            json!("99"),
            n.clone(),
            json!("Other 600mm"),
        ),
        (
            "ILCE-6000",
            json!("Unknown (00 0 0 0 0 00)"),
            json!("65535"),
            n.clone(),
            json!("2"),
            n.clone(),
            n.clone(),
        ),
        (
            "SLT-A99V",
            n.clone(),
            json!("65535"),
            json!("50"),
            json!("2"),
            n.clone(),
            n.clone(),
        ),
        // Canon lenses on the three adapters
        (
            "ILCE-7M2",
            n.clone(),
            json!("61360"),
            json!("300"),
            json!("4"),
            n.clone(),
            n.clone(),
        ),
        (
            "ILCE-7M2",
            n.clone(),
            json!("61185"),
            json!("50"),
            json!("1.8"),
            n.clone(),
            n.clone(),
        ),
        (
            "ILCE-7M2",
            n.clone(),
            json!("48129"),
            json!("50"),
            json!("1.8"),
            n.clone(),
            n.clone(),
        ),
        (
            "ILCE-7M2",
            n.clone(),
            json!("30465"),
            json!("50"),
            json!("1.8"),
            n.clone(),
            n.clone(),
        ),
        (
            "ILCE-7M2",
            n.clone(),
            json!("61270"),
            json!("50"),
            json!("1.8"),
            n.clone(),
            json!("Model"),
        ),
        // the odd LensType 0xff00, and lenses below and above Sigma's range
        (
            "SLT-A99V",
            n.clone(),
            json!("65280"),
            json!("50"),
            json!("1.4"),
            n.clone(),
            n.clone(),
        ),
        (
            "SLT-A99V",
            n.clone(),
            json!("1"),
            json!("100"),
            json!("2.8"),
            n.clone(),
            n.clone(),
        ),
        (
            "SLT-A99V",
            n.clone(),
            json!("25501"),
            json!("50"),
            json!("1.7"),
            n.clone(),
            n.clone(),
        ),
        // in Sigma's range: an unknown lens, and one of several with an ID
        (
            "ILCE-7M2",
            n.clone(),
            json!("18737"),
            json!("100"),
            json!("2"),
            n.clone(),
            n.clone(),
        ),
        (
            "ILCE-7M2",
            n.clone(),
            json!("18704"),
            json!("70"),
            json!("2.8"),
            n.clone(),
            n.clone(),
        ),
    ];
    let mut cases = Vec::new();
    for (model, spec, lens_type, focal, aperture, value, lens_model) in rows {
        let mut c = case(
            "Image::ExifTool::Exif::PrintLensID",
            json!([
                {"object": "Image::ExifTool"}, "Type as printed", types, spec, lens_type, focal,
                aperture, value, "24", "70", lens_model, n, n
            ]),
        );
        c.members = json!({"Make": "SONY", "Model": model});
        cases.push(c);
    }
    assert_cases(&cases, 0);
}
