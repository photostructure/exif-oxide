//! Hand-ported table code from Ricoh.pm's tables, in source order.

use crate::expr::port::{arg, group, numeric_use, string_use, substitute};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, Match, PerlError, Scalar};

use super::exif::{elem, get, put, subst_val};
use super::olympus::split_val;

/// Ricoh::Main SerialNumber PrintConv: `$val=~s/^(.*)(.{8})$/($1)$2/; $val`.
fn serial_number(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let mut marked = |s: &[u8], m: &Match| {
        let (model, number) = (group(s, m, 1), group(s, m, 2));
        Ok([b"(", &model.to_bytes()[..], b")", &number.to_bytes()].concat())
    };
    let (text, n) = substitute(b"^(.*)(.{8})$", "", false, &val.to_bytes(), &mut marked)?;
    if n > 0 {
        put(env, "val", Scalar::Str(text));
    }
    Ok(get(env, "val"))
}

/// Ricoh::Main Contrast `OTHER => sub { shift }`: pass other values straight
/// through.
fn other_shift(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    Ok(arg(args, 0))
}

/// Ricoh::Type2 RicohMake ValueConv: `$val =~ s/ *$//; $val`.
fn trim_spaces(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, b" *$", false, b"")
}

/// Ricoh::ImageInfo RicohDate ValueConv: the hexadecimal digits of 7 bytes.
fn ricoh_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?;
    if v.len() != 7 {
        return Err(PerlError::Unsupported(format!(
            "{} values for RicohDate's format of 7 (Perl warns)",
            v.len()
        )));
    }
    for x in &v {
        numeric_use(env, x, "", "sprintf")?;
    }
    let format = b"%.2x%.2x:%.2x:%.2x %.2x:%.2x:%.2x";
    Ok(Scalar::Str(perl::sprintf(format, &v)?))
}

/// Composite LensID ValueConv: `$val=~s/\s*:.*//; $val`.
fn lens_id(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"\s*:.*", false, b"")
}

/// Composite RicohPitch ValueConv: the accelerometer's second value.
fn pitch(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    Ok(elem(&split_val(env)?, 1))
}

/// Composite RicohRoll ValueConv: the accelerometer's first value, as an
/// angle up to 180.
fn roll(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let roll = elem(&split_val(env)?, 0);
    numeric_use(env, &roll, "$v[0]", "numeric le (<=)")?;
    if roll.num_cmp(&Scalar::Int(180)).is_some_and(|o| o.is_le()) {
        Ok(roll)
    } else {
        Ok(roll.sub(&Scalar::Int(360)))
    }
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~s/^(.*)(.{8})$/($1)$2/; $val",
        port: serial_number,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ s/ *$//; $val",
        port: trim_spaces,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            sprintf("%.2x%.2x:%.2x:%.2x %.2x:%.2x:%.2x",
                    split(' ', $val));
        "#,
        port: ricoh_date,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/\s*:.*//; $val",
        port: lens_id,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @v = split(" ",$val); $v[1]"#,
        port: pitch,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @v = split(" ",$val); $v[0] <= 180 ? $v[0] : $v[0] - 360"#,
        port: roll,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Anon("Image/ExifTool/Ricoh.pm", 294),
    port: other_shift,
}];
