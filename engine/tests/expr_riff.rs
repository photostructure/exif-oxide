//! The strings of RIFF.pm's, BMP.pm's and MPEG.pm's tables that need a hand port,
//! against Perl through tests/perl/expr_eval.pl (as
//! engine/tests/expr_fujifilm.rs does). The ones that change the reader are
//! checked on whole files, in engine/src/riff_tests.rs.

#[path = "expr/support.rs"]
mod support;

use serde_json::{json, Value};
use support::{check_expr_cases, ExprCase};

/// `text` on each value, which the engine `runs` or refuses.
fn check(kind: &'static str, text: &'static str, values: &[Value], runs: bool) {
    let cases: Vec<ExprCase> = values
        .iter()
        .map(|v| ExprCase {
            kind,
            sub: "Image::ExifTool::GetValue",
            text,
            vars: json!({ "$val": v }),
            members: json!({}),
            runs,
        })
        .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn bytes(hex: &str) -> Value {
    json!({ "bytes": hex })
}

fn iv(i: i64) -> Value {
    json!({ "iv": i.to_string() })
}

#[test]
fn cue_point_texts_match_perl() {
    let text = r#"my $str=substr($val,4); $str=~s/\0+$//; unpack("V",$val) . " " . $str"#;
    let values = ["020000006e616d650000", "02000000", "ffffffff61006200"];
    check("ValueConv", text, &values.map(bytes), true);
    // (Perl warns)
    check("ValueConv", text, &["020000", ""].map(bytes), false);
}

#[test]
fn labeled_texts_match_perl() {
    let text = r#"
            my @a = unpack('VVa4vvvv', $val);
            $a[2] = "'$a[2]'";
            my $txt = substr($val, 18);
            $txt =~ s/\0+$//;   # remove null terminator
            return join(' ', @a, $txt);
        "#;
    let start = "020000000300000072676e20";
    let values = [
        "0100020003000400",
        "0100020003000400746578740000",
        "01000200030004",
        "010002000300",
        // (Perl warns: the text starts past the end)
        "0100020003",
    ];
    let values = values.map(|rest| bytes(&format!("{start}{rest}")));
    check("ValueConv", text, &values[..4], true);
    check("ValueConv", text, &values[4..], false);
}

#[test]
fn broadcast_values_match_perl() {
    let date = r"$_=$val; tr/-/:/; s/^(\d{4}:\d{2}:\d{2})/$1 /; $_";
    let dates = ["2005-10-0411:12:13", "2005-10-04", "unknown-date", ""];
    check("ValueConv", date, &dates.map(|d| json!(d)), true);
    let reference = r#"my @v=split(" ",$val); $v[0] + $v[1] * 4294967296"#;
    let references = ["1000 2", "4294967295 4294967295"];
    check("ValueConv", reference, &references.map(|r| json!(r)), true);
    check("ValueConv", reference, &[json!("1000")], false);
    let umid = r#"$_=unpack("H*",$val); s/0{64}$//; uc $_"#;
    let zeros = "00".repeat(32);
    let umids = [
        format!("ab12{zeros}"),
        zeros[2..].to_string(),
        "abcdef".into(),
    ];
    check("ValueConv", umid, &umids.map(|u| bytes(&u)), true);
}

#[test]
fn smpte_offsets_match_perl() {
    let text = r"
            my $str = sprintf('%.8x', $val);
            $str =~ s/(..)(..)(..)(..)/$1:$2:$3:$4/;
            return $str;
        ";
    check(
        "ValueConv",
        text,
        &[0, 0x01020304, 0xffffffff].map(iv),
        true,
    );
}

#[test]
fn info_values_match_perl() {
    let software = r"$_=$val; s/(\s*\0)+$//; s/(\s*\0)/, /; s/\0+//g; $_";
    let names = [
        "name \0\0version\0other\0 \0",
        "name",
        "\0\0",
        " \0a",
        "a\n\0b\0\0c",
        "",
    ];
    check("ValueConv", software, &names.map(|n| json!(n)), true);
    check(
        "ValueConv",
        "$_=$val; s/-/:/g; $_",
        &["2005-10-04", "2005", "-"].map(|d| json!(d)),
        true,
    );
    let time = r"
            my @v = split ' ', $val;
            return undef unless @v == 2;
            # the Kodak EASYSHARE Sport stores this incorrectly as a string:
            return $val if $val =~ /^\d{4}:\d{2}:\d{2} \d{2}:\d{2}:\d{2}$/;
            # get time in seconds
            $val = 1e-7 * ($v[0] * 4294967296 + $v[1]);
            # shift from Jan 1, 1601 to Jan 1, 1970
            $val -= 134774 * 24 * 3600 if $val != 0;
            return Image::ExifTool::ConvertUnixTime($val);
        ";
    let times = [
        "29800000 3000000000",
        "0 0",
        "0 1",
        "1",
        "1 2 3",
        "2010:02:03 04:05:06",
        "",
    ];
    check("ValueConv", time, &times.map(|t| json!(t)), true);
    // (Perl warns)
    check("ValueConv", time, &[json!("2010:02:03 noon")], false);
}

#[test]
fn data_rates_match_perl() {
    let text = r"
            my ($unit, $div) = $self->Options('ByteUnit') eq 'Binary' ? ('KiB/s',1024) : ('kB/s',1000);
            my $tmp = $val / $div;
            $tmp > 9999 and $tmp /= $div, $unit =~ s/^./M/;
            sprintf('%.4g %s', $tmp, $unit);
        ";
    let rates = [0, 1, 999, 123_456, 9_999_000, 9_999_001, u32::MAX.into()];
    check("PrintConv", text, &rates.map(iv), true);
}

// MPEG.pm's Composite Duration: nothing but a file size, the bit rates with and
// without ID3 data, bit rates that aren't numbers, and the number of frames.
#[test]
fn mpeg_durations_match_perl() {
    let text = r"
            if ($val[4] and defined $val[5] and defined $val[6]) {
                # calculate from number of VBR audio frames
                my $mfs = $prt[5] / ($val[6] == 3 ? 144 : 72);
                # calculate using VBR length
                return 8 * $val[4] / $mfs;
            }
            # calculate duration as file size divided by total bitrate
            # (note: this is only approximate!)
            return undef unless $val[2] or $val[3];
            return undef if $val[2] and not $val[2] =~ /^\d+$/;
            return undef if $val[3] and not $val[3] =~ /^\d+$/;
            return (8 * ($val[0] - ($val[1]||0))) / (($val[2]||0) + ($val[3]||0));
        ";
    let (size, id3) = (iv(500000), iv(1000));
    let cases: Vec<ExprCase> = [
        json!([size]),
        json!([size, null, "128000"]),
        json!([size, id3, "128000", iv(1500000)]),
        json!([size, id3, null, iv(1500000)]),
        json!([size, null, "free", iv(1500000)]),
        json!([size, null, "128000", "Variable"]),
        json!([size, null, "128000", null, iv(400), iv(0), iv(3)]),
        json!([size, null, "128000", null, iv(400), iv(0), iv(2)]),
        json!([size, null, "128000", null, iv(400), null, iv(2)]),
    ]
    .into_iter()
    .map(|val| ExprCase {
        kind: "ValueConv",
        sub: "Image::ExifTool::GetValue",
        text,
        vars: json!({
            "@val": { "array": val },
            "@prt": { "array": [null, null, null, null, null, iv(44100)] },
        }),
        members: json!({}),
        runs: true,
    })
    .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// MPEG.pm's Composite AudioBitrate: version 1, the other versions, no bytes, and
// no frames.
#[test]
fn mpeg_audio_bitrates_match_perl() {
    let text = r"
            return undef unless $val[3];
            my $mfs = $prt[1] / ($val[0] == 3 ? 144 : 72);
            return $mfs * $val[2] / $val[3];
        ";
    let cases: Vec<ExprCase> = [
        json!([iv(3), iv(0), iv(400000), iv(1000)]),
        json!([iv(2), iv(0), iv(400000), iv(1000)]),
        json!([iv(3), iv(0), iv(4294967295), iv(3)]),
        json!([iv(0), iv(0), iv(0), iv(7)]),
        json!([iv(3), iv(0), iv(400000), iv(0)]),
    ]
    .into_iter()
    .map(|val| ExprCase {
        kind: "ValueConv",
        sub: "Image::ExifTool::GetValue",
        text,
        vars: json!({
            "@val": { "array": val },
            "@prt": { "array": [null, iv(44100)] },
        }),
        members: json!({}),
        runs: true,
    })
    .collect();
    let failures = check_expr_cases(&cases);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn meters_match_perl() {
    let text = r"$val =~ s/(\d+) (\d+)/$2\/$1/; $val";
    check(
        "PrintConv",
        text,
        &["4 3", "4", "0 0", ""].map(|m| json!(m)),
        true,
    );
}

#[test]
fn bitmap_fractions_match_perl() {
    let value = r#"
        my @a = split ' ', $val;
        $_ /= 0x40000000 foreach @a;
        "@a";
    "#;
    let print = r#"
        my @a = split ' ', $val;
        $_ = sprintf('%.6f', $_) foreach @a;
        "@a";
    "#;
    let values = ["1073741824 1 4294967295", "0", ""].map(|v| json!(v));
    check("ValueConv", value, &values, true);
    let values = ["1 9.31322574615479e-10 3.99999999906868", ""].map(|v| json!(v));
    check("PrintConv", print, &values, true);
}
