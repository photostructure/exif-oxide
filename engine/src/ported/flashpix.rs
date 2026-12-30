//! Hand-ported table code from FlashPix.pm's tables, in source order: the
//! strings that streams of JPEG files reach.

use crate::expr::port::{grps_from_val0, string_use};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};

use super::exif::{elem, get, get_list, put};

/// FlashPix::Main ScreenNail and AudioStream ValueConv: strip off the stream
/// header.
fn strip_stream_header(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let bytes = val.to_bytes().into_owned();
    if bytes.len() > 0x1c {
        put(env, "val", Scalar::Str(bytes[0x1c..].to_vec()));
    }
    Ok(Scalar::new_scalar_ref(get(env, "val")))
}

/// FlashPix::Main Preview RawConv: skip the 47-byte Fuji header.
fn preview_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let bytes = get(env, "val").to_bytes().into_owned();
    if bytes.len() <= 47 {
        return Ok(Scalar::Undef);
    }
    let val = Scalar::Str(bytes[47..].to_vec());
    put(env, "val", val.clone());
    Ok(if bytes[47..].starts_with(b"\xff\xd8\xff") {
        val
    } else {
        Scalar::Undef
    })
}

/// FlashPix Composite PreviewImage RawConv: the JPEG in the ScreenNail.
fn preview_image_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let nail = elem(&get_list(env, "val"), 0);
    string_use(env, &nail, "$val[0]", "pattern match (m//)")?;
    let nail = nail.to_bytes().into_owned();
    let Some(at) = nail.windows(3).position(|w| w == b"\xff\xd8\xff") else {
        return Ok(Scalar::Undef);
    };
    grps_from_val0(env)?; // set groups from ScreenNail
    Ok(Scalar::Str(nail[at..].to_vec()))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"length($val) > 0x1c and $val = substr($val, 0x1c); \$val",
        port: strip_stream_header,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return undef unless length $val > 47;
            $val = substr($val, 47);
            return $val =~ /^\xff\xd8\xff/ ? $val : undef;
        ",
        port: preview_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return undef unless $val[0] =~ /\xff\xd8\xff/g;
            @grps = $self->GetGroup($$val{0});  # set groups from ScreenNail
            return substr($val[0], pos($val[0])-3);
        ",
        port: preview_image_raw_conv,
    },
];
