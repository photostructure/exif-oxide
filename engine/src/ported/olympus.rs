//! Hand-ported table code from Olympus.pm's tables and Composite tags, in
//! source order.

use crate::exiftool::decode_bits;
use crate::expr::binding::array_var;
use crate::expr::port::{
    arg, group, grps_from_val0, numeric_use, reader_call, string_use, subst_literal, substitute,
};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{perl_warn, EvalEnv, EvalSite};
use crate::perl::{self, PerlError, PerlHash, Scalar};
use crate::reader::hget;
use crate::regex;

use super::exif::{get, put, subst_val};

fn unsupported<T>(what: &str) -> Result<T, PerlError> {
    Err(PerlError::Unsupported(what.into()))
}

/// `split ' ', $val`
pub(super) fn split_val(env: &mut EvalEnv) -> Result<Vec<Scalar>, PerlError> {
    let v = get(env, "val");
    string_use(env, &v, "$val", "split")?;
    Ok(perl::split_awk(&v, 0))
}

/// The concatenation of `parts`, each a value and the name Perl's
/// uninitialized warning gives it.
fn concat(env: &mut EvalEnv, parts: &[(&Scalar, &str)]) -> Result<Scalar, PerlError> {
    let mut out = Vec::new();
    for (value, name) in parts {
        string_use(env, value, name, "concatenation (.) or string")?;
        out.extend_from_slice(&value.to_bytes());
    }
    Ok(Scalar::Str(out))
}

/// `$names{$key} || "Unknown ($key)"`
fn name_or_unknown(
    env: &mut EvalEnv,
    names: &[(i64, &str)],
    key: &Scalar,
    var: &str,
) -> Result<Scalar, PerlError> {
    string_use(env, key, var, "hash element")?;
    let text = key.to_bytes();
    if let Some((_, name)) = names
        .iter()
        .find(|(n, _)| n.to_string().as_bytes() == text.as_ref())
    {
        return Ok(Scalar::from(*name));
    }
    let (open, close) = (Scalar::from("Unknown ("), Scalar::from(")"));
    concat(env, &[(&open, ""), (key, var), (&close, "")])
}

/// `$names[$index] || "Unknown ($index)"`
fn element_or_unknown(
    env: &mut EvalEnv,
    names: &[&str],
    index: &Scalar,
) -> Result<Vec<u8>, PerlError> {
    numeric_use(env, index, "", "array element")?;
    let i = index.to_iv();
    let i = if i < 0 { i + names.len() as i64 } else { i };
    Ok(match usize::try_from(i).ok().and_then(|i| names.get(i)) {
        Some(name) => name.as_bytes().to_vec(),
        None => [b"Unknown (", &index.to_bytes()[..], b")"].concat(),
    })
}

/// Olympus::Main SpecialMode PrintConv sub.
fn special_mode(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$val", "split")?;
    let v = perl::split_awk(&val, 0);
    if v.len() < 3 {
        return Ok(val);
    }
    let v0 = ["Normal", "Unknown (1)", "Fast", "Panorama"];
    let v2 = [
        "(none)",
        "Left to Right",
        "Right to Left",
        "Bottom to Top",
        "Top to Bottom",
    ];
    let mut out = element_or_unknown(env, &v0, &v[0])?;
    out.extend_from_slice(b", Sequence: ");
    out.extend_from_slice(&v[1].to_bytes());
    out.extend_from_slice(b", Panorama: ");
    out.extend(element_or_unknown(env, &v2, &v[2])?);
    Ok(Scalar::Str(out))
}

/// Olympus::Main Quality PrintConv sub: the values differ between camera
/// types.
fn quality(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    // all SX camera types except SX151
    let t1 = [
        (0, "SQ (Low)"),
        (1, "HQ (Normal)"),
        (2, "SHQ (Fine)"),
        (6, "RAW"),
    ];
    // all other types (except D4322, ref 22)
    let t2 = [
        (1, "SQ (Low)"),
        (2, "HQ (Normal)"),
        (3, "SHQ (Fine)"),
        (4, "RAW"),
        (5, "Medium-Fine"),
        (6, "Small-Fine"),
        (33, "Uncompressed"),
    ];
    let camera_type = env.reader.member(b"CameraType").unwrap_or_default();
    string_use(env, &camera_type, "", "pattern match (m//)")?;
    if regex::is_match_at(br"^(SX(?!151\b)|D4322)", "", &camera_type.to_bytes())? {
        name_or_unknown(env, &t1, &val, "$val")
    } else {
        name_or_unknown(env, &t2, &val, "$val")
    }
}

