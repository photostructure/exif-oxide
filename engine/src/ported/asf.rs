//! Hand-ported table code from ASF.pm's tables, in source order.

use crate::asf::get_guid;
use crate::exiftool::convert_unix_time;
use crate::expr::port::{arg, numeric_use, tr_one};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, package_var};

use super::exif::get;

/// ExtendedDescr MediaOriginalBroadcastDateTime and OriginalReleaseTime
/// ValueConv: an ISO 8601 date and time in EXIF format.
fn iso_date_time(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b'-', b':')?;
    tr_one(env, &mut val, "$val", b'T', b' ')?;
    Ok(val)
}

/// FileProperties CreationDate ValueConv.
fn creation_date(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "division (/)")?;
    // time is in 100 ns intervals since 0:00 UTC Jan 1, 1601
    // (89 leap years between 1601 and 1970)
    let epoch = Scalar::Int(((1970 - 1601) * 365 + 89) * 24 * 3600);
    let t = val.div(&Scalar::Float(1e7))?.sub(&epoch);
    let date = convert_unix_time(env, &t, &Scalar::Undef, &Scalar::Undef)?;
    Ok(date.concat(&Scalar::from("Z")))
}

/// StreamProperties StreamType RawConv: set ASF_STREAM_TYPE for use in
/// conditional tags.
fn stream_type(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = arg(args, 0);
    let stream_type = package_var("my %Image::ExifTool::ASF::streamType")?;
    let mut name = hget(&stream_type, &get_guid(&val.to_bytes()).to_bytes());
    if !name.is_true() {
        name = Scalar::from("");
    }
    env.reader.set_member(b"ASF_STREAM_TYPE", name);
    Ok(val)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~tr/-T/: /; $val",
        port: iso_date_time,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r" # (89 leap years between 1601 and 1970)
            my $t = $val / 1e7 - (((1970-1601)*365+89)*24*3600);
            return Image::ExifTool::ConvertUnixTime($t) . 'Z';
        ",
        port: creation_date,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[CodePort {
    code: CodeKey::Anon("Image/ExifTool/ASF.pm", 422),
    port: stream_type,
}];
