//! Hand-ported table code from Pentax.pm's tables, in source order.

use crate::expr::port::{arg, group, numeric_use, string_use, subst_literal, substitute, tr_one};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::pentax::{
    af_areas_k3iii, af_point_names_k3iii, af_point_values_k3iii, crypt_shutter_count, print_filter,
};
use crate::perl::{self, PerlError, Scalar};
use crate::reader::hget;
use crate::regex;

use super::exif::{get, put, subst_val};
use super::sony::reading;

/// `split ' ', $val`, which must give at least `n` values: Perl warns where
/// the code uses a missing one.
fn split_at_least(val: &Scalar, n: usize) -> Result<Vec<Scalar>, PerlError> {
    let v = perl::split_awk(val, 0);
    if v.len() < n {
        return Err(PerlError::Unsupported(format!(
            "{} values where the conversion uses {n} (Perl warns)",
            v.len()
        )));
    }
    Ok(v)
}

/// `%pentaxLensTypes` OTHER sub: the lens for a series number that some
/// cameras report in place of the right one.
fn pentax_lens_types_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 1).is_true() {
        return Ok(Scalar::Undef);
    }
    let (given, conv) = (arg(args, 0), arg(args, 2));
    string_use(env, &given, "$val", "substitution (s///)")?;
    let mut val = given.to_bytes().into_owned();
    // $val =~ s/^FROM /TO /
    let subst = |val: &mut Vec<u8>, from: &[u8], to: &[u8]| {
        let found = val.starts_with(from);
        if found {
            val.splice(..from.len(), to.iter().copied());
        }
        found
    };
    let lens = |val: &[u8], mark: &[u8]| {
        let name = hget(&conv, val);
        name.is_true().then(|| {
            let parts = [&name.to_bytes()[..], mark, b" (", &given.to_bytes(), b")"];
            Scalar::Str(parts.concat())
        })
    };
    // *istD may report a series number of 4 for series 7 lenses
    if subst(&mut val, b"4 ", b"7 ") {
        if let Some(name) = lens(&val, b"") {
            return Ok(name);
        }
    }
    // cameras that don't recognize SDM lenses (eg. older K10 firmware)
    // may report series 7 instead of 8
    if subst(&mut val, b"7 ", b"8 ") {
        if let Some(name) = lens(&val, b" ?") {
            return Ok(name);
        }
    }
    // there seems to some inconsistency between FA and DFA lenses for the 645D...
    if subst(&mut val, b"11 ", b"13 ") || subst(&mut val, b"13 ", b"11 ") {
        if let Some(name) = lens(&val, b" ?") {
            return Ok(name);
        }
    }
    Ok(Scalar::Undef)
}

/// `%pentaxFirmwareID` ValueConv sub: four bytes with every bit toggled.
fn firmware_id(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "", "numeric eq (==)")?;
    if val.to_bytes().len() != 4 {
        return Ok(val);
    }
    let a: Vec<Scalar> = val
        .to_bytes()
        .iter()
        .map(|b| Scalar::Int(i64::from(b ^ 0xff)))
        .collect();
    Ok(Scalar::Str(perl::sprintf(b"%d %.2d %.2d %.2d", &a)?))
}

/// `%convertMeteringSegments` PrintConv sub: approximate light values.
fn metering_segments(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$_[0]", "split")?;
    let mut segments = Vec::new();
    for v in perl::split_awk(&val, 0) {
        numeric_use(env, &v, "$_", "numeric eq (==)")?;
        segments.push(if v.num_eq(&Scalar::Int(255)) {
            Scalar::from("n/a")
        } else if v.num_eq(&Scalar::Int(0)) {
            Scalar::from("0")
        } else {
            let lv = v.div(&Scalar::Int(8))?.sub(&Scalar::Int(6));
            Scalar::Str(perl::sprintf(b"%.1f", &[lv])?)
        });
    }
    Ok(perl::join(&Scalar::from(" "), &segments))
}

/// `%colorTemp` ValueConv sub: Kelvin and the shifts AB and GM.
fn color_temp_value_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "", "numeric eq (==)")?;
    let [hi, lo, _, shifts] = val.to_bytes()[..] else {
        return Ok(val);
    };
    let kelvin = 53190 - i64::from(u16::from_be_bytes([hi, lo]));
    let signed = |n: u8| i64::from(n) - if n >= 8 { 16 } else { 0 };
    let text = format!("{kelvin} {} {}", signed(shifts & 0x0f), signed(shifts >> 4));
    Ok(Scalar::from(&text[..]))
}