/// Olympus::Main DigitalZoom PrintConv.
fn digital_zoom(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = get(env, "val");
    string_use(env, &v, "$val", "pattern match (m//)")?;
    if !v.to_bytes().contains(&b'.') {
        // (.= doesn't warn about an undef left side)
        v = v.concat(&Scalar::from(".0"));
        put(env, "val", v.clone());
    }
    Ok(v)
}

/// Olympus::Main CameraType ValueConv, and Equipment SerialNumber and
/// LensSerialNumber PrintConv.
fn trim_space(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"\s+$", false, b"")
}

/// Olympus::Main RedBalance and BlueBalance ValueConv.
fn balance(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = subst_val(env, b" .*", false, b"")?;
    numeric_use(env, &v, "$val", "division (/)")?;
    v.div(&Scalar::Int(256))
}

/// Olympus::Equipment BodyFirmwareVersion, LensFirmwareVersion,
/// ExtenderFirmwareVersion and FlashFirmwareVersion PrintConv.
fn firmware_version(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = get(env, "val");
    numeric_use(env, &v, "$val", "sprintf")?;
    let hex = perl::sprintf(b"%x", &[v])?;
    let (out, _) = substitute(b"(.{3})$", "", false, &hex, &mut |s, m| {
        Ok([b".", &group(s, m, 1).to_bytes()[..]].concat())
    })?;
    put(env, "val", Scalar::Str(out.clone()));
    Ok(Scalar::Str(out))
}

/// `my @a=split(" ",$val); sprintf($format,@a[...])`
fn sprintf_elements(
    env: &mut EvalEnv,
    format: &[u8],
    indices: &[usize],
) -> Result<Scalar, PerlError> {
    let a = split_val(env)?;
    let mut values = Vec::new();
    for &i in indices {
        let Some(v) = a.get(i) else {
            return unsupported("a lens or extender ID with too few numbers (Perl warns)");
        };
        numeric_use(env, v, "", "sprintf")?;
        values.push(v.clone());
    }
    Ok(Scalar::Str(perl::sprintf(format, &values)?))
}

/// Olympus::Equipment LensType ValueConv.
fn lens_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    sprintf_elements(env, b"%x %.2x %.2x", &[0, 2, 3])
}

/// Olympus::Equipment Extender ValueConv.
fn extender(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    sprintf_elements(env, b"%x %.2x", &[0, 2])
}

/// Olympus::CameraSettings AFPointSelected ValueConv: ignore the first
/// undefined value.
fn af_point_selected_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"\S* ", false, b"")
}

/// Olympus::CameraSettings AFPointSelected PrintConv.
fn af_point_selected(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = get(env, "val");
    string_use(env, &v, "$val", "pattern match (m//)")?;
    if regex::is_match_at(b"undef", "", &v.to_bytes())? {
        return Ok(Scalar::from("n/a"));
    }
    let mut percents = Vec::new();
    for x in split_val(env)? {
        numeric_use(env, &x, "$_", "multiplication (*)")?;
        percents.push(x.mul(&Scalar::Int(100)));
    }
    if percents.len() != 4 {
        return unsupported(
            "AFPointSelected without 4 values (Perl warns of the missing or redundant argument)",
        );
    }
    Ok(Scalar::Str(perl::sprintf(
        b"(%d%%,%d%%) (%d%%,%d%%)",
        &percents,
    )?))
}

/// `sub { shift }`: FlashIntensity and ManualFlashStrength OTHER subs, which
/// pass other values straight through.
fn pass_through(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    Ok(arg(args, 0))
}

/// Olympus::CameraSettings CustomSaturation PrintConv.
fn custom_saturation(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    let (a, b, c) = (arg(&v, 0), arg(&v, 1), arg(&v, 2));
    let model = env.reader.member(b"Model").unwrap_or_default();
    string_use(env, &model, "", "pattern match (m//)")?;
    let text = |s: &'static str| Scalar::from(s);
    if regex::is_match_at(br"^E-1\b", "", &model.to_bytes())? {
        if v.len() < 3 {
            return unsupported("CustomSaturation of an E-1 with too few numbers (Perl warns)");
        }
        for x in [&a, &b, &c] {
            numeric_use(env, x, "", "subtraction (-)")?;
        }
        let (a, c) = (a.sub(&b), c.sub(&b));
        let (cs, min, end) = (text("CS"), text(" (min CS0, max CS"), text(")"));
        return concat(
            env,
            &[(&cs, ""), (&a, ""), (&min, ""), (&c, ""), (&end, "")],
        );
    }
    let (min, max, end) = (text(" (min "), text(", max "), text(")"));
    concat(
        env,
        &[
            (&a, "$a"),
            (&min, ""),
            (&b, "$b"),
            (&max, ""),
            (&c, "$c"),
            (&end, ""),
        ],
    )
}

