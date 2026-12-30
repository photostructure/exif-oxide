//! Ports of subs from `lib/Image/ExifTool/Minolta.pm`.

use crate::expr::port::{arg, numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{hget, package_var};

/// Minolta.pm `ConvertWhiteBalance`: the white balance's name, with the A2's
/// shift from it.
fn convert_white_balance(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    string_use(env, &val, "$val", "hash element")?;
    let white_balance = package_var("my %Image::ExifTool::Minolta::minoltaWhiteBalance")?;
    let print_conv = hget(&white_balance, &val.to_bytes());
    if print_conv.is_defined() {
        return Ok(print_conv);
    }
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    if !val.bit_and(&Scalar::Int(0xffff0000)).is_true() {
        // sprintf("Unknown ($val)")
        string_use(env, &val, "$val", "concatenation (.) or string")?;
        return Ok(Scalar::Str(
            [b"Unknown (", &val.to_bytes()[..], b")"].concat(),
        ));
    }
    // the A2 values can be shifted by +- 3 settings, where
    // each setting adds or subtracts 0x0010000 (ref 2)
    let type_ = val
        .bit_and(&Scalar::Int(0xff000000))
        .add(&Scalar::Int(0x800000));
    let name = hget(&white_balance, &type_.to_bytes());
    Ok(if name.is_true() {
        let shift = val.sub(&type_).div(&Scalar::Int(0x10000))?;
        name.concat(&Scalar::Str(perl::sprintf(b"%+.8g", &[shift])?))
    } else {
        Scalar::Str(perl::sprintf(b"Unknown (0x%x)", &[val])?)
    })
}

/// The Minolta.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[Helper {
    name: "Image::ExifTool::Minolta::ConvertWhiteBalance",
    port: convert_white_balance,
    takes_reader: false,
    one_value: true,
}];
