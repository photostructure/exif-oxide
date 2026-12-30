//! Hand-ported table code from Kodak.pm's tables, in source order.

use crate::expr::port::{arg, numeric_use, string_use, subst_literal, tr_one};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};

use super::exif::{get, put, subst_val};

/// Kodak::Type7 SerialNumber ValueConv: `$val=~s/\s+$//; $val`.
fn trim_space(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, br"\s+$", false, b"")
}

/// Kodak::Type9 DateTimeOriginal ValueConv: `$val=~s{/}{:}g; $val`.
fn slashes_to_colons(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, b"/", true, b":")
}

/// Kodak::Processing WB_RGBLevels ValueConv: a level from each multiplier.
fn processing_rgb_levels(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut a = perl::split_awk(&val, 0);
    for x in &mut a {
        if x.is_true() {
            numeric_use(env, x, "$_", "division (/)")?;
            *x = Scalar::Int(2048).div(x)?;
        }
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// Kodak::IFD KodakLook ValueConv: `$val=~tr/\0/\n/; $val`.
fn kodak_look(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b'\0', b'\n')?;
    put(env, "val", val.clone());
    Ok(val)
}

/// Kodak::TextualInfo Aperture, MaxAperture and MinAperture ValueConv:
/// `$val=~s/^f//i; $val`.
fn textual_aperture(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", b"^f", "i", false, b"")?;
    put(env, "val", val.clone());
    Ok(val)
}

/// Kodak::TextualInfo ExposureMode `OTHER => sub { shift }`: pass other
/// values straight through.
fn other_shift(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    Ok(arg(args, 0))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/\s+$//; $val",
        port: trim_space,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~s{/}{:}g; $val",
        port: slashes_to_colons,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            my @a = split ' ',$val;
            foreach (@a) {
                $_ = 2048 / $_ if $_;
            }
            return join ' ', @a;
        ",
        port: processing_rgb_levels,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~tr/\0/\n/; $val",
        port: kodak_look,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~s/^f//i; $val",
        port: textual_aperture,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Anon("Image/ExifTool/Kodak.pm", 2646),
    port: other_shift,
}];
