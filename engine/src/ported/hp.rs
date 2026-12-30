//! Hand-ported table code from HP.pm's tables.

use crate::expr::port::subst_literal;
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};

use super::exif::{get, put};

/// HP::Type4 and HP::Type6 SerialNumber RawConv: undef without the prefix.
fn serial_number(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    let n = subst_literal(env, &mut val, "$val", b"^SERIAL NUMBER:", "", false, b"")?;
    if n == 0 {
        return Ok(Scalar::Undef);
    }
    put(env, "val", val.clone());
    Ok(val)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[HandPort {
    site: EvalSite::FoundTagRawConv,
    text: "$val =~ s/^SERIAL NUMBER:// ? $val : undef",
    port: serial_number,
}];
