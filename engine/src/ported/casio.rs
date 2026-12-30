//! Hand-ported table code from Casio.pm's tables, in source order.

use crate::expr::port::{arg, group, numeric_use, string_use, subst_literal, tr_one};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::regex;

use super::exif::{elem, get, put};
use super::olympus::split_val;

/// The FirmwareDate conversions: `year:$2:$3 $4:$5` from the first five
/// groups of `pattern`, and the sixth if there is one, or undef.
fn firmware_date(
    env: &mut EvalEnv,
    pattern: &[u8],
) -> Result<Option<(Vec<u8>, Scalar)>, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$_", "pattern match (m//)")?;
    let val = val.to_bytes();
    let Some(m) = regex::find_at(pattern, "", &val, 0)? else {
        return Ok(None);
    };
    let g = |n| group(&val, &m, n).to_bytes().into_owned();
    let yr = group(&val, &m, 1).to_iv();
    let yr = yr + if yr < 70 { 2000 } else { 1900 };
    let date = [
        yr.to_string().as_bytes(),
        b":",
        &g(2),
        b":",
        &g(3),
        b" ",
        &g(4),
        b":",
        &g(5),
    ]
    .concat();
    let sec = match m.groups.len() {
        6 => group(&val, &m, 6),
        _ => Scalar::Undef,
    };
    Ok(Some((date, sec)))
}

/// The end of both FirmwareDate conversions, for other values:
/// `tr/\0/./;  s/\.+$//; return "Unknown ($_)";`
fn unknown_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$_", b'\0', b'.')?;
    subst_literal(env, &mut val, "$_", br"\.+$", "", false, b"")?;
    string_use(env, &val, "$_", "concatenation (.) or string")?;
    Ok(Scalar::Str(
        [b"Unknown (", &val.to_bytes()[..], b")"].concat(),
    ))
}

/// Casio::Main FirmwareDate PrintConv.
fn main_firmware_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let pattern = br"^(\d{2})(\d{2})\0\0(\d{2})(\d{2})\0\0(\d{2})(.{2})\0{2}$";
    let Some((mut date, sec)) = firmware_date(env, pattern)? else {
        return unknown_date(env);
    };
    let sec = sec.to_bytes();
    if regex::is_match_at(br"^\d{2}$", "", &sec)? {
        date.push(b':');
        date.extend_from_slice(&sec);
    }
    put(env, "val", Scalar::Str(date.clone()));
    Ok(Scalar::Str(date))
}

/// Casio::Type2 FirmwareDate PrintConv.
fn type2_firmware_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let pattern = br"^(\d{2})(\d{2})\0\0(\d{2})(\d{2})\0\0(\d{2})\0{4}$";
    match firmware_date(env, pattern)? {
        Some((date, _)) => Ok(Scalar::Str(date)),
        None => unknown_date(env),
    }
}

/// Casio::Type2 AFPointPosition PrintConv: two fractions, each a number and
/// its denominator.
fn af_point_position(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    let v = |i| elem(&v, i);
    numeric_use(env, &v(0), "$v[0]", "numeric eq (==)")?;
    if v(0).num_eq(&Scalar::Int(65535)) || !v(1).is_true() || !v(3).is_true() {
        return Ok(Scalar::from("n/a"));
    }
    for i in 0..4 {
        numeric_use(env, &v(i), "", "division (/)")?;
    }
    let position = [v(0).div(&v(1))?, v(2).div(&v(3))?];
    Ok(Scalar::Str(perl::sprintf(b"%.2g %.2g", &position)?))
}

/// Casio::Type2 DriveMode OTHER sub: the values of future models.
fn other_drive_mode(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, inv) = (arg(args, 0), arg(args, 1));
    if inv.is_true() {
        return Err(PerlError::Unsupported("DriveMode's inverse".into()));
    }
    string_use(env, &val, "$val", "concatenation (.) or string")?;
    Ok(Scalar::Str(
        [b"Continuous (", &val.to_bytes()[..], b" fps)"].concat(),
    ))
}

/// Casio::Type2 CaptureFrameRate ValueConv: a rate, or the ends of a range.
fn capture_frame_rate(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let v = split_val(env)?;
    if v.len() == 1 {
        numeric_use(env, &val, "$val", "division (/)")?;
        return val.div(&Scalar::Int(1000));
    }
    let (first, second) = (elem(&v, 0), elem(&v, 1));
    if second.is_true() {
        return Ok(Scalar::Str(
            [&second.to_bytes()[..], b"-", &first.to_bytes()].concat(),
        ));
    }
    numeric_use(env, &first, "$v[0]", "numeric gt (>)")?;
    if first.num_gt(&Scalar::Int(10000)) {
        first.div(&Scalar::Int(1000))
    } else {
        Ok(first)
    }
}

/// Casio::QVCI DateTimeOriginal ValueConv: a space between the date and the
/// time.
fn qvci_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b'.', b':')?;
    string_use(env, &val, "$val", "substitution (s///)")?;
    let text = val.to_bytes().into_owned();
    if let Some(m) = regex::find_at(br"(\d+:\d+:\d+):", "", &text, 0)? {
        val = Scalar::Str([&text[..m.end - 1], b" ", &text[m.end..]].concat());
    }
    put(env, "val", val.clone());
    Ok(val)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            $_ = $val;
            if (/^(\d{2})(\d{2})\0\0(\d{2})(\d{2})\0\0(\d{2})(.{2})\0{2}$/) {
                my $yr = $1 + ($1 < 70 ? 2000 : 1900);
                my $sec = $6;
                $val = "$yr:$2:$3 $4:$5";
                $val .= ":$sec" if $sec=~/^\d{2}$/;
                return $val;
            }
            tr/\0/./;  s/\.+$//;
            return "Unknown ($_)";
        "#,
        port: main_firmware_date,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            $_ = $val;
            if (/^(\d{2})(\d{2})\0\0(\d{2})(\d{2})\0\0(\d{2})\0{4}$/) {
                my $yr = $1 + ($1 < 70 ? 2000 : 1900);
                return "$yr:$2:$3 $4:$5";
            }
            tr/\0/./;  s/\.+$//;
            return "Unknown ($_)";
        "#,
        port: type2_firmware_date,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @v = split ' ', $val;
            return 'n/a' if $v[0] == 65535 or not $v[1] or not $v[3];
            sprintf "%.2g %.2g", $v[0]/$v[1], $v[2]/$v[3];
        "#,
        port: af_point_position,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @v=split(" ",$val);
            return $val / 1000 if @v == 1;
            return $v[1] ? "$v[1]-$v[0]" : ($v[0] > 10000 ? $v[0] / 1000 : $v[0]);
        "#,
        port: capture_frame_rate,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~tr/./:/; $val=~s/(\d+:\d+:\d+):/$1 /; $val",
        port: qvci_date,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Anon("Image/ExifTool/Casio.pm", 1737),
    port: other_drive_mode,
}];
