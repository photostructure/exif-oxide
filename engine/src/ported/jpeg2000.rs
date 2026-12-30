//! Hand-ported table code from Jpeg2000.pm's tables, in source order.

use crate::expr::port::{numeric_use, reader_call, substitute};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{pack, PerlError, Scalar};
use crate::regex;

use super::exif::get;

/// Jpeg2000::Main bfdb ValueConv: the MIME type and file name after the
/// "toggles" byte.
fn binary_data_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let Some(text) = val.get(1..) else {
        return Err(PerlError::Unsupported(
            "empty BinaryDataType (Perl warns)".into(),
        ));
    };
    let (text, _) = substitute(br"\0+$", "", false, text, &mut |_, _| Ok(Vec::new()))?;
    let (text, _) = substitute(br"\0", "", false, &text, &mut |_, _| Ok(b", ".into()))?;
    Ok(Scalar::Str(text))
}

/// Jpeg2000::Main jxlc and jxlp RawConv: only the codestream's image size is
/// read, as tags of its own.
fn jxl_codestream(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = Scalar::new_scalar_ref(get(env, "val"));
    reader_call(
        env,
        "Image::ExifTool::Jpeg2000::ProcessJXLCodestream",
        &[val],
    )?;
    Ok(Scalar::Undef)
}

/// Jpeg2000::ImageHeader BitsPerComponent PrintConv.
fn bits_per_component(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "numeric eq (==)")?;
    let val = val.to_iv();
    if val == 0xff {
        return Ok(Scalar::from("Variable"));
    }
    let sign = if val & 0x80 != 0 {
        "Signed"
    } else {
        "Unsigned"
    };
    Ok(Scalar::from(
        &format!("{} Bits, {sign}", (val & 0x7f) + 1)[..],
    ))
}

/// Jpeg2000::JUMD type PrintConv: a UUID whose first four bytes are shown as
/// text where they are letters and digits.
fn jumd_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let text = val.to_bytes().into_owned();
    let Some(m) = regex::find_at(br"^(\w{8})(\w{4})(\w{4})(\w{16})$", "", &text, 0)? else {
        return Ok(val);
    };
    let mut a: Vec<Vec<u8>> = (1..=4)
        .map(|n| regex::group(&text, &m, n).expect("group").to_vec())
        .collect();
    let ascii = pack(b"H*", &[Scalar::Str(a[0].clone())])?;
    if regex::is_match_at(b"^[a-zA-Z0-9]{4}$", "", &ascii)? {
        a[0] = [b"(", &ascii[..], b")"].concat();
    }
    Ok(Scalar::Str(a.join(&b'-')))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$_=substr($val,1); s/\0+$//; s/\0/, /; $_",
        port: binary_data_type,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"Image::ExifTool::Jpeg2000::ProcessJXLCodestream($self,\$val); undef",
        port: jxl_codestream,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            $val == 0xff and return 'Variable';
            my $sign = ($val & 0x80) ? 'Signed' : 'Unsigned';
            return (($val & 0x7f) + 1) . " Bits, $sign";
        "#,
        port: bits_per_component,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @a = $val =~ /^(\w{8})(\w{4})(\w{4})(\w{16})$/;
            return $val unless @a;
            my $ascii = pack 'H*', $a[0];
            $a[0] = "($ascii)" if $ascii =~ /^[a-zA-Z0-9]{4}$/;
            return join '-', @a;
        "#,
        port: jumd_type,
    },
];
