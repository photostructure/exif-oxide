//! Hand-ported table code from JPEG.pm's tables.

use crate::expr::port::numeric_use;
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};

use super::exif::get;

/// JPS HdrLength RawConv.
fn hdr_length(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    env.reader.set_member(b"HdrLength", val);
    Ok(Scalar::Undef)
}

/// JPS JPSSeparation RawConv: the high byte, for a stereo image only.
fn jps_separation(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let media_type = val.bit_and(&Scalar::Int(0xff));
    env.reader.set_member(b"MediaType", media_type.clone());
    if !media_type.num_eq(&Scalar::Int(1)) {
        return Ok(Scalar::Undef);
    }
    Ok(val
        .shift_right(&Scalar::Int(24))
        .bit_and(&Scalar::Int(0xff)))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "
            $$self{MediaType} = $val & 0xff;
            return undef unless $$self{MediaType} == 1;
            return(($val >> 24) & 0xff);
        ",
        port: jps_separation,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "$$self{HdrLength} = $val; undef",
        port: hdr_length,
    },
];