/// `%colorTemp` PrintConv sub: a sign before positive shifts, and a space
/// before zeros.
fn color_temp_print_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$_", "substitution (s///)")?;
    let (text, _) = substitute(b" ([1-9])", "", true, &val.to_bytes(), &mut |s, m| {
        Ok([b" +", &group(s, m, 1).to_bytes()[..]].concat())
    })?;
    let (text, _) = substitute(b" 0", "", true, &text, &mut |_, _| Ok(b"  0".to_vec()))?;
    Ok(Scalar::Str(text))
}

/// `%kelvinWB` ValueConv sub.
fn kelvin_wb(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "shift", "split")?;
    let a = split_at_least(&val, 4)?;
    for x in &a[..4] {
        numeric_use(env, x, "", "subtraction (-)")?;
    }
    let scale = Scalar::Int(8192);
    let values = [
        Scalar::Int(53190).sub(&a[0]),
        a[1].clone(),
        a[2].div(&scale)?,
        a[3].div(&scale)?,
    ];
    Ok(perl::join(&Scalar::from(" "), &values))
}

/// Pentax::Main AutoBracketing ValueConv of the first value: the step size.
fn auto_bracketing_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric lt (<)")?;
    if val.num_lt(&Scalar::Int(10)) {
        numeric_use(env, &val, "$val", "division (/)")?;
        return val.div(&Scalar::Int(3));
    }
    if val.num_lt(&Scalar::Int(20)) {
        return Ok(val.sub(&Scalar::Float(9.5)));
    }
    for (flag, step) in [(0x1000, "/2"), (0x2000, "/3")] {
        if val.bit_and(&Scalar::Int(flag)).is_true() {
            return Ok(val.sub(&Scalar::Int(flag)).concat(&Scalar::from(step)));
        }
    }
    Ok(val) // (shouldn't happen)
}

/// Pentax::Main AutoBracketing PrintConv sub: the step size, and the kind
/// and size of an extended bracket.
fn auto_bracketing_print_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "shift", "split")?;
    let mut v = perl::split_awk(&val, 0);
    if let Some(step) = v.first_mut() {
        if step.is_true() && !step.to_bytes().contains(&b'/') {
            numeric_use(env, step, "$v[0]", "sprintf")?;
            *step = Scalar::Str(perl::sprintf(b"%.1f", std::slice::from_ref(step))?);
        }
    }
    if let Some(extended) = v.get_mut(1) {
        *extended = if extended.is_true() {
            numeric_use(env, extended, "$v[1]", "right bitshift (>>)")?;
            let t = extended.shift_right(&Scalar::Int(8));
            let size = extended.bit_and(&Scalar::Int(0xff));
            let kind = match t.to_uv() {
                1 => Scalar::from("WB-BA"),
                2 => Scalar::from("WB-GM"),
                3 => Scalar::from("Saturation"),
                4 => Scalar::from("Sharpness"),
                5 => Scalar::from("Contrast"),
                6 => Scalar::from("Hue"),
                7 => Scalar::from("HighLowKey"),
                _ => Scalar::Str([b"Unknown(", &t.to_bytes()[..], b")"].concat()),
            };
            Scalar::Str(perl::sprintf(b"%s+%d", &[kind, size])?)
        } else {
            Scalar::from("No Extended Bracket")
        };
    }
    Ok(perl::join(&Scalar::from(" EV, "), &v))
}

/// Pentax::Main SensorSize ValueConv.
fn sensor_size(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut a = perl::split_awk(&val, 0);
    for x in &mut a {
        numeric_use(env, x, "$_", "division (/)")?;
        *x = x.div(&Scalar::Int(500))?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Pentax::Main IntervalShooting PrintConv OTHER sub.
fn interval_shooting_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    string_use(env, &val, "$val", "substitution (s///)")?;
    let (text, n) = substitute(br"(\d+) (\d+)", "", false, &val.to_bytes(), &mut |s, m| {
        let g = |n| group(s, m, n).to_bytes().into_owned();
        Ok([b"Shot ", &g(1)[..], b" of ", &g(2)].concat())
    })?;
    Ok(if n > 0 { Scalar::Str(text) } else { val })
}

/// Pentax::Main ClarityControl PrintConv OTHER sub.
fn clarity_control_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes();
    let Some(m) = regex::find_at(br"^1 (-?\d+)$", "", &text, 0)? else {
        return Ok(Scalar::Str([b"Unknown (", &text[..], b")"].concat()));
    };
    let clarity = group(&text, &m, 1);
    if !clarity.is_true() {
        return Ok(Scalar::Int(0));
    }
    Ok(Scalar::Str(perl::sprintf(b"%+d", &[clarity])?))
}

