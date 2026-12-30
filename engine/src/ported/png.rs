//! Hand-ported table code from PNG.pm's tables, in source order.

use crate::exiftool::require_module;
use crate::expr::port::{reader_call, string_use};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{join, unpack, unpack_scalar, PerlError, Scalar};
use crate::png::{color_type, convert_png_date, set_color_type};
use crate::xmp::convert_xmp_date;

use super::exif::{elem, get};

/// PNG::Main gAMA ValueConv: the inverse of the stored gamma.
fn gamma(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "unpack")?;
    let a = unpack_scalar(b"N", &val.to_bytes())?;
    if !a.is_true() {
        return Ok(val);
    }
    let gamma = Scalar::Float(1e9).div(&a)?.add(&Scalar::Float(0.5));
    gamma.int().div(&Scalar::Float(1e4))
}

/// PNG::Main oFFs ValueConv: the offsets and their unit.
fn image_offset(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "unpack")?;
    let a = unpack(b"NNC", &val.to_bytes())?;
    let (x, y) = (elem(&a, 0), elem(&a, 1));
    for v in [&x, &y] {
        string_use(env, v, "", "concatenation (.) or string")?;
    }
    let unit: &[u8] = if elem(&a, 2).is_true() {
        b"microns"
    } else {
        b"pixels"
    };
    let text = [&x.to_bytes()[..], b", ", &y.to_bytes(), b" (", unit, b")"].concat();
    Ok(Scalar::Str(text))
}

/// PNG::Main sPLT PrintConv: `split("\0",$$val,1)`, which in GetValue's
/// scalar context is the number of fields, not the palette name.
fn palette_fields(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let Scalar::ScalarRef(data) = get(env, "val") else {
        return Err(PerlError::Unsupported("sPLT value isn't binary".into()));
    };
    let empty = data.borrow().to_bytes().is_empty();
    Ok(Scalar::Int(i64::from(!empty)))
}

/// PNG::Main tRNS ValueConv: the bytes or 16-bit words of a short value.
fn transparency(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let data = val.to_bytes().into_owned();
    if data.len() > 6 {
        return Ok(Scalar::new_scalar_ref(val));
    }
    let palette = color_type()?.num_eq(&Scalar::Int(3));
    let template: &[u8] = if palette { b"C*" } else { b"n*" };
    Ok(join(&Scalar::from(" "), &unpack(template, &data)?))
}

/// PNG::ImageHeader ColorType RawConv: remember it for tRNS.
fn remember_color_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    set_color_type(val.clone());
    Ok(val)
}

/// PNG::TextualData create-date and modify-date ValueConv.
fn xmp_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    require_module("Image::ExifTool::XMP")?;
    let val = get(env, "val");
    Ok(convert_xmp_date(&val, false)?.0)
}

/// PNG::AnimationControl AnimationFrames RawConv: an animated PNG has a file
/// type of its own.
fn animation_frames(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let args = [Scalar::from("APNG"), Scalar::Undef, Scalar::from("PNG")];
    reader_call(env, "Image::ExifTool::OverrideFileType", &args)?;
    Ok(get(env, "val"))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my $a=unpack("N",$val);$a ? int(1e9/$a+0.5)/1e4 : $val"#,
        port: gamma,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @a = unpack("NNC",$val);
            $a[2] = ($a[2] ? "microns" : "pixels");
            return "$a[0], $a[1] ($a[2])";
        "#,
        port: image_offset,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"split("\0",$$val,1)"#,
        port: palette_fields,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return \$val if length($val) > 6;
            join(" ",unpack($Image::ExifTool::PNG::colorType == 3 ? "C*" : "n*", $val));
        "#,
        port: transparency,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "$Image::ExifTool::PNG::colorType = $val",
        port: remember_color_type,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "require Image::ExifTool::XMP; Image::ExifTool::XMP::ConvertXMPDate($val)",
        port: xmp_date,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$self->OverrideFileType("APNG", undef, "PNG"); $val"#,
        port: animation_frames,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Named("Image::ExifTool::PNG::ConvertPNGDate"),
    port: convert_png_date,
}];