/// Olympus::CameraSettings ContrastSetting, SharpnessSetting,
/// PictureModeSaturation, PictureModeContrast and PictureModeSharpness
/// PrintConv.
fn value_min_max(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    let (min, max) = (Scalar::from(" (min "), Scalar::from(", max "));
    concat(
        env,
        &[
            (&arg(&v, 0), ""),
            (&min, ""),
            (&arg(&v, 1), ""),
            (&max, ""),
            (&arg(&v, 2), ""),
            (&Scalar::from(")"), ""),
        ],
    )
}

/// Olympus::CameraSettings DriveMode PrintConv.
fn drive_mode(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    let (mut a, mut b, c) = (arg(&v, 0), arg(&v, 1), arg(&v, 2));
    let (mut e, f) = (arg(&v, 4), arg(&v, 5));
    if b.is_true() {
        b = Scalar::from(", Shot ").concat(&b);
    } else {
        b = Scalar::from("");
    }
    let mut electronic = !e.is_defined();
    if !electronic {
        numeric_use(env, &e, "$e", "numeric eq (==)")?;
        electronic = e.num_eq(&Scalar::Int(4));
    }
    if electronic {
        e = Scalar::from("");
    } else {
        let shutters = [(0, "Mechanical shutter"), (2, "Anti-shock")];
        e = Scalar::from("; ").concat(&name_or_unknown(env, &shutters, &e, "$e")?);
    }
    numeric_use(env, &a, "$a", "numeric eq (==)")?;
    if a.num_eq(&Scalar::Int(5)) && c.is_defined() {
        let mut names = PerlHash::new();
        for (bit, name) in ["AE", "WB", "FL", "MF", "ISO", "AE Auto", "Focus"]
            .into_iter()
            .enumerate()
        {
            names.insert(bit.to_string().into_bytes(), Scalar::from(name));
        }
        a = decode_bits(&c, &Scalar::new_hash(names), &Scalar::Undef, &mut |w| {
            perl_warn(env, w)
        })?
        .concat(&Scalar::from(" Bracketing"));
        subst_literal(env, &mut a, "$a", b", ", "", true, b"+")?;
    } else if f.is_true() {
        // for newer models (E-M1 and later) look at byte 6 for other shooting modes
        let modes = [
            // Mechanical shutter modes
            (0x01, "Single Shot"),
            (0x02, "Sequential L"),
            (0x03, "Sequential H"),
            (0x07, "Sequential"),
            // Anti-shock modes
            (0x11, "Single Shot"),
            (0x12, "Sequential L"),
            (0x13, "Sequential H"),
            (0x14, "Self-Timer 12 sec"),
            (0x15, "Self-Timer 2 sec"),
            (0x16, "Custom Self-Timer"),
            (0x17, "Sequential"),
            // Electronical shutter modes
            (0x21, "Single Shot"),
            (0x22, "Sequential L"),
            (0x23, "Sequential H"),
            (0x24, "Self-Timer 2 sec"),
            (0x25, "Self-Timer 12 sec"),
            (0x26, "Custom Self-Timer"),
            (0x27, "Sequential"),
            (0x28, "Sequential SH1"),
            (0x29, "Sequential SH2"),
            (0x30, "HighRes Shot"), // only E-M models
            (0x41, "ProCap H"),
            (0x42, "ProCap L"),
            (0x43, "ProCap"),
            (0x48, "ProCap SH1"),
            (0x49, "ProCap SH2"),
        ];
        a = name_or_unknown(env, &modes, &f, "$f")?;
    } else {
        let modes = [
            (0, "Single Shot"),
            (1, "Continuous Shooting"),
            (2, "Exposure Bracketing"),
            (3, "White Balance Bracketing"),
            (4, "Exposure+WB Bracketing"),
        ];
        a = name_or_unknown(env, &modes, &a, "$a")?;
    }
    Ok(a.concat(&b).concat(&e))
}

