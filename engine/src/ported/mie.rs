//! Hand-ported table code from MIE.pm's tables, and of the tags that it adds
//! for unknown elements.

use crate::expr::port::{arg, tr_one};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};

use super::exif::get;

/// The PrintConv of image sizes and resolutions, such as `100x80`.
fn with_x(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b' ', b'x')?;
    Ok(val)
}

/// ExifTool.pm `LimitLongValues($str, $self)`: a value, cut to the
/// LimitLongValues option.
fn limit_long_values(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let str_ = arg(args, 0);
    let lim = env.reader.option("LimitLongValues");
    let five = Scalar::Int(5);
    if perl::length(&str_).num_gt(&lim) && !lim.num_lt(&five) {
        let start = perl::substr(&str_, &Scalar::Int(0), Some(&lim.sub(&five)));
        return Ok(start.concat(&Scalar::from("[...]")));
    }
    Ok(str_)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[HandPort {
    site: EvalSite::PrintConv,
    text: "$val=~tr/ /x/;$val",
    port: with_x,
}];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Named("Image::ExifTool::LimitLongValues"),
    port: limit_long_values,
}];
