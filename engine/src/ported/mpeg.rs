//! Hand-ported table code from MPEG.pm's Composite tags. Once a session has
//! loaded the module, its Duration is tried for every file, since it requires
//! only the file's size.

use crate::expr::port::{arg, numeric_use};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};
use crate::regex;

use super::exif::get_list;

/// `$val||0` as an operand of this operator.
fn number(env: &mut EvalEnv, val: &Scalar, operator: &str) -> Result<Scalar, PerlError> {
    if !val.is_true() {
        return Ok(Scalar::Int(0));
    }
    numeric_use(env, val, "", operator)?;
    Ok(val.clone())
}

/// Composite Duration ValueConv: the length of the audio by its number of
/// frames, or else by the bit rates and the size of the file.
fn duration(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let (val, prt) = (get_list(env, "val"), get_list(env, "prt"));
    let val = |n| arg(&val, n);
    if val(4).is_true() && val(5).is_defined() && val(6).is_defined() {
        // calculate from number of VBR audio frames
        let (rate, version, frames) = (arg(&prt, 5), val(6), val(4));
        numeric_use(env, &version, "$val[6]", "numeric eq (==)")?;
        numeric_use(env, &rate, "$prt[5]", "division (/)")?;
        numeric_use(env, &frames, "$val[4]", "multiplication (*)")?;
        let is_version_1 = version.num_eq(&Scalar::Int(3));
        let mfs = rate.div(&Scalar::Int(if is_version_1 { 144 } else { 72 }))?;
        // calculate using VBR length
        return Scalar::Int(8).mul(&frames).div(&mfs);
    }
    // calculate duration as file size divided by total bitrate
    if !(val(2).is_true() || val(3).is_true()) {
        return Ok(Scalar::Undef);
    }
    for rate in [val(2), val(3)] {
        if rate.is_true() && !regex::is_match_at(br"^\d+$", "", &rate.to_bytes())? {
            return Ok(Scalar::Undef);
        }
    }
    // (Perl takes the number of the right operand first)
    let id3_size = number(env, &val(1), "subtraction (-)")?;
    let size = number(env, &val(0), "subtraction (-)")?;
    let video_rate = number(env, &val(3), "addition (+)")?;
    let rate = number(env, &val(2), "addition (+)")?.add(&video_rate);
    Scalar::Int(8).mul(&size.sub(&id3_size)).div(&rate)
}

/// Composite AudioBitrate ValueConv: the average bit rate of audio whose bit
/// rate varies.
fn audio_bitrate(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let (val, prt) = (get_list(env, "val"), get_list(env, "prt"));
    let (version, bytes, frames) = (arg(&val, 0), arg(&val, 2), arg(&val, 3));
    let rate = arg(&prt, 1);
    if !frames.is_true() {
        return Ok(Scalar::Undef);
    }
    numeric_use(env, &version, "$val[0]", "numeric eq (==)")?;
    numeric_use(env, &rate, "$prt[1]", "division (/)")?;
    let is_version_1 = version.num_eq(&Scalar::Int(3));
    let mfs = rate.div(&Scalar::Int(if is_version_1 { 144 } else { 72 }))?;
    numeric_use(env, &bytes, "$val[2]", "multiplication (*)")?;
    numeric_use(env, &frames, "$val[3]", "division (/)")?;
    mfs.mul(&bytes).div(&frames)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            if ($val[4] and defined $val[5] and defined $val[6]) {
                # calculate from number of VBR audio frames
                my $mfs = $prt[5] / ($val[6] == 3 ? 144 : 72);
                # calculate using VBR length
                return 8 * $val[4] / $mfs;
            }
            # calculate duration as file size divided by total bitrate
            # (note: this is only approximate!)
            return undef unless $val[2] or $val[3];
            return undef if $val[2] and not $val[2] =~ /^\d+$/;
            return undef if $val[3] and not $val[3] =~ /^\d+$/;
            return (8 * ($val[0] - ($val[1]||0))) / (($val[2]||0) + ($val[3]||0));
        ",
        port: duration,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            return undef unless $val[3];
            my $mfs = $prt[1] / ($val[0] == 3 ? 144 : 72);
            return $mfs * $val[2] / $val[3];
        ",
        port: audio_bitrate,
    },
];