/// Olympus::CameraSettings PanoramaMode PrintConv.
fn panorama_mode(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    let (a, b) = (arg(&v, 0), arg(&v, 1));
    if !a.is_true() {
        return Ok(Scalar::from("Off"));
    }
    let modes = [
        (1, "Left to Right"),
        (2, "Right to Left"),
        (3, "Bottom to Top"),
        (4, "Top to Bottom"),
    ];
    let mode = name_or_unknown(env, &modes, &a, "$a")?;
    let shot = Scalar::from(", Shot ");
    concat(env, &[(&mode, ""), (&shot, ""), (&b, "$b")])
}

/// Olympus::CameraSettings StackedImage OTHER sub: a value whose second
/// number is the number of images.
fn stacked_image_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 1).is_true() {
        return unsupported("inverse conversion");
    }
    let (val, conv) = (arg(args, 0), arg(args, 2));
    string_use(env, &val, "$val", "substitution (s///)")?;
    let mut num = Scalar::Undef;
    let (key, n) = substitute(br" (\d+)", "", false, &val.to_bytes(), &mut |s, m| {
        num = group(s, m, 1);
        Ok(b" *".to_vec())
    })?;
    let name = if n > 0 {
        hget(&conv, &key)
    } else {
        Scalar::Undef
    };
    if !name.is_true() {
        let (open, close) = (Scalar::from("Unknown ("), Scalar::from(")"));
        return concat(env, &[(&open, ""), (&val, "$_[0]"), (&close, "")]);
    }
    let (out, _) = substitute(br"\*", "", false, &name.to_bytes(), &mut |_, _| {
        Ok(num.to_bytes().into_owned())
    })?;
    Ok(Scalar::Str(out))
}

