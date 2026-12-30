//! Hand-ported table code from BMP.pm's tables, in source order.

use crate::exiftool::do_unpack_std;
use crate::expr::binding::scalar_var;
use crate::expr::port::{arg, group, numeric_use, substitute};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, sprintf, PerlError, Scalar};

use super::exif::get;
use super::olympus::split_val;

/// `%fixed2_30` ValueConv: fixed-point 2.30 numbers.
fn fixed2_30_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut a = split_val(env)?;
    for v in &mut a {
        numeric_use(env, v, "$_", "division (/)")?;
        *v = v.div(&Scalar::Int(0x40000000))?;
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// `%fixed2_30` PrintConv.
fn fixed2_30_print(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut a = split_val(env)?;
    for v in &mut a {
        numeric_use(env, v, "$_", "sprintf")?;
        *v = Scalar::Str(sprintf(b"%.6f", std::slice::from_ref(v))?);
    }
    Ok(perl::join(&Scalar::from(" "), &a))
}

/// BMP::Main Compression `OTHER`: a video codec's ID with its non-ASCII
/// characters in hexadecimal.
fn compression_other(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let (text, n) = substitute(
        br"([\0-\x1f\x7f-\xff])",
        "",
        true,
        &val.to_bytes(),
        &mut |s, m| Ok(format!("\\x{:02x}", group(s, m, 1).to_bytes()[0]).into_bytes()),
    )?;
    Ok(if n > 0 { Scalar::Str(text) } else { val })
}

/// BMP::Main NumImportantColors Hook: the rest is invalid for AVI BMP's.
fn skip_rest_of_avi_bmp(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let version = env.reader.member(b"BMPVersion").unwrap_or_default();
    if version.num_eq(&Scalar::Int(68)) {
        let size = get(env, "size");
        let var_size = scalar_var(&mut env.vars, "varSize").expect("Hook declares $varSize");
        *var_size = var_size.add(&size);
    }
    Ok(Scalar::Undef)
}

/// BMP::Main ColorSpace RawConv: a number, or 4 characters stored in reverse.
fn color_space(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let bytes = val.to_bytes().into_owned();
    let color_space = if bytes.contains(&0) {
        do_unpack_std(env, b'L', &Scalar::new_scalar_ref(val), &Scalar::Int(0))?
    } else if bytes.len() < 4 {
        return Err(PerlError::Unsupported(
            "BMP ColorSpace cut short (Perl warns)".into(),
        ));
    } else {
        Scalar::Str(bytes.into_iter().rev().collect())
    };
    env.reader.set_member(b"BMPColorSpace", color_space.clone());
    Ok(color_space)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
        my @a = split ' ', $val;
        $_ /= 0x40000000 foreach @a;
        "@a";
    "#,
        port: fixed2_30_value,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
        my @a = split ' ', $val;
        $_ = sprintf('%.6f', $_) foreach @a;
        "@a";
    "#,
        port: fixed2_30_print,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: "$varSize += $size if $$self{BMPVersion} == 68",
        port: skip_rest_of_avi_bmp,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{BMPColorSpace} = $val =~ /\0/ ? Get32u(\$val, 0) : pack("N",unpack("V",$val))"#,
        port: color_space,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Anon("Image/ExifTool/BMP.pm", 91),
    port: compression_other,
}];
