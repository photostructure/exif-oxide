//! Hand-ported table code from GoPro.pm's GPMF table, in source order.

use crate::exif::print_exposure_time;
use crate::expr::port::{numeric_use, string_use};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};

use super::exif::{get, subst_val};

/// The values of `$val`, from `split ' ', $val`.
fn values(env: &mut EvalEnv) -> Result<Vec<Scalar>, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    Ok(perl::split_awk(&val, 0))
}

/// SHUT PrintConv: each time as PrintExposureTime writes it.
fn exposure_times(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut a = values(env)?;
    for time in &mut a {
        *time = print_exposure_time(env, std::slice::from_ref(time))?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// MUID PrintConv: the numbers of the ID in hexadecimal.
fn media_unique_id(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut a = values(env)?;
    for n in &mut a {
        numeric_use(env, n, "$_", "sprintf")?;
        *n = Scalar::Str(perl::sprintf(b"%.8x", std::slice::from_ref(n))?);
    }
    Ok(perl::join(&Scalar::from(""), &a))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            my @a = split ' ', $val;
            $_ = Image::ExifTool::Exif::PrintExposureTime($_) foreach @a;
            return join ' ', @a;
        ",
        port: exposure_times,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~s( )(/);$val",
        port: |env| subst_val(env, b" ", false, b"/"),
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~s/ /x/;$val",
        port: |env| subst_val(env, b" ", false, b"x"),
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            my @a = split ' ', $val;
            $_ = sprintf('%.8x',$_) foreach @a;
            return join('', @a);
        ",
        port: media_unique_id,
    },
];
