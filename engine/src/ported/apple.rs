//! Hand-ported table code from Apple.pm's tables, in source order.

use std::cmp::Ordering;

use crate::expr::port::{arg, numeric_use, reader_call};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{perl_warn, EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};

use super::exif::elem;
use super::olympus::split_val;

/// Apple::Main FocusDistanceRange PrintConv: the nearer distance first.
fn focus_distance_range(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut a = split_val(env)?;
    for i in 0..2 {
        numeric_use(env, &elem(&a, i), "", "numeric le (<=)")?;
    }
    let order = elem(&a, 0).num_cmp(&elem(&a, 1));
    if !matches!(order, Some(Ordering::Less | Ordering::Equal)) {
        a.reverse();
    }
    for i in 0..2 {
        match a.get(i) {
            Some(distance) => numeric_use(env, distance, "", "sprintf")?,
            None => perl_warn(env, "Missing argument in sprintf")?,
        }
    }
    if a.len() > 2 {
        perl_warn(env, "Redundant argument in sprintf")?;
    }
    Ok(Scalar::Str(perl::sprintf(b"%.2f - %.2f m", &a)?))
}

/// Apple::Main AFPerformance PrintConv: the second number holds two.
fn af_performance(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let a = split_val(env)?;
    let (first, second) = (elem(&a, 0), elem(&a, 1));
    numeric_use(env, &second, "$a[1]", "right bitshift (>>)")?;
    numeric_use(env, &second, "$a[1]", "bitwise and (&)")?;
    numeric_use(env, &first, "", "sprintf")?;
    Ok(Scalar::Str(perl::sprintf(
        b"%d %d %d",
        &[
            first,
            second.shift_right(&Scalar::Int(28)),
            second.bit_and(&Scalar::Int(0x0fff_ffff)),
        ],
    )?))
}

/// `ConvertPLIST`, which reads with the ExifTool object.
fn convert_plist(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    reader_call(env, "Image::ExifTool::Apple::ConvertPLIST", &[arg(args, 0)])
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            my @a = split ' ', $val;
            sprintf('%.2f - %.2f m', $a[0] <= $a[1] ? @a : reverse @a);
        ",
        port: focus_distance_range,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"my @a=split " ",$val; sprintf("%d %d %d",$a[0],$a[1]>>28,$a[1]&0xfffffff)"#,
        port: af_performance,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Named("Image::ExifTool::Apple::ConvertPLIST"),
    port: convert_plist,
}];