/// LensInfo2, LensInfo3 and LensInfo4 LensType ValueConv.
fn lens_type_4(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    lens_type(env, 2)
}

/// LensInfo5 LensType ValueConv.
fn lens_type_5(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    lens_type(env, 3)
}

/// The LensType ValueConvs, which differ in the position of the lens model:
/// the series and model numbers.
fn lens_type(env: &mut EvalEnv, at: usize) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let v = split_at_least(&val, at + 2)?;
    for x in &v {
        numeric_use(env, x, "", "bitwise and (&)")?;
    }
    let series = v[0].bit_and(&Scalar::Int(0x0f));
    // (always high byte first)
    let model = v[at].mul(&Scalar::Int(256)).add(&v[at + 1]);
    Ok(perl::join(&Scalar::from(" "), &[series, model]))
}

/// FlashInfo ExternalFlashGuideNumber ValueConv.
fn external_flash_guide_number(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    if !val.is_true() {
        return Ok(Scalar::Int(0));
    }
    numeric_use(env, &val, "$val", "numeric eq (==)")?;
    if val.num_eq(&Scalar::Int(29)) {
        val = Scalar::Int(-3); // -3 is stored as 0x1d
        put(env, "val", val.clone());
    }
    let power = val.div(&Scalar::Int(16))?.add(&Scalar::Int(4));
    Ok(Scalar::Int(2).pow(&power))
}

/// CameraInfo ManufactureDate ValueConv.
fn manufacture_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let text = val.to_bytes();
    // Optio A10 and A20 leave "200" off the year
    for (pattern, century) in [
        (&br"^(\d{4})(\d{2})(\d{2})$"[..], ""),
        (br"^(\d)(\d{2})(\d{2})$", "200"),
    ] {
        string_use(env, &val, "$val", "pattern match (m//)")?;
        if let Some(m) = regex::find_at(pattern, "", &text, 0)? {
            let g = |n| group(&text, &m, n).to_bytes().into_owned();
            let date = [century.as_bytes(), &g(1), b":", &g(2), b":", &g(3)];
            return Ok(Scalar::Str(date.concat()));
        }
    }
    string_use(env, &val, "$val", "concatenation (.) or string")?;
    Ok(Scalar::Str([b"Unknown (", &text[..], b")"].concat()))
}

/// AFInfo AFPointValues ValueConv: unsigned 16-bit integers as signed ones.
fn af_point_values(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut a = perl::split_awk(&val, 0);
    for x in &mut a {
        numeric_use(env, x, "$_", "numeric gt (>)")?;
        if x.num_gt(&Scalar::Int(32767)) {
            *x = x.sub(&Scalar::Int(65536));
        }
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Pentax::Main ExposureCompensation ValueConv, of the first of 2 values.
fn first_exposure_compensation(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = subst_val(env, b" .*", false, b"")?;
    numeric_use(env, &val, "$val", "subtraction (-)")?;
    val.sub(&Scalar::Int(50)).div(&Scalar::Int(10))
}

/// Pentax::Main RawImageSize PrintConv.
fn raw_image_size(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut size = get(env, "val");
    subst_literal(env, &mut size, "$_", b" ", "", false, b"x")?;
    Ok(size)
}

/// Pentax::Main FaceDetect RawConv: `$$self{FacesDetected}`, the second
/// value.
fn faces_detected(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes();
    if let Some(m) = regex::find_at(br" (\d+)", "", &text, 0)? {
        env.reader.set_member(b"FacesDetected", group(&text, &m, 1));
    }
    Ok(val)
}

/// The values of `split(" ",$val)`, each converted.
fn map_values(
    env: &mut EvalEnv,
    op: &str,
    convert: impl Fn(&Scalar) -> Result<Scalar, PerlError>,
) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut a = perl::split_awk(&val, 0);
    for x in &mut a {
        numeric_use(env, x, "$_", op)?;
        *x = convert(x)?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Pentax::Main ColorMatrixA and ColorMatrixB ValueConv.
fn color_matrix_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    map_values(env, "division (/)", |x| x.div(&Scalar::Int(8192)))
}

/// Pentax::Main ColorMatrixA and ColorMatrixB PrintConv.
fn color_matrix_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    map_values(env, "sprintf", |x| {
        let text = perl::sprintf(b"%.5f", std::slice::from_ref(x))?;
        Ok(Scalar::Str(text))
    })
}

/// LensData NewLensDataHook Hook.
fn new_lens_data_hook(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let new_lens_data = env.reader.member(b"NewLensData").unwrap_or_default();
    if new_lens_data.is_true() {
        let var_size = get(env, "varSize");
        put(env, "varSize", var_size.add(&Scalar::Int(1)));
    }
    Ok(Scalar::Undef)
}

/// CameraInfo ProductionCode ValueConv.
fn production_code(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b' ', b'.')?;
    put(env, "val", val.clone());
    Ok(val)
}

