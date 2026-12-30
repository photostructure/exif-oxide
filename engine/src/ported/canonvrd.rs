//! Hand-ported table code from CanonVRD.pm's tables, in source order.

use crate::canonvrd::compared;
use crate::expr::port::{group, numeric_use, string_use, subst_literal, substitute};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};

use super::exif::{get, put};

/// CanonVRD::IHL RawCodecVersion ValueConv: truncate string at null.
fn raw_codec_version(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", br"\0.*", "s", false, b"")?;
    put(env, "val", val.clone());
    Ok(val)
}

/// CanonVRD::Ver1 VRDVersion PrintConv: 351 as "3.5.1".
fn vrd_version(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let pattern = br"^(\d)(\d*)(\d)$";
    let (text, count) = substitute(pattern, "", false, &val.to_bytes(), &mut |s, m| {
        let part = |n| group(s, m, n).to_bytes().into_owned();
        Ok([part(1), part(2), part(3)].join(&b'.'))
    })?;
    if count > 0 {
        val = Scalar::Str(text);
        put(env, "val", val.clone());
    }
    Ok(val)
}

/// CanonVRD::DR4 0x20125 PrintConv: remove first integer (14: what is this
/// for?)
fn wb_adj_levels(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", br"^\d+ ", "", false, b"")?;
    put(env, "val", val.clone());
    Ok(val)
}

/// `$val <= 0`
fn not_positive(env: &mut EvalEnv, val: &Scalar) -> Result<bool, PerlError> {
    numeric_use(env, val, "$val", "numeric le (<=)")?;
    Ok(val.num_cmp(&Scalar::Int(0)).is_some_and(|o| o.is_le()))
}

/// The rest of the GammaInfo point ValueConvs: `$val = log($val / 4.6875) /
/// log(2) + SHIFT`, and 0 instead of a tiny number.
fn gamma_point(env: &mut EvalEnv, val: &Scalar, shift: f64) -> Result<Scalar, PerlError> {
    let log = perl::log(&val.div(&Scalar::Float(4.6875))?)?;
    let val = log
        .div(&perl::log(&Scalar::Int(2))?)?
        .add(&Scalar::Float(shift));
    put(env, "val", val.clone());
    let tiny = !val.abs().num_gt(&Scalar::Float(1e-10));
    Ok(if tiny { Scalar::Int(0) } else { val })
}

/// CanonVRD::GammaInfo GammaBlackPoint ValueConv.
fn gamma_black_point(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if not_positive(env, &val)? {
        return Ok(Scalar::Int(0));
    }
    gamma_point(env, &val, 1.0)
}

/// CanonVRD::GammaInfo GammaWhitePoint ValueConv.
fn gamma_white_point(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if not_positive(env, &val)? {
        return Ok(compared(val));
    }
    gamma_point(env, &val, -11.77109325169954)
}

/// CanonVRD::GammaInfo GammaMidPoint ValueConv.
fn gamma_mid_point(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if not_positive(env, &val)? {
        return Ok(compared(val));
    }
    gamma_point(env, &val, -8.0)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val =~ s/\0.*//s; $val",
        port: raw_codec_version,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val =~ s/^(\d)(\d*)(\d)$/$1.$2.$3/; $val",
        port: vrd_version,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val =~ s/^\d+ //; $val",
        port: wb_adj_levels,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "
            return 0 if $val <= 0;
            $val = log($val / 4.6875) / log(2) + 1;
            return abs($val) > 1e-10 ? $val : 0;
        ",
        port: gamma_black_point,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "
            return $val if $val <= 0;
            $val = log($val / 4.6875) / log(2) - 11.77109325169954;
            return abs($val) > 1e-10 ? $val : 0;
        ",
        port: gamma_white_point,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "
            return $val if $val <= 0;
            $val = log($val / 4.6875) / log(2) - 8;
            return abs($val) > 1e-10 ? $val : 0;
        ",
        port: gamma_mid_point,
    },
];
