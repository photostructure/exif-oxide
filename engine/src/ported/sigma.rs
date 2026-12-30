//! Hand-ported table code from Sigma.pm's tables.

use crate::expr::port::{group, string_use, subst_literal, substitute};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};

use super::exif::{get, put, subst_val};

/// `$val =~ s/<prefix>:\s*//, $val`: a value Sigma Photo Pro wrote, without
/// its prefix.
fn without_prefix(env: &mut EvalEnv, pattern: &[u8]) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", pattern, "", false, b"")?;
    put(env, "val", val.clone());
    Ok(val)
}

macro_rules! prefix {
    ($prefix:literal) => {
        HandPort {
            site: EvalSite::ValueConv,
            text: concat!("$val =~ s/", $prefix, r":\s*//, $val"),
            port: |env| without_prefix(env, concat!($prefix, r":\s*").as_bytes()),
        }
    };
}

/// Sigma::Main AutoBracket PrintConv: `$val =~ s/(\d)of(\d)/$1 of $2/; $val`.
fn auto_bracket(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let mut spaced = |s: &[u8], m: &crate::perl::Match| {
        let (shot, shots) = (group(s, m, 1), group(s, m, 2));
        Ok([&shot.to_bytes()[..], b" of ", &shots.to_bytes()].concat())
    };
    let (text, n) = substitute(br"(\d)of(\d)", "", false, &val.to_bytes(), &mut spaced)?;
    if n > 0 {
        put(env, "val", Scalar::Str(text));
    }
    Ok(get(env, "val"))
}

/// Sigma::Main LensFocalRange and LensMaxApertureRange PrintConv:
/// `$val=~s/ / to /; $val`.
fn range(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, b" ", false, b" to ")
}

/// Sigma::Main ExposureCompensation PrintConv:
/// `$val and $val =~ s/^(\d)/\+$1/; $val`.
fn exposure_compensation(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if val.is_true() {
        let text = val.to_bytes();
        if text[0].is_ascii_digit() {
            put(env, "val", Scalar::Str([b"+", &text[..]].concat()));
        }
    }
    Ok(get(env, "val"))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    prefix!("Expo"),
    prefix!("Cont"),
    prefix!("Shad"),
    prefix!("High"),
    prefix!("Satu"),
    prefix!("Shar"),
    prefix!("Fill"),
    prefix!("CC"),
    prefix!("Qual"),
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val =~ s/(\d)of(\d)/$1 of $2/; $val",
        port: auto_bracket,
    },
    prefix!("Chro"),
    prefix!("Luma"),
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~s/ / to /; $val",
        port: range,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val and $val =~ s/^(\d)/\+$1/; $val",
        port: exposure_compensation,
    },
];
