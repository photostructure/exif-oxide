//! Hand-ported table code from Matroska.pm's tables, in source order.

use crate::expr::port::{reader_call, substitute};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{PerlError, Scalar};
use crate::reader::hset;
use crate::regex;

use super::exif::{get, put};

/// The ValueConv of `%dateInfo`: colons in place of the hyphens in a date.
fn date_info(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val").to_bytes().into_owned();
    let (val, _) = substitute(br"^(\d{4})-(\d{2})-", "", false, &val, &mut |s, m| {
        let part = |n| regex::group(s, m, n).expect("groups 1 and 2");
        Ok([part(1), b":", part(2), b":"].concat())
    })?;
    let val = Scalar::Str(val);
    put(env, "val", val.clone());
    Ok(val)
}

/// Main DocType RawConv: override FileType for "webm" files.
fn doc_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if val.to_bytes().as_ref() == b"webm" {
        let args = [Scalar::from("WEBM")];
        reader_call(env, "Image::ExifTool::OverrideFileType", &args)?;
    }
    Ok(val)
}

/// Main TrackEntry Condition: reset TrackType at the start of each track.
fn track_entry(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    env.reader.delete_member(b"TrackType");
    Ok(Scalar::Int(1))
}

/// Main TrackType RawConv: remember the types of all tracks, as well as the
/// current track type.
fn track_type(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    let types = env.reader.member(b"TrackTypes");
    let types = types.expect("ProcessMKV sets TrackTypes");
    hset(&types, &val.to_bytes(), Scalar::Int(1));
    env.reader.set_member(b"TrackType", val.clone());
    Ok(val)
}

/// StdTag INSTRUMENTS and KEYWORDS ValueConv: a list separated by commas.
fn comma_list(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let items = regex::split(br",\s?", "", &get(env, "val"), 0)?;
    Ok(Scalar::new_array(items))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val =~ s/^(\d{4})-(\d{2})-/$1:$2:/; $val",
        port: date_info,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$self->OverrideFileType("WEBM") if $val eq "webm"; $val"#,
        port: doc_type,
    },
    HandPort {
        site: EvalSite::Condition,
        text: "delete $$self{TrackType}; 1",
        port: track_entry,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: "$$self{TrackTypes}{$val} = 1; $$self{TrackType} = $val",
        port: track_type,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"my @a = split /,\s?/, $val; \@a",
        port: comma_list,
    },
];
