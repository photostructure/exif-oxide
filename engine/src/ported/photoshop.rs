//! Hand-ported table code from Photoshop.pm's tables, in source order.

use crate::exiftool::do_unpack_std;
use crate::expr::port::{group, reader_call};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};
use crate::photoshop::{convert_pascal_string, decode_text};
use crate::regex;

use super::exif::{get, put};

/// `%unicodeString` ValueConv, an anonymous sub: the length of a UTF-16 text
/// in characters, and the text.
fn unicode_string(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = args[0].to_bytes();
    let Some((len, text)) = val.split_first_chunk::<4>() else {
        return Ok(Scalar::from("<err>"));
    };
    let len = u32::from_be_bytes(*len) as usize * 2;
    let Some(text) = text.get(..len) else {
        return Ok(Scalar::from("<err>"));
    };
    let args = [
        Scalar::Str(text.to_vec()),
        Scalar::from("UTF16"),
        Scalar::from("MM"),
    ];
    reader_call(env, "Image::ExifTool::Decode", &args)
}

/// Photoshop::Main ClippingPathName ValueConv: a Pascal string, without the
/// bytes after it.
fn clipping_path_name(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val").to_bytes().into_owned();
    // (ord('') is 0)
    let len = usize::from(val.first().copied().unwrap_or(0));
    val.truncate(len + 1);
    put(env, "val", Scalar::Str(val.clone()));
    convert_pascal_string(env, &[Scalar::Str(val)])
}

/// Photoshop::Layers LayerNames ValueConv.
fn layer_name(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    decode_text(env, val)
}

/// Photoshop::Layers LayerUnicodeNames RawConv: UTF-16 text in the current
/// byte order, or '' where it is cut short.
fn layer_unicode_name(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let bytes = val.to_bytes().into_owned();
    if bytes.len() < 4 {
        return Ok(Scalar::from(""));
    }
    let len = do_unpack_std(env, b'L', &Scalar::new_scalar_ref(val), &Scalar::Int(0))?.to_iv();
    // substr($val, 4, $len * 2)
    let text = &bytes[4..];
    let text = &text[..text.len().min(len as usize * 2)];
    let args = [Scalar::Str(text.to_vec()), Scalar::from("UTF16")];
    reader_call(env, "Image::ExifTool::Decode", &args)
}

/// Photoshop::Layers LayerModifyDates RawConv: the layerTime in the layer's
/// metadata, a double in the current byte order, or '' without one.
fn layer_time(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let Some(m) = regex::find_at(b"layerTime(doub|buod)(.{8})", "s", &val, 0)? else {
        return Ok(Scalar::from(""));
    };
    let time: [u8; 8] = group(&val, &m, 2).to_bytes()[..]
        .try_into()
        .expect("8 bytes");
    let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
    Ok(Scalar::Float(if order.to_bytes().as_ref() == b"II" {
        f64::from_le_bytes(time)
    } else {
        f64::from_be_bytes(time)
    }))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            my $len = ord($val);
            $val = substr($val, 0, $len+1) if $len < length($val);
            return Image::ExifTool::Photoshop::ConvertPascalString($self,$val);
        ",
        port: clipping_path_name,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            my $charset = $self->Options('CharsetPhotoshop') || 'Latin';
            return $self->Decode($val, $charset);
        ",
        port: layer_name,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return '' if length($val) < 4;
            my $len = Get32u(\$val, 0);
            return $self->Decode(substr($val, 4, $len * 2), 'UTF16');
        ",
        port: layer_unicode_name,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return '' unless $val =~ /layerTime(doub|buod)(.{8})/s;
            my $tmp = $2;
            return GetDouble(\$tmp, 0);
        ",
        port: layer_time,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Anon("Image/ExifTool/Photoshop.pm", 87),
    port: unicode_string,
}];
