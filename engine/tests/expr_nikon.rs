//! Ports of Nikon.pm subs and table strings against vendored ExifTool: the
//! subs through tools/perl-differential/call-harness.pl, the strings through
//! engine/tests/perl/expr_eval.pl.

#[path = "expr/harness.rs"]
mod harness;
#[path = "expr/support.rs"]
mod support;

use exif_oxide_engine::tables::package_var;
use harness::{case, check, HarnessCase};
use serde_json::{json, Value};
use support::{check_expr_cases, hex_encode, ExprCase};

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

fn nv(f: f64) -> Value {
    json!({ "nv": format!("{f}") })
}

fn bytes(b: &[u8]) -> Value {
    json!({ "bytes": hex_encode(b) })
}

fn assert_cases(cases: &[HarnessCase], expected_unsupported: usize) {
    let (failures, unsupported) = check(cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(unsupported, expected_unsupported);
}

#[test]
fn format_string_matches_perl() {
    let et = json!({"object": "Image::ExifTool"});
    let long = "AUTOMATIC ".repeat(8);
    let mut cases: Vec<HarnessCase> = [
        json!("NORMAL"),
        json!("AUTO        "),
        json!("AF-S  "),
        json!("AF-C AF"),
        json!("RAW + JPEG FINE"),
        json!("VR-OFF  x"),
        json!("VR-ON  \u{1}"),
        json!("VR-ON  \n"),
        json!("MANUAL  xy"),
        json!("RED-EYE SLOW"),
        json!("Built-in,TTL&Comdr."),
        json!("NEW_TTL"),
        json!("CS"),
        json!("B/W HTTP"),
        json!("already Mixed CASE1 A1B"),
        json!(" \t\n"),
        json!(""),
        json!(long),
        json!("x".repeat(60)),
        json!("x".repeat(61)),
        bytes(b"NOTRE \xc9T\xc9  \xa0"),
        iv(12),
        nv(1.5),
        Value::Null,
    ]
    .into_iter()
    .map(|v| case("Image::ExifTool::Nikon::FormatString", json!([v, et])))
    .collect();
    for limit in [4, 5, 20] {
        cases.push(HarnessCase {
            options: json!({ "LimitLongValues": iv(limit) }),
            ..case("Image::ExifTool::Nikon::FormatString", json!([long, et]))
        });
    }
    assert_cases(&cases, 0);
}

#[test]
fn print_pc_matches_perl() {
    let mut cases = Vec::new();
    for v in [0, 1, -1, 3, 127, -128, -127, 6] {
        for rest in [
            vec![],
            vec![json!("None")],
            vec![json!("None"), json!("%.2f"), iv(4)],
            vec![json!("No Sharpening"), json!("%d")],
            vec![Value::Null, json!("%.2f"), iv(4)],
        ] {
            let args = [vec![iv(v)], rest].concat();
            cases.push(case("Image::ExifTool::Nikon::PrintPC", json!(args)));
        }
    }
    cases.push(case("Image::ExifTool::Nikon::PrintPC", json!([null])));
    cases.push(case("Image::ExifTool::Nikon::PrintPC", json!([nv(-0.5)])));
    assert_cases(&cases, 0);
}

#[test]
fn lens_id_conv_matches_perl() {
    let conv = json!({"hash": [
        ["01 58 50 50 14 14 02 00", "one"],
        ["02 42 44 5C 2A 34 02 00", "two"],
        ["02 42 44 5C 2A 34 02 00.1", "two or this"],
        ["02 42 44 5C 2A 34 02 00.2", "or that"],
        ["7A 48 1C 29 24 24 7E 06", "sigma"],
        ["7A 48 1C 29 24 24 7E 0E", "sigma vr"],
        ["8B 4C 2D 44 14 14 4B 46", "bits 4-7 set"],
        ["Notes", "not a lens"],
    ]});
    let cases: Vec<_> = [
        json!("02 42 44 5C 2A 34 02 00"), // several lenses
        json!("7A 40 1C 29 24 24 7E 06"), // another LensFStops
        json!("7B 48 1C 29 24 24 7E 06"), // another LensIDNumber
        json!("8B 4C 2D 44 14 14 4B 06"), // bits 4-7 of LensType not set
        json!("8C 40 2D 44 14 14 4B 46"), // both of the first two values
        json!("FF 40 1C 29 24 24 7E 0E"),
        json!("99 99 99 99 99 99 99 99"),
        json!(""),
    ]
    .into_iter()
    .map(|v| case("Image::ExifTool::Nikon::LensIDConv", json!([v, null, conv])))
    .collect();
    assert_cases(&cases, 0);
}

const VERSION_VALUE: &str = r#"$_=$val; /^[\x00-\x09]/ and $_=join("",unpack("CCCC",$_)); $_"#;
const VERSION_PRINT: &str = r"$_=$val;s/^(\d{2})/$1\./;s/^0//;$_";
const ISO: &str = r"$_=$val;s/^0 //;s/^1 (\d+)/Hi $1/;$_";
const ISO_SETTING: &str = r"$_=$val;s/^0 //;$_";
const SIGNED_FRACTION: &str = r#"my ($a,$b,$c)=unpack("c3",$val); $c ? $a*($b/$c) : 0"#;
const UNSIGNED_FRACTION: &str = r#"my ($a,$b,$c)=unpack("C3",$val); $c ? $a*($b/$c) : 0"#;
const LENS_TYPE: &str = r#"$_ = $val ? Image::ExifTool::DecodeBits($val,
            {
                0 => 'MF',
                1 => 'D',
                2 => 'G',
                3 => 'VR',
                4 => '1', #PH
                5 => 'FT-1', #PH/IB
                6 => 'E', #PH (electromagnetic aperture mechanism)
                7 => 'AF-P', #PH/IB
            }) : 'AF';
            # remove commas and change "D G" to just "G"
            s/,//g; s/\bD G\b/G/;
            s/ E\b// and s/^(G )?/E /;      # put "E" at the start instead of "G"
            s/ 1// and $_ = "1 $_";         # put "1" at start
            s/FT-1 // and $_ .= ' FT-1';    # put "FT-1" at end
            return $_;
        "#;
