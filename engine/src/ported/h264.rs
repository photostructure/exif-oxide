//! Hand-ported table code from H264.pm's tables, in source order.

use crate::expr::port::{arg, numeric_use, warn_uninit};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{sprintf, PerlError, Scalar};
use crate::reader::{hget, package_var};

use super::exif::get;

/// MDPM TimeCode ValueConv: hours, minutes, seconds and frames.
fn time_code(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let &[frame, s, m, h] = &val.to_bytes()[..] else {
        // (Perl warns that arguments are missing)
        return Err(PerlError::Unsupported("H.264 TimeCode cut short".into()));
    };
    let text = format!("{h:02x}:{m:02x}:{s:02x}:{frame:02x}");
    Ok(Scalar::Str(text.into_bytes()))
}

/// MDPM DateTimeOriginal ValueConv: a byte of time zone information, then the
/// digits of the date and time.
fn date_time_original(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let &[tz, century, year, month, day, h, m, s] = &val.to_bytes()[..] else {
        // (Perl formats the arguments that follow in place of the date)
        return Err(PerlError::Unsupported(
            "H.264 DateTimeOriginal cut short".into(),
        ));
    };
    Ok(Scalar::Str(
        format!(
            "{century:02x}{year:02x}:{month:02x}:{day:02x} {h:02x}:{m:02x}:{s:02x}{}{:02}:{}{}",
            if tz & 0x20 != 0 { '-' } else { '+' },
            (tz >> 1) & 0x0f,
            if tz & 0x01 != 0 { "30" } else { "00" },
            if tz & 0x40 != 0 { " DST" } else { "" },
        )
        .into_bytes(),
    ))
}

/// Camera1 ApertureSetting `OTHER`.
fn aperture_setting_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    numeric_use(env, &val, "$_[0]", "bitwise and (&)")?;
    let stops = val.bit_and(&Scalar::Int(0x3f)).div(&Scalar::Int(8))?;
    let aperture = Scalar::Int(2).pow(&stops);
    Ok(Scalar::Str(sprintf(b"%.1f", &[aperture])?))
}

/// Camera1 Focus PrintConv.
fn focus(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if !val.is_defined() {
        warn_uninit(env, "$val", "bitwise and (&)")?;
    }
    let bit = |mask| val.bit_and(&Scalar::Int(mask));
    let scale = if bit(0x01).is_true() { 40 } else { 400 };
    let foc = bit(0x7e).div(&Scalar::Int(scale))?;
    let mode = if bit(0x80).is_true() {
        "Manual"
    } else {
        "Auto"
    };
    Ok(Scalar::Str(
        [mode.as_bytes(), b" (", &foc.to_bytes(), b")"].concat(),
    ))
}

/// MakeModel Make RawConv: also the maker's name, for the Conditions of the
/// tags that follow.
fn make(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let conv_make = package_var("%Image::ExifTool::H264::convMake")?;
    let mut name = hget(&conv_make, &val.to_bytes());
    if !name.is_true() {
        name = Scalar::from("Unknown");
    }
    env.reader.set_member(b"Make", name);
    Ok(val)
}

/// Camera2 ImageStabilization `OTHER`.
fn image_stabilization_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let on = val.bit_and(&Scalar::Int(0x10)).is_true();
    let on = Scalar::from(if on { "On" } else { "Off" });
    Ok(Scalar::Str(sprintf(b"%s (0x%.2x)", &[on, val])?))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"sprintf("%.2x:%.2x:%.2x:%.2x",reverse unpack("C*",$val))"#,
        port: time_code,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my ($tz, @a) = unpack('C*',$val);
            return sprintf('%.2x%.2x:%.2x:%.2x %.2x:%.2x:%.2x%s%.2d:%s%s', @a,
                           $tz & 0x20 ? '-' : '+', ($tz >> 1) & 0x0f,
                           $tz & 0x01 ? '30' : '00',
                           $tz & 0x40 ? ' DST' : '');
        "#,
        port: date_time_original,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my $foc = ($val & 0x7e) / (($val & 0x01) ? 40 : 400);
            return(($val & 0x80 ? 'Manual' : 'Auto') . " ($foc)");
        "#,
        port: focus,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{Make} = ($Image::ExifTool::H264::convMake{$val} || "Unknown"); $val"#,
        port: make,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/H264.pm", 437),
        port: aperture_setting_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/H264.pm", 497),
        port: image_stabilization_other,
    },
];
