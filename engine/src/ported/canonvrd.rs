//! Hand-ported table code from CanonVRD.pm's tables, in source order.

use crate::expr::port::{group, string_use, subst_literal, substitute};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};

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
];
