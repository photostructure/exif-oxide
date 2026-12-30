//! Hand-ported table strings of MakerNotes.pm's `@MakerNotes::Main`: the two
//! Conditions with statements and the two FixOffsets, in list order. The rest
//! are single expressions.

use crate::expr::binding::scalar_var;
use crate::expr::port::{group, numeric_use, reader_call, string_use};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::regex;

use super::exif::{get, put};

/// `$$valPt`, checked for the match every Condition here puts it in.
pub(super) fn matched_val_pt(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val_pt = scalar_var(&mut env.vars, "valPt").expect("a Condition site has $valPt");
    let Scalar::ScalarRef(data) = val_pt else {
        unreachable!("GetTagInfo evaluates no Condition naming $valPt without one")
    };
    let v = data.borrow().clone();
    string_use(env, &v, "", "pattern match (m//)")?;
    Ok(v)
}

/// MakerNotePhaseOne Condition. A block of more than 1,000,000 bytes makes
/// the file an IIQ, through OverrideFileType.
fn phase_one_condition(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = matched_val_pt(env)?;
    if !regex::is_match("/^(IIII.waR|MMMMRaw.)/s", &v.to_bytes())? {
        return Ok(Scalar::Undef);
    }
    let count = scalar_var(&mut env.vars, "count")
        .expect("a Condition site has $count")
        .clone();
    numeric_use(env, &count, "$count", "numeric gt (>)")?;
    if count.num_gt(&Scalar::Int(1000000)) {
        env.reader.set_member(b"TIFF_TYPE", Scalar::from("IIQ"));
        reader_call(
            env,
            "Image::ExifTool::OverrideFileType",
            &[Scalar::from("IIQ")],
        )?;
    }
    Ok(Scalar::Int(1))
}

/// MakerNoteSigma Condition. Keeps the maker note's version number, or -1,
/// in `$$self{MakerNoteSigmaVer}`.
fn sigma_condition(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let make = env.reader.member(b"Make").unwrap_or_default();
    string_use(env, &make, "", "pattern match (m//)")?;
    if !regex::is_match("/^(SIGMA|FOVEON)/i", &make.to_bytes())? {
        return Ok(Scalar::Undef);
    }
    let v = matched_val_pt(env)?.to_bytes().into_owned();
    let ver = match regex::find("/^SIGMA\\0\\0\\0.(.)/s", &v)? {
        Some(m) => perl::ord(&group(&v, &m, 1)),
        None => Scalar::Int(-1),
    };
    env.reader.set_member(b"MakerNoteSigmaVer", ver);
    Ok(Scalar::Int(1))
}

/// MakerNoteGE2 FixOffsets: "hard patch for crazy offsets".
fn ge2_fix_offsets(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    // (a false condition is the statement's value)
    let matched = Scalar::from_bool(get(env, "tagID").to_iv() >= 0x1303);
    if !matched.is_true() {
        return Ok(matched);
    }
    let value_ptr = get(env, "valuePtr").sub(&Scalar::Int(210));
    put(env, "valuePtr", value_ptr.clone());
    Ok(value_ptr)
}

/// MakerNoteSanyoPatch FixOffsets.
fn sanyo_fix_offsets(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut int = |name| get(env, name).to_iv();
    let (mut value_ptr, mut val_end) = (int("valuePtr"), int("valEnd"));
    let (size, tag_id) = (int("size"), int("tagID"));
    crate::sanyo::fix_offsets(&mut value_ptr, &mut val_end, size, tag_id);
    put(env, "valuePtr", Scalar::Int(value_ptr));
    put(env, "valEnd", Scalar::Int(val_end));
    Ok(Scalar::Undef) // (ProcessExif doesn't use the value)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::Condition,
        text: r"
            return undef unless $$valPt =~ /^(IIII.waR|MMMMRaw.)/s;
            $self->OverrideFileType($$self{TIFF_TYPE} = 'IIQ') if $count > 1000000;
            return 1;
        ",
        port: phase_one_condition,
    },
    HandPort {
        site: EvalSite::Condition,
        text: r#"
            return undef unless $$self{Make}=~/^(SIGMA|FOVEON)/i;
            # save version number in "MakerNoteSigmaVer" member variable
            $$self{MakerNoteSigmaVer} = $$valPt=~/^SIGMA\0\0\0.(.)/s ? ord($1) : -1;
            return 1;
        "#,
        port: sigma_condition,
    },
    HandPort {
        site: EvalSite::ExifFixOffsets,
        text: "$valuePtr -= 210 if $tagID >= 0x1303",
        port: ge2_fix_offsets,
    },
    HandPort {
        site: EvalSite::ExifFixOffsets,
        text: "Image::ExifTool::Sanyo::FixOffsets($valuePtr, $valEnd, $size, $tagID, $wFlag)",
        port: sanyo_fix_offsets,
    },
];