const SHOOTING_MODE: &str = r"
            $_ = '';
            unless ($val & 0x87) {
                return 'Single-Frame' unless $val;
                $_ = 'Single-Frame, ';
            }
            return $_ . Image::ExifTool::DecodeBits($val,
            {
                0 => 'Continuous',
                1 => 'Delay',
                2 => 'PC Control',
                3 => 'Self-timer', #forum6281 (NC)
                4 => 'Exposure Bracketing',
                5 => $$self{Model}=~/D70\b/ ? 'Unused LE-NR Slowdown' : 'Auto ISO',
                6 => 'White-Balance Bracketing',
                7 => 'IR Control',
                8 => 'D-Lighting Bracketing', #forum6281 (NC)
                11 => 'Pre-capture', #28  Z9 pre-release burst
            });
        ";
const PIXEL_SIZE: &str = r#"$val=~s/ / x /;"$val um""#;
const RETOUCH_HISTORY: &str = r"$val=~s/( 0)+$//; $val";
const FILE_INFO: &str = r"
            if (length($$valPt) >= 0) {
                my ($dir, $file) = unpack('x6vv', $$valPt);
                my $littleEndian = ($dir >= 100 and $dir <= 999 and $file <= 9999);
                ($dir, $file) = unpack('x6nn', $$valPt);
                my $bigEndian = ($dir >= 100 and $dir <= 999 and $file <= 9999);
                return $littleEndian if $littleEndian xor $bigEndian;
            }
            return $$self{Model} =~ /^NIKON (D4S|D750|D810|D3300|D5200|D5300|D5500|D7100)$/;
        ";
const FIRMWARE_56: &str = r"$val =~ s/(\d{2})/$1./; $val";
const BURST_FLAG: &str = r"$$self{BurstFlag} = $val; undef";
const SHOT_INFO_VERSION: &str = r"$$self{ShotInfoVersion} = $val; $val =~ /^\d+$/ ? $val : undef";
const TIME_ZONE: &str = r#"
            my $sign = $val < 0 ? '-' : '+';
            my $h = int(abs($val) / 60);
            sprintf("%s%.2d:%.2d", $sign, $h, abs($val)-60*$h);
        "#;
const TO_NULL: &str = r"$val=~s/\0.*//s; $val";
const FLASH_OUTPUT: &str = r"
            return 'Full' if $val > 0.99;
            Image::ExifTool::Exif::PrintExposureTime($val);
        ";

