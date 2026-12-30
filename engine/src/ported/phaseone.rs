//! Hand-ported table strings of PhaseOne.pm. (The ValueConv that
//! SensorCalibration_0x0414 and _0x041e share isn't ported: they are Unknown
//! tags, which the engine doesn't read.)

use crate::expr::port::{numeric_use, string_use};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{join, split_awk, sprintf, PerlError, Scalar};

use super::exif::get;

/// Each number in `$val` in this format, joined by spaces.
fn format_each(env: &mut EvalEnv, format: &[u8]) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let mut a = split_awk(&val, 0);
    for v in &mut a {
        numeric_use(env, v, "$_", "sprintf")?;
        *v = Scalar::Str(sprintf(format, std::slice::from_ref(v))?);
    }
    Ok(join(&Scalar::from(" "), &a))
}

/// ColorMatrix1 and ColorMatrix2 PrintConv.
fn color_matrix(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    format_each(env, b"%.3f")
}

/// LinearizationCoefficients1 and LinearizationCoefficients2 PrintConv.
fn linearization_coefficients(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    format_each(env, b"%.5g")
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @a = map { sprintf('%.3f', $_) } split ' ', $val;
            return "@a";
        "#,
        port: color_matrix,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"my @a=split " ",$val;join " ", map { sprintf("%.5g",$_) } @a"#,
        port: linearization_coefficients,
    },
];
