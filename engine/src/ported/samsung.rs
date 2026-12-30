//! Hand-ported table code from Samsung.pm's tables and Composite tags, in
//! source order.

use crate::exiftool::substr_bytes;
use crate::expr::port::{numeric_use, string_use, subst_literal};
use crate::expr::registry::HandPort;
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::regex;
use crate::writer::make_tiff_header;

use super::exif::{elem, get, get_list, put, subst_val};

/// Samsung::Type2 LocalLocationName ValueConv: two place names, separated by
/// a null and spaces, on a line each.
fn local_location_name(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    subst_literal(env, &mut val, "$val", br"\0\0.*", "", false, b"")?;
    subst_literal(env, &mut val, "$val", br"\0 *", "", true, b"\n")?;
    put(env, "val", val.clone());
    Ok(val)
}

/// Samsung::Type2 ExposureTime and FNumber ValueConv: the first of two
/// values.
fn first_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    subst_val(env, b" .*", false, b"")
}

/// Samsung::Type2 EncryptionKey RawConv.
fn encryption_key(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "split")?;
    let key = Scalar::new_array(perl::split_awk(&val, 0));
    env.reader.set_member(b"EncryptionKey", key);
    Ok(val)
}

/// Samsung::DualShotExtra Hook: find the depth map's size from the bytes
/// before it.
fn dual_shot_hook(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    if get(env, "size").to_iv() >= 96 {
        let Scalar::ScalarRef(data) = get(env, "dataPt") else {
            unreachable!("$dataPt is a reference")
        };
        let pos = get(env, "pos").to_iv();
        let tmp = substr_bytes(&data.borrow().to_bytes(), pos, 64);
        // (have seen 0x01,0x03 and 0x07)
        if let Some(m) = regex::find_at(br"[\x01-\x09]\0\xff\xff", "", &tmp, 0)? {
            if m.end % 4 == 0 {
                let end = Scalar::Int(m.end as i64);
                env.reader.set_member(b"DepthMapTagPos", end.clone());
                let var_size = get(env, "varSize").add(&end.sub(&Scalar::Int(32)));
                put(env, "varSize", var_size);
            }
        }
    }
    Ok(Scalar::Undef)
}

/// Composite DepthMapTiff and SingleShotDepthMapTiff ValueConv: a grayscale
/// TIFF of the depth map.
fn depth_map_tiff(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get_list(env, "val");
    let Scalar::ScalarRef(data) = elem(&val, 0) else {
        return Err(PerlError::Unsupported(
            "a depth map that isn't binary data".into(),
        ));
    };
    let data = data.borrow().to_bytes().into_owned();
    let (w, h) = (elem(&val, 1), elem(&val, 2));
    numeric_use(env, &w, "$val[1]", "multiplication (*)")?;
    numeric_use(env, &h, "$val[2]", "multiplication (*)")?;
    if !Scalar::Int(data.len() as i64).num_eq(&w.mul(&h)) {
        return Ok(Scalar::Undef);
    }
    let mut tiff = make_tiff_header(w.to_iv(), h.to_iv(), 1, 8, None, b"");
    tiff.extend(data);
    Ok(Scalar::new_scalar_ref(Scalar::Str(tiff)))
}

/// Composite WB_RGGBLevels ValueConv: the levels less the black levels.
fn wb_rggb_levels(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get_list(env, "val");
    let mut lists = Vec::new();
    for (i, name) in ["$val[0]", "$val[1]"].into_iter().enumerate() {
        let v = elem(&val, i);
        string_use(env, &v, name, "split")?;
        lists.push(perl::split_awk(&v, 0));
    }
    if lists[1].len() < lists[0].len() {
        return Err(PerlError::Unsupported(
            "WB_RGGBLevels with fewer black levels (Perl warns)".into(),
        ));
    }
    let mut out = Vec::new();
    for (a, b) in lists[0].iter().zip(&lists[1]) {
        numeric_use(env, b, "", "subtraction (-)")?;
        numeric_use(env, a, "", "subtraction (-)")?;
        out.push(a.sub(b).to_bytes().into_owned());
    }
    Ok(Scalar::Str(out.join(&b' ')))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/\0\0.*//; $val=~s/\0 */\n/g; $val",
        port: local_location_name,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val=~s/ .*//; $val",
        port: first_value,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"$$self{EncryptionKey} = [ split(" ",$val) ]; $val"#,
        port: encryption_key,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r"
            if ($size >= 96) {
                my $tmp = substr($$dataPt, $pos, 64);
                # (have seen 0x01,0x03 and 0x07)
                if ($tmp =~ /[\x01-\x09]\0\xff\xff/g and not pos($tmp) % 4) {
                    $$self{DepthMapTagPos} = pos($tmp);
                    $varSize += $$self{DepthMapTagPos} - 32;
                }
            }
        ",
        port: dual_shot_hook,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            return undef unless length ${$val[0]} == $val[1] * $val[2];
            my $tiff = MakeTiffHeader($val[1],$val[2],1,8) . ${$val[0]};
            return \$tiff;
        ",
        port: depth_map_tiff,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            my @a = split ' ', $val[0];
            my @b = split ' ', $val[1];
            $a[$_] -= $b[$_] foreach 0..$#a;
            return "@a";
        "#,
        port: wb_rggb_levels,
    },
];