/// A ValueConv or PrintConv of `values`.
fn conversions(kind: &'static str, text: &'static str, values: &[Value]) -> Vec<ExprCase> {
    values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub: "Image::ExifTool::GetValue",
            text,
            vars: json!({ "$val": v }),
            members: json!({}),
            runs: true,
        })
        .collect()
}

fn table_cases() -> Vec<ExprCase> {
    let mut cases = Vec::new();
    cases.extend(conversions(
        "ValueConv",
        table_text("Nikon::MakerNotes0x51", 0, "ValueConv"),
        &[
            json!("01000200"),
            json!("0100020"),
            json!("0"),
            json!("01\n0002"),
            json!(""),
            iv(1234),
            Value::Null,
        ],
    ));
    cases.extend(conversions(
        "ValueConv",
        VERSION_VALUE,
        &[
            json!("0210"),
            json!("\u{2}\u{1}\u{0}\u{0}"),
            json!("\u{1}\u{2}"),
            json!(""),
            Value::Null,
        ],
    ));
    let versions = [
        json!("0210"),
        json!("0100"),
        json!("1234"),
        json!("2"),
        iv(210),
        Value::Null,
    ];
    cases.extend(conversions("PrintConv", VERSION_PRINT, &versions));
    for text in [ISO, ISO_SETTING] {
        let values = [
            json!("0 200"),
            json!("1 1600"),
            json!("1 x"),
            json!("0 0 1 5"),
            json!("0 1 5"),
            iv(200),
            Value::Null,
        ];
        cases.extend(conversions("PrintConv", text, &values));
    }
    for text in [SIGNED_FRACTION, UNSIGNED_FRACTION] {
        let values = [
            bytes(&[0, 1, 6, 0]),
            bytes(&[1, 1, 6, 0]),
            bytes(&[0xff, 1, 6]),
            bytes(&[0xf8, 1, 12, 0]),
            bytes(&[7, 0xff, 0xfd, 0]),
            bytes(&[1, 1, 0, 0]),
            bytes(&[1, 1]),
            json!(""),
            Value::Null,
        ];
        cases.extend(conversions("ValueConv", text, &values));
    }
    let lens_types: Vec<Value> = (0..=255).map(iv).chain([Value::Null]).collect();
    cases.extend(conversions("PrintConv", LENS_TYPE, &lens_types));
    let modes: Vec<Value> = (0..=8)
        .map(|bit| 1 << bit)
        .chain([0, 0x11, 0x50, 0x87, 0x800, 0x1000, 0xffff])
        .map(iv)
        .chain([Value::Null])
        .collect();
    for model in ["NIKON D70", "NIKON D70s", "NIKON D700"] {
        for mut c in conversions("PrintConv", SHOOTING_MODE, &modes) {
            c.members = json!({ "Model": model });
            cases.push(c);
        }
    }
    cases.extend(conversions(
        "PrintConv",
        PIXEL_SIZE,
        &[json!("7.8 7.8"), json!("7.8"), Value::Null],
    ));
    let histories = [
        json!("0 0 0"),
        json!("3 0 5 0 0"),
        json!("3 10 0"),
        json!("3"),
        iv(0),
        Value::Null,
    ];
    cases.extend(conversions("ValueConv", RETOUCH_HISTORY, &histories));
    // directory and file numbers that make sense in one byte order, in both
    // and in neither, and data too short to hold them
    for data in [
        &b"0100\0\0\x64\0\x01\0"[..],
        b"0100\0\0\0\x64\0\x01",
        b"0100\0\0\x01\x01\x01\x01",
        b"0100\0\0\x64\0\xff\xff",
        b"0100\0\0\0\0\0\0",
        b"0100\0\0\x64\0",
        b"0100\0\0",
    ] {
        for model in ["NIKON D810", "NIKON D810A", "NIKON D90"] {
            cases.push(ExprCase {
                kind: "Condition",
                sub: "Image::ExifTool::GetTagInfo",
                text: FILE_INFO,
                vars: json!({ "$valPt": { "scalar_ref": bytes(data) } }),
                members: json!({ "Model": model }),
                runs: true,
            });
        }
    }
    let firmware = [json!("0110"), json!("1"), iv(110), Value::Null];
    cases.extend(conversions("ValueConv", FIRMWARE_56, &firmware));
    for text in [BURST_FLAG, SHOT_INFO_VERSION] {
        for v in [json!("0204"), json!("02x4"), json!("12\n"), iv(0)] {
            cases.push(ExprCase {
                kind: "RawConv",
                sub: "Image::ExifTool::FoundTag",
                text,
                vars: json!({ "$val": v }),
                members: json!({}),
                runs: true,
            });
        }
    }
    let zones: Vec<Value> = [0, 60, 330, -60, -570, 1, -1, 32767]
        .map(iv)
        .into_iter()
        .chain([Value::Null])
        .collect();
    cases.extend(conversions("PrintConv", TIME_ZONE, &zones));
    let text = [
        json!("US\u{0}"),
        json!("\u{0}a\nb"),
        json!("USA"),
        Value::Null,
    ];
    cases.extend(conversions("ValueConv", TO_NULL, &text));
    let outputs = [
        nv(1.0),
        nv(0.99),
        nv(0.5),
        nv(0.0078125),
        iv(0),
        Value::Null,
    ];
    cases.extend(conversions("PrintConv", FLASH_OUTPUT, &outputs));
    cases
}