/// CAFPointInfo NumCAFPoints RawConv: the product of the width and height.
fn num_caf_points(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let height = val.bit_and(&Scalar::Int(0x0f));
    numeric_use(env, &val, "$val", "right bitshift (>>)")?;
    let width = val.shift_right(&Scalar::Int(4));
    env.reader.set_member(b"NumCAFPoints", height.mul(&width));
    Ok(val)
}

/// AFInfoK3III AFFrameSize and AFAreaSize PrintConv.
fn space_to_x(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, b" ", false, b"x")
}

/// LensInfoQ LensInfo ValueConv.
fn space_after_mm(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, b"mm", false, b"mm ")
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ s/ .*//; ($val - 50) / 10",
        port: first_exposure_compensation,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$_=$val;s/ /x/;$_",
        port: raw_image_size,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$val =~ / (\d+)/ and $$self{FacesDetected} = $1; $val",
        port: faces_detected,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"join(" ",map({ $_/8192 } split(" ",$val)))"#,
        port: color_matrix_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"join(" ",map({sprintf("%.5f",$_)} split(" ",$val)))"#,
        port: color_matrix_print_conv,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: "$varSize += 1 if $$self{NewLensData}",
        port: new_lens_data_hook,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~tr/ /./; $val",
        port: production_code,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "$$self{NumCAFPoints} = ($val & 0x0f) * ($val >> 4); $val",
        port: num_caf_points,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~s/ /x/; $val",
        port: space_to_x,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~s/mm/mm /; $val",
        port: space_after_mm,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            return $val / 3 if $val < 10;
            return $val - 9.5 if $val < 20;
            return ($val - 0x1000) . '/2' if $val & 0x1000;
            return ($val - 0x2000) . '/3' if $val & 0x2000;
            return $val; # (shouldn't happen)
        ",
        port: auto_bracketing_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @a=split(" ",$val); $_/=500 foreach @a; join(" ",@a)"#,
        port: sensor_size,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @v = split(' ',$val);
            $v[0] &= 0x0f;
            $v[1] = $v[2] * 256 + $v[3]; # (always high byte first)
            return "$v[0] $v[1]";
        "#,
        port: lens_type_4,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @v = split(' ',$val);
            $v[0] &= 0x0f;
            $v[1] = $v[3] * 256 + $v[4]; # (always high byte first)
            return "$v[0] $v[1]";
        "#,
        port: lens_type_5,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            return 0 unless $val;
            $val = -3 if $val == 29;  # -3 is stored as 0x1d
            return 2**($val/16 + 4);
        ",
        port: external_flash_guide_number,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            $val =~ /^(\d{4})(\d{2})(\d{2})$/ and return "$1:$2:$3";
            # Optio A10 and A20 leave "200" off the year
            $val =~ /^(\d)(\d{2})(\d{2})$/ and return "200$1:$2:$3";
            return "Unknown ($val)";
        "#,
        port: manufacture_date,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @a=split " ",$val;$_>32767 and $_-=65536 foreach @a;join " ",@a"#,
        port: af_point_values,
    },
];

const FILE: &str = "Image/ExifTool/Pentax.pm";

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon(FILE, 82),
        port: pentax_lens_types_other,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Pentax::PrintFilter"),
        port: print_filter,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 772),
        port: firmware_id,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 792),
        port: metering_segments,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 811),
        port: color_temp_value_conv,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 826),
        port: color_temp_print_conv,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 838),
        port: kelvin_wb,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 1655),
        port: auto_bracketing_print_conv,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Pentax::CryptShutterCount"),
        port: crypt_shutter_count,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 2698),
        port: interval_shooting_other,
    },
    CodePort {
        code: CodeKey::Anon(FILE, 2734),
        port: clarity_control_other,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Pentax::AFPointValuesK3III"),
        port: af_point_values_k3iii,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Pentax::AFPointNamesK3III"),
        port: af_point_names_k3iii,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Pentax::AFAreasK3III"),
        port: af_areas_k3iii,
    },
];