/// Olympus::CameraSettings ManometerReading ValueConv.
fn manometer_reading_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut a = split_val(env)?;
    for x in &mut a {
        numeric_use(env, x, "$_", "division (/)")?;
        *x = x.div(&Scalar::Int(10))?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Olympus::CameraSettings ManometerReading PrintConv.
fn manometer_reading(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = get(env, "val");
    string_use(env, &v, "$val", "substitution (s///)")?;
    let (out, n) = substitute(br"(\S+) (\S+)", "", false, &v.to_bytes(), &mut |s, m| {
        let g = |i| group(s, m, i).to_bytes().into_owned();
        Ok([&g(1)[..], b" m, ", &g(2), b" ft"].concat())
    })?;
    if n == 0 {
        return Ok(v);
    }
    put(env, "val", Scalar::Str(out.clone()));
    Ok(Scalar::Str(out))
}

/// `$val=~s/ 1$//`: whether the level gauge was on, and the angle in `$val`
/// without that flag.
fn gauge_angle(env: &mut EvalEnv) -> Result<Option<Scalar>, PerlError> {
    let mut v = get(env, "val");
    if subst_literal(env, &mut v, "$val", b" 1$", "", false, b"")? == 0 {
        return Ok(None);
    }
    put(env, "val", v.clone());
    Ok(Some(v))
}

/// Olympus::CameraSettings RollAngle ValueConv.
fn roll_angle(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let Some(v) = gauge_angle(env)? else {
        return Ok(Scalar::from("n/a"));
    };
    numeric_use(env, &v, "$val", "negation (-)")?;
    v.neg().div(&Scalar::Int(10))
}

/// Olympus::CameraSettings PitchAngle ValueConv.
fn pitch_angle(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let Some(v) = gauge_angle(env)? else {
        return Ok(Scalar::from("n/a"));
    };
    numeric_use(env, &v, "$val", "division (/)")?;
    v.div(&Scalar::Int(10))
}

/// Olympus::FocusInfo FocusDistance ValueConv.
fn focus_distance(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let a = arg(&split_val(env)?, 0);
    numeric_use(env, &a, "$a", "numeric eq (==)")?;
    if a.num_eq(&Scalar::Int(0xffffffff)) {
        return Ok(Scalar::Int(0));
    }
    numeric_use(env, &a, "$a", "division (/)")?;
    a.div(&Scalar::Int(1000))
}

/// Olympus::FocusInfo ManualFlash PrintConv.
fn manual_flash(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    let (a, mut b) = (arg(&v, 0), arg(&v, 1));
    if !a.is_true() {
        return Ok(Scalar::from("Off"));
    }
    numeric_use(env, &b, "$b", "numeric eq (==)")?;
    b = if b.num_eq(&Scalar::Int(1)) {
        Scalar::from("Full")
    } else {
        concat(env, &[(&Scalar::from("1/"), ""), (&b, "$b")])?
    };
    Ok(Scalar::from("On (")
        .concat(&b)
        .concat(&Scalar::from(" strength)")))
}

/// Olympus::FocusInfo SensorTemperature PrintConv, for models that store
/// degrees.
fn sensor_temperature(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = subst_val(env, b" 0 0$", false, b"")?;
    concat(env, &[(&v, "$val"), (&Scalar::from(" C"), "")])
}

/// Composite ZoomedPreviewImage RawConv: the image from ZoomedPreviewStart
/// and ZoomedPreviewLength.
fn zoomed_preview_image(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    grps_from_val0(env)?; // set groups from input tag
    let val = array_var(&mut env.vars, "val").expect("a RawConv site has @val");
    let (start, len) = (arg(val, 0), arg(val, 1));
    reader_call(
        env,
        "Image::ExifTool::Exif::ExtractImage",
        &[start, len, Scalar::from("ZoomedPreviewImage")],
    )
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val=~/\./ or $val.=".0"; $val"#,
        port: digital_zoom,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val =~ s/\s+$//; $val",
        port: trim_space,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~s/ .*//; $val / 256",
        port: balance,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val=~s/\s+$//;$val",
        port: trim_space,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val=sprintf("%x",$val);$val=~s/(.{3})$/\.$1/;$val"#,
        port: firmware_version,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @a=split(" ",$val); sprintf("%x %.2x %.2x",@a[0,2,3])"#,
        port: lens_type,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @a=split(" ",$val); sprintf("%x %.2x",@a[0,2])"#,
        port: extender,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val =~ s/\S* //; $val",
        port: af_point_selected_value,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return 'n/a' if $val =~ /undef/;
            sprintf("(%d%%,%d%%) (%d%%,%d%%)", map {$_ * 100} split(" ",$val));
        "#,
        port: af_point_selected,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my ($a,$b,$c)=split ' ',$val;
            if ($self->{Model} =~ /^E-1\b/) {
                $a-=$b; $c-=$b;
                return "CS$a (min CS0, max CS$c)";
            } else {
                return "$a (min $b, max $c)";
            }
        "#,
        port: custom_saturation,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"my @v=split " ",$val; "$v[0] (min $v[1], max $v[2])""#,
        port: value_min_max,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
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
        "#,
        port: drive_mode,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my ($a,$b) = split ' ',$val;
            return 'Off' unless $a;
            my %a = (
                1 => 'Left to Right',
                2 => 'Right to Left',
                3 => 'Bottom to Top',
                4 => 'Top to Bottom',
            );
            return(($a{$a} || "Unknown ($a)") . ', Shot ' . $b);
        "#,
        port: panorama_mode,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @a=split(" ",$val); $_ /= 10 foreach @a; "@a""#,
        port: manometer_reading_value,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val=~s/(\S+) (\S+)/$1 m, $2 ft/; $val",
        port: manometer_reading,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=~s/ 1$// ? -$val/10 : "n/a""#,
        port: roll_angle,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val =~ s/ 1$// ? $val / 10 : "n/a""#,
        port: pitch_angle,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my ($a,$b) = split ' ',$val;
            return 0 if $a == 0xffffffff;
            return $a / 1000;
        "#,
        port: focus_distance,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my ($a,$b) = split ' ',$val;
            return 'Off' unless $a;
            $b = ($b == 1) ? 'Full' : "1/$b";
            return "On ($b strength)";
        "#,
        port: manual_flash,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val=~s/ 0 0$//; "$val C""#,
        port: sensor_temperature,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            @grps = $self->GetGroup($$val{0});  # set groups from input tag
            Image::ExifTool::Exif::ExtractImage($self,$val[0],$val[1],"ZoomedPreviewImage");
        "#,
        port: zoomed_preview_image,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Olympus.pm", 685),
        port: special_mode,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Olympus.pm", 709),
        port: quality,
    },
    // Olympus::CameraSettings FlashIntensity and ManualFlashStrength
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Olympus.pm", 2032),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Olympus.pm", 2043),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Olympus.pm", 2659),
        port: stacked_image_other,
    },
];