/// The code string `key` of tag `tag` in Nikon.pm's or NikonCustom.pm's
/// `table`, from the embedded tables.
fn table_text(table: &str, tag: u32, key: &str) -> &'static str {
    let name = format!("%Image::ExifTool::{table}");
    let table = package_var(&name).expect("embedded").expect("a table");
    let tag = table
        .as_hash()
        .and_then(|t| t.get(tag.to_string().as_bytes()));
    tag.and_then(|t| t.as_hash()?.get(key.as_bytes())?.as_str()?.to_str())
        .unwrap_or_else(|| panic!("{name} has no {key} string there"))
}

/// Every pair of an `a` and a `b`.
fn pairs(a: &[Value], b: &[Value]) -> Vec<(Value, Value)> {
    a.iter()
        .flat_map(|a| b.iter().map(|b| (a.clone(), b.clone())))
        .collect()
}

/// `cases`, each with every one of `members`.
fn with_members(cases: Vec<ExprCase>, members: &[Value]) -> Vec<ExprCase> {
    let with = |c: &ExprCase, m: &Value| ExprCase {
        kind: c.kind,
        sub: c.sub,
        text: c.text,
        vars: c.vars.clone(),
        members: m.clone(),
        runs: c.runs,
    };
    let each = |c: &ExprCase| members.iter().map(|m| with(c, m)).collect::<Vec<_>>();
    cases.iter().flat_map(each).collect()
}

fn ivs(values: &[i64]) -> Vec<Value> {
    values.iter().copied().map(iv).collect()
}

