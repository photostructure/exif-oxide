//! Hand-ported table code from JVC.pm's tables.

use crate::expr::port::subst_literal;
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};

use super::exif::get;

/// JVC::Main CPUVersions ValueConv: remove trailing nulls/spaces and split at
/// remaining nulls/spaces.
fn cpu_versions(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$_", br"(\s*\0)+$", "", false, b"")?;
    subst_literal(env, &mut val, "$_", br"(\s*\0)+", "", true, b", ")?;
    Ok(val)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[HandPort {
    site: EvalSite::ValueConv,
    text: r"$_=$val; s/(\s*\0)+$//; s/(\s*\0)+/, /g; $_",
    port: cpu_versions,
}];