fn encrypted_table_cases() -> Vec<ExprCase> {
    let mut cases = Vec::new();
    let levels = [json!("1 2 3 4"), json!("5 6"), json!(""), Value::Null];
    let nrw = table_text("Nikon::ColorBalanceB", 0x13e8, "ValueConv");
    cases.extend(conversions("ValueConv", nrw, &levels));
    let speeds = [
        ivs(&[0, 15, 16, 17, 39, 40, 41, 64, 88, 255]),
        vec![Value::Null],
    ]
    .concat();
    let speed = table_text("NikonCustom::SettingsZ8", 87, "ValueConv");
    cases.extend(conversions("ValueConv", speed, &speeds));
    let versions = [ivs(&[0, 15, 16, 256, 0x1234, 0xffff]), vec![Value::Null]].concat();
    let firmware = table_text("Nikon::LensData0800", 0x34, "PrintConv");
    cases.extend(conversions("PrintConv", firmware, &versions));

    // RawConvs that set members
    let raw_conv = |text, val: &Value, members: Value| ExprCase {
        kind: "RawConv",
        sub: "Image::ExifTool::FoundTag",
        text,
        vars: json!({ "$val": val }),
        members,
        runs: true,
    };
    for tag in [0x03, 0x2f] {
        let text = table_text("Nikon::LensData0800", tag, "RawConv");
        for data in [&b"\x05\0\0\0"[..], b"\n\0\0", b"\x05\0\x01\0", b"\0", b""] {
            cases.push(raw_conv(text, &bytes(data), json!({})));
        }
        cases.push(raw_conv(text, &Value::Null, json!({})));
    }
    let drive_end = table_text("Nikon::LensData0800", 0x56, "RawConv");
    for val in [iv(0), iv(1), Value::Null] {
        cases.push(raw_conv(drive_end, &val, json!({})));
        for width in [iv(0), iv(3), json!("")] {
            let members = json!({ "FocusDistanceRangeWidth": width });
            cases.push(raw_conv(drive_end, &val, members));
        }
    }

    // intervals and focus shifts
    let counts = [ivs(&[0, 1, 7]), vec![Value::Null]].concat();
    let mut members = vec![json!({})];
    for (intervals, shots) in pairs(&ivs(&[0, 3]), &ivs(&[0, 1, 2])) {
        members.push(json!({
            "IntervalShootingIntervals": intervals,
            "IntervalShootingShotsPerInterval": shots,
            "IntervalFrame": iv(2),
        }));
    }
    for (table, tag) in [
        ("Nikon::SeqInfoD6", 0x24),
        ("Nikon::IntervalInfoZ7II", 0x24),
        ("Nikon::SeqInfoZ9", 0x28),
    ] {
        let text = table_text(table, tag, "PrintConv");
        let intervals = conversions("PrintConv", text, &counts);
        cases.extend(with_members(intervals, &members));
    }
    let text = table_text("Nikon::SeqInfoZ9", 0x20, "PrintConv");
    let members = [
        json!({}),
        json!({ "FocusShiftNumberShots": iv(100) }),
        json!({ "FocusShiftNumberShots": iv(100), "PixelShiftActive": iv(1) }),
        json!({ "FocusShiftNumberShots": iv(100), "PixelShiftActive": iv(2) }),
    ];
    let shifts = conversions("PrintConv", text, &counts);
    cases.extend(with_members(shifts, &members));

    let balances = [
        json!("0 0"),
        json!("255 255"),
        json!("128 128"),
        json!("116 141"),
        json!("140 120"),
        json!("129"),
        Value::Null,
    ];
    let text = table_text("Nikon::PortraitInfoZ7II", 0xa0, "PrintConv");
    cases.extend(conversions("PrintConv", text, &balances));
    for tag in [1, 95] {
        let text = table_text("Nikon::AutoCaptureInfo", tag, "PrintConv");
        let bits = [ivs(&[0, 1, 5, 0x82, 0xfe, 255]), vec![Value::Null]].concat();
        cases.extend(conversions("PrintConv", text, &bits));
    }

    // the first focus area, for each image area and AF area mode it tests
    let mut members = vec![json!({})];
    for (area, mode) in pairs(&ivs(&[0, 1, 4, 8, 9]), &ivs(&[1, 3, 6])) {
        for size in [1, 3, 19] {
            members.push(json!({
                "ImageArea": area,
                "VALUE": { "hash": [["AFAreaMode", mode]] },
                "AFAreaInitialWidth": iv(size),
                "AFAreaInitialHeight": iv(size),
            }));
        }
    }
    let positions = [
        ivs(&[-128, -1, 0, 1, 2, 5, 6, 48, 49, 50, 54, 98, 127]),
        vec![Value::Null],
    ]
    .concat();
    for tag in [0x0be8, 0x0be9] {
        let text = table_text("Nikon::Offset13InfoZ9", tag, "PrintConv");
        let areas = conversions("PrintConv", text, &positions);
        cases.extend(with_members(areas, &members));
    }

    // Hooks, for a firmware version on each side of the ones they test
    let mut members = vec![json!({ "Model": "NIKON Z 8" })];
    for (model, firmware) in pairs(
        &[json!("NIKON Z 8"), json!("NIKON Z 9")],
        &[
            "", "02.00", "02.10", "02.11", "02.99", "03.0", "03.00", "05.00", "05.10",
        ]
        .map(|v| json!(v)),
    ) {
        members.push(json!({ "Model": model, "FirmwareVersion": firmware }));
    }
    for (table, tag) in [
        ("Nikon::SeqInfoZ9", 0x20),
        ("Nikon::MenuSettingsZ8", 72),
        ("Nikon::MenuSettingsZ8", 636),
        ("Nikon::MenuSettingsZ8v2", 0),
        ("Nikon::MenuSettingsZ9v4", 72),
    ] {
        let hook = ExprCase {
            kind: "Hook",
            sub: "Image::ExifTool::ProcessBinaryData",
            text: table_text(table, tag, "Hook"),
            vars: json!({ "$varSize": iv(10) }),
            members: json!({}),
            runs: true,
        };
        cases.extend(with_members(vec![hook], &members));
    }
    cases
}

#[test]
fn encrypted_table_strings_match_perl() {
    let failures = check_expr_cases(&encrypted_table_cases());
    assert!(
        failures.is_empty(),
        "{} cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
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
