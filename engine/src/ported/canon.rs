//! Hand-ported table code from Canon.pm's tables and its Composite tags,
//! and from CanonCustom.pm's tables, in source order.

use crate::expr::binding::{array_var, scalar_var};
use crate::expr::port::{arg, group, numeric_use, reader_call, string_use};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{perl_warn, Context, EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::regex;

use super::quicktime::extract_sub_document;

/// The site's `$val`.
fn val<'a>(env: &'a mut EvalEnv<'_>) -> &'a mut Scalar {
    scalar_var(&mut env.vars, "val").expect("the site declares $val")
}

/// The site's `@val`.
fn val_list<'a>(env: &'a mut EvalEnv<'_>) -> &'a mut Vec<Scalar> {
    array_var(&mut env.vars, "val").expect("the site declares @val")
}

/// `$val =~ s/PATTERN//; $val`: delete the first match from `$val`.
fn strip_val(env: &mut EvalEnv, pattern: &[u8]) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$val", "substitution (s///)")?;
    let (new, count) =
        crate::expr::port::substitute(pattern, "", false, &v.to_bytes(), &mut |_, _| {
            Ok(Vec::new())
        })?;
    if count > 0 {
        *val(env) = Scalar::Str(new);
    }
    Ok(val(env).clone())
}

/// `$_=$val; s/(\d+)(\d{4})/$1-$2/; $_`: a hyphen before the last four
/// digits. (`$_` is Perl's global, which no site records.)
fn hyphenate_file_number(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$_", "substitution (s///)")?;
    let (new, count) =
        crate::expr::port::substitute(br"(\d+)(\d{4})", "", false, &v.to_bytes(), &mut |s, m| {
            let (a, b) = m.groups[0].expect("group 1 always takes part");
            let (c, d) = m.groups[1].expect("group 2 always takes part");
            let mut r = s[a..b].to_vec();
            r.push(b'-');
            r.extend_from_slice(&s[c..d]);
            Ok(r)
        })?;
    Ok(if count > 0 { Scalar::Str(new) } else { v })
}

/// Canon::Main FileNumber PrintConv.
fn file_number_print(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    hyphenate_file_number(env)
}

/// Canon::Main FirmwareRevision PrintConv.
fn firmware_revision_print(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    numeric_use(env, &v, "$val", "sprintf")?;
    let rev = perl::sprintf(b"%.8x", &[v])?;
    // Inf and NaN print as text the pattern doesn't match; Perl then warns
    // about each undefined capture
    let Some(m) = regex::find_at(br"^(.)(.)(..)0?(.+)(..)$", "", &rev, 0)? else {
        return Err(PerlError::Unsupported(format!(
            "FirmwareRevision of {:?}: the undefined captures' warnings",
            String::from_utf8_lossy(&rev)
        )));
    };
    let group = |i: usize| {
        let (a, b) = m.groups[i].expect("every group takes part");
        rev[a..b].to_vec()
    };
    let rel = group(0);
    let mut out = match rel.as_slice() {
        b"a" => b"Alpha ".to_vec(),
        b"b" => b"Beta ".to_vec(),
        b"0" => Vec::new(),
        _ => {
            let mut u = b"Unknown(".to_vec();
            u.extend_from_slice(&rel);
            u.extend_from_slice(b") ");
            u
        }
    };
    out.extend_from_slice(&group(1));
    out.push(b'.');
    out.extend_from_slice(&group(2));
    out.extend_from_slice(b" rev ");
    out.extend_from_slice(&group(3));
    out.push(b'.');
    out.extend_from_slice(&group(4));
    Ok(Scalar::Str(out))
}

/// Canon::Main Categories ValueConv.
fn categories_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    strip_val(env, b"^8 ")
}

/// Canon::Main InternalSerialNumber ValueConv.
fn internal_serial_number_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    strip_val(env, br"\xff+$")
}

/// Canon::CameraSettings SelfTimer PrintConv.
fn self_timer_print(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    if !v.is_true() {
        return Ok(Scalar::from("Off"));
    }
    numeric_use(env, &v, "$val", "bitwise and (&)")?;
    let secs = v.bit_and(&Scalar::Int(0xfff)).div(&Scalar::Int(10))?;
    let custom = if v.bit_and(&Scalar::Int(0x4000)).is_true() {
        Scalar::from(", Custom")
    } else {
        Scalar::from("")
    };
    Ok(secs.concat(&Scalar::from(" s")).concat(&custom))
}

/// The FirmwareVersionLookAhead RawConvs of the CameraInfo tables: set
/// `$$self{CanonFirm}` to the number of the first offset holding a
/// firmware version string ("1.2.3"), else warn and set it to 0. The tag
/// itself is never stored.
fn firmware_look_ahead(
    env: &mut EvalEnv,
    offsets: &[i64],
    table: &str,
) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    for (firm, &offset) in (1..).zip(offsets) {
        string_use(env, &v, "$val", "substr")?;
        let t = perl::substr(&v, &Scalar::Int(offset), Some(&Scalar::Int(6)));
        if !t.is_defined() {
            perl_warn(env, "substr outside of string")?;
        }
        string_use(env, &t, "$t", "pattern match (m//)")?;
        if regex::find_at(br"^\d+\.\d+\.\d+", "", &t.to_bytes(), 0)?.is_some() {
            env.reader.set_member(b"CanonFirm", Scalar::Int(firm));
            return Ok(Scalar::Undef);
        }
    }
    let msg = format!("Unrecognized {table} firmware version");
    env.reader.call(
        "Image::ExifTool::Warn",
        &[Scalar::from(msg.as_str())],
        Context::Scalar,
    )?;
    env.reader.set_member(b"CanonFirm", Scalar::Int(0));
    Ok(Scalar::Undef)
}

/// Canon::CameraInfo1DmkIV FirmwareVersionLookAhead RawConv.
fn camera_info_1dmkiv_firmware(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firmware_look_ahead(env, &[0x1e8, 0x1ed], "CameraInfo1DmkIV")
}

/// Canon::CameraInfo1DX FirmwareVersionLookAhead RawConv.
fn camera_info_1dx_firmware(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firmware_look_ahead(env, &[0x271, 0x279, 0x280, 0x285], "CameraInfo1DX")
}

/// Canon::CameraInfo5DmkII FirmwareVersionLookAhead RawConv.
fn camera_info_5dmkii_firmware(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firmware_look_ahead(env, &[0x15a, 0x17e], "CameraInfo5DmkII")
}

/// Canon::CameraInfo5DmkIII FirmwareVersionLookAhead RawConv.
fn camera_info_5dmkiii_firmware(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firmware_look_ahead(
        env,
        &[0x22c, 0x22d, 0x23c, 0x242, 0x247],
        "CameraInfo5DmkIII",
    )
}

/// Canon::CameraInfo7D FirmwareVersionLookAhead RawConv.
fn camera_info_7d_firmware(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firmware_look_ahead(env, &[0x1a8, 0x1ac], "CameraInfo7D")
}

/// Canon::CameraInfo50D FirmwareVersionLookAhead RawConv.
fn camera_info_50d_firmware(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firmware_look_ahead(env, &[0x15a, 0x15e], "CameraInfo50D")
}

/// A comparison in a CameraInfo Hook's statement modifier.
#[derive(Clone, Copy)]
enum Firm {
    Lt,
    Eq,
    Ge,
    Gt,
}

/// `$$self{CanonFirm}`, undef when absent.
fn canon_firm(env: &mut EvalEnv) -> Scalar {
    env.reader.member(b"CanonFirm").unwrap_or_default()
}

/// `$$self{CanonFirm} CMP n`, with Perl's warning for an undef CanonFirm.
fn firm_test(env: &mut EvalEnv, cmp: Firm, n: i64) -> Result<bool, PerlError> {
    let firm = canon_firm(env);
    let n = Scalar::Int(n);
    let op = match cmp {
        Firm::Lt => "numeric lt (<)",
        Firm::Eq => "numeric eq (==)",
        Firm::Ge => "numeric ge (>=)",
        Firm::Gt => "numeric gt (>)",
    };
    numeric_use(env, &firm, "", op)?;
    Ok(match cmp {
        Firm::Lt => firm.num_lt(&n),
        Firm::Eq => firm.num_eq(&n),
        Firm::Ge => firm.num_cmp(&n).is_some_and(|o| o.is_ge()),
        Firm::Gt => firm.num_gt(&n),
    })
}

/// A Hook made of statements `$varSize += delta if $$self{CanonFirm} CMP
/// n` (`-=` as a negative delta), run in order.
fn firm_hook(env: &mut EvalEnv, steps: &[(i64, Firm, i64)]) -> Result<Scalar, PerlError> {
    for &(delta, cmp, n) in steps {
        if firm_test(env, cmp, n)? {
            let vs = scalar_var(&mut env.vars, "varSize").expect("Hook declares $varSize");
            *vs = vs.add(&Scalar::Int(delta));
        }
    }
    Ok(Scalar::Undef)
}

/// A Hook `$varSize += ($$self{CanonFirm} ? delta : 0x10000) if
/// $$self{CanonFirm} < n`.
fn firm_hook_or_skip(env: &mut EvalEnv, delta: i64, n: i64) -> Result<Scalar, PerlError> {
    if firm_test(env, Firm::Lt, n)? {
        let add = if canon_firm(env).is_true() {
            delta
        } else {
            0x10000
        };
        let vs = scalar_var(&mut env.vars, "varSize").expect("Hook declares $varSize");
        *vs = vs.add(&Scalar::Int(add));
    }
    Ok(Scalar::Undef)
}

/// Canon::CameraInfo1DmkIV Hook (FocusDistanceLower).
fn hook_minus1_or_skip_lt2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook_or_skip(env, -1, 2)
}

/// Canon::CameraInfo1DmkIV Hook (MaxFocalLength).
fn hook_minus4_lt2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook(env, &[(-4, Firm::Lt, 2)])
}

/// Canon::CameraInfo1DX Hook (CameraTemperature).
fn hook_minus3_lt3(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook(env, &[(-3, Firm::Lt, 3)])
}

/// Canon::CameraInfo1DX Hook (FocusDistanceLower).
fn hook_minus4_lt3_plus5_eq4(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook(env, &[(-4, Firm::Lt, 3), (5, Firm::Eq, 4)])
}

/// Canon::CameraInfo1DX Hook (MaxFocalLength).
fn hook_minus8_or_skip_lt2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook_or_skip(env, -8, 2)
}

/// Canon::CameraInfo5DmkII Hook (MaxFocalLength).
fn hook_minus36_or_skip_lt2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook_or_skip(env, -36, 2)
}

/// Canon::CameraInfo5DmkIII Hook (CameraTemperature).
fn hook_minus1_or_skip_lt3(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook_or_skip(env, -1, 3)
}

/// Canon::CameraInfo5DmkIII Hook (FocalLength).
fn hook_5dmkiii_focal_length(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook(
        env,
        &[(-3, Firm::Eq, 1), (-2, Firm::Eq, 2), (6, Firm::Ge, 4)],
    )
}

/// Canon::CameraInfo5DmkIII Hook (FocusDistanceLower).
fn hook_5dmkiii_focus_distance_lower(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook(env, &[(-4, Firm::Lt, 3), (5, Firm::Gt, 4)])
}

/// Canon::CameraInfo5DmkIII Hook (MaxFocalLength).
fn hook_minus8_lt3(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook(env, &[(-8, Firm::Lt, 3)])
}

/// Canon::CameraInfo7D Hook (FocalLength) and CameraInfo50D Hook
/// (MaxFocalLength).
fn hook_minus4_or_skip_lt2(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    firm_hook_or_skip(env, -4, 2)
}

/// Canon::FileInfo FileNumber ValueConv (the directory and file numbers
/// packed in one integer).
fn file_info_file_number_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    numeric_use(env, &v, "$val", "bitwise and (&)")?;
    let mut d = v
        .bit_and(&Scalar::Int(0xffc00))
        .shift_right(&Scalar::Int(10));
    while d.num_lt(&Scalar::Int(100)) {
        d = d.add(&Scalar::Int(0x40));
    }
    let mut r = d.mul(&Scalar::Int(10000));
    string_use(env, &v, "$val", "bitwise and (&)")?;
    r = r.add(&v.bit_and(&Scalar::Int(0x3ff)).shift_left(&Scalar::Int(4)));
    string_use(env, &v, "$val", "right bitshift (>>)")?;
    Ok(r.add(&v.shift_right(&Scalar::Int(20)).bit_and(&Scalar::Int(0x0f))))
}

/// `$val > 1800 and $val -= 3600`, the first statement of the
/// Canon::LevelInfo angle ValueConvs.
fn wrap_angle(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    numeric_use(env, &v, "$val", "numeric gt (>)")?;
    if v.num_gt(&Scalar::Int(1800)) {
        *val(env) = v.sub(&Scalar::Int(3600));
    }
    Ok(val(env).clone())
}

/// Canon::LevelInfo RollAngle ValueConv.
fn roll_angle_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = wrap_angle(env)?;
    string_use(env, &v, "$val", "negation (-)")?;
    v.neg().div(&Scalar::Int(10))
}

/// Canon::LevelInfo PitchAngle ValueConv.
fn pitch_angle_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = wrap_angle(env)?;
    string_use(env, &v, "$val", "division (/)")?;
    v.div(&Scalar::Int(10))
}

/// Canon::uuid CompressorVersion RawConv: it tells a CR3 from a CRM.
fn compressor_version(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = val(env).clone();
    string_use(env, &v, "$val", "pattern match (m//)")?;
    let text = v.to_bytes().into_owned();
    if let Some(m) = regex::find_at(br"^Canon(\w{3})", "i", &text, 0)? {
        let file_type = Scalar::from(&group(&text, &m, 1).to_bytes()[..]);
        reader_call(env, "Image::ExifTool::OverrideFileType", &[file_type])?;
    }
    Ok(v)
}

/// Canon::CNTH ThumbnailImage RawConv: a whole THM image, whose metadata is
/// a sub-document.
fn thm_image(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let image = Scalar::new_scalar_ref(val(env).clone());
    extract_sub_document(env, image.clone())?;
    Ok(image)
}

/// Canon::CTMD TimeStamp RawConv.
fn ctmd_time_stamp(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let order = reader_call(env, "Image::ExifTool::GetByteOrder", &[])?;
    let format: &[u8] = if order.to_bytes().as_ref() == b"MM" {
        b"x2nCCCCCC"
    } else {
        b"x2vCCCCCC"
    };
    let numbers = perl::unpack(format, &val(env).to_bytes())?;
    if numbers.len() < 7 {
        return Err(PerlError::Unsupported(
            "CTMD TimeStamp of fewer than 10 bytes (Perl warns)".into(),
        ));
    }
    let text = perl::sprintf(b"%.4d:%.2d:%.2d %.2d:%.2d:%.2d.%.2d", &numbers)?;
    Ok(Scalar::Str(text))
}

/// Canon Composite ISO ValueConv.
fn iso_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let vals = val_list(env).clone();
    let (v0, v1, v2) = (arg(&vals, 0), arg(&vals, 1), arg(&vals, 2));
    if v0.is_true() && regex::find_at(br"^\d+$", "", &v0.to_bytes(), 0)?.is_some() {
        return Ok(v0);
    }
    if !(v1.is_true() && v2.is_true()) {
        return Ok(Scalar::Undef);
    }
    // `$val[1] * $val[2]`: Perl reads the right operand first
    numeric_use(env, &v2, "$val[2]", "multiplication (*)")?;
    numeric_use(env, &v1, "$val[1]", "multiplication (*)")?;
    v1.mul(&v2).div(&Scalar::Int(100))
}

/// Canon Composite DigitalZoom RawConv.
fn digital_zoom_raw(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    crate::exiftool::to_float(val_list(env))?;
    let vals = val_list(env).clone();
    let (v0, v1, v2) = (arg(&vals, 0), arg(&vals, 1), arg(&vals, 2));
    if !(v2.is_true() && v2.num_eq(&Scalar::Int(3)) && v0.is_true() && v1.is_true()) {
        return Ok(Scalar::Undef);
    }
    v1.div(&v0)
}

/// Canon Composite FileNumber ValueConv.
fn file_number_value(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v1 = arg(val_list(env), 1);
    numeric_use(env, &v1, "$val[1]", "numeric eq (==)")?;
    if v1.num_eq(&Scalar::Int(10000)) {
        let vals = val_list(env);
        if vals.len() < 2 {
            vals.resize(2, Scalar::Undef);
        }
        vals[1] = Scalar::Int(1);
        vals[0] =
            match &vals[0] {
                Scalar::Str(_) => return Err(PerlError::Unsupported(
                    "++ on a string (Perl's magic increment depends on how the string was used)"
                        .into(),
                )),
                other => other.add(&Scalar::Int(1)),
            };
    }
    let vals = val_list(env).clone();
    if vals.len() != 2 {
        return Err(PerlError::Unsupported(format!(
            "sprintf with {} values for 2 formats (Perl warns of the missing or redundant argument)",
            vals.len()
        )));
    }
    numeric_use(env, &vals[0], "$val[0]", "sprintf")?;
    numeric_use(env, &vals[1], "$val[1]", "sprintf")?;
    Ok(Scalar::Str(perl::sprintf(b"%.3d%.4d", &vals)?))
}

/// Canon Composite FileNumber PrintConv.
fn file_number_composite_print(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    hyphenate_file_number(env)
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$_=$val,s/(\d+)(\d{4})/$1-$2/,$_"#,
        port: file_number_print,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my $rev = sprintf("%.8x", $val);
            my ($rel, $v1, $v2, $r1, $r2) = ($rev =~ /^(.)(.)(..)0?(.+)(..)$/);
            my %r = ( a => 'Alpha ', b => 'Beta ', '0' => '' );
            $rel = defined $r{$rel} ? $r{$rel} : "Unknown($rel) ";
            return "$rel$v1.$v2 rev $r1.$r2",
        "#,
        port: firmware_revision_print,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val =~ s/^8 //; $val"#,
        port: categories_value,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val=~s/\xff+$//; $val"#,
        port: internal_serial_number_value,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return 'Off' unless $val;
            return (($val&0xfff) / 10) . ' s' . ($val & 0x4000 ? ', Custom' : '');
        "#,
        port: self_timer_print,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $t = substr($val, 0x1e8, 6); # 1 = firmware 4.2.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x1ed, 6);    # 2 = firmware 1.0.4
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $self->Warn('Unrecognized CameraInfo1DmkIV firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#,
        port: camera_info_1dmkiv_firmware,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += ($$self{CanonFirm} ? -1 : 0x10000) if $$self{CanonFirm} < 2"#,
        port: hook_minus1_or_skip_lt2,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize -= 4 if $$self{CanonFirm} < 2"#,
        port: hook_minus4_lt2,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $t = substr($val, 0x271, 6); # 1 = firmware 5.7.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x279, 6);    # 2 = firmware 6.5.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $t = substr($val, 0x280, 6);    # 3 = firmware 0.0.8/1.0.2/1.1.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 3, return undef;
            $t = substr($val, 0x285, 6);    # 4 = firmware 2.1.0
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 4, return undef;
            $self->Warn('Unrecognized CameraInfo1DX firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#,
        port: camera_info_1dx_firmware,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize -= 3 if $$self{CanonFirm} < 3"#,
        port: hook_minus3_lt3,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize -= 4 if $$self{CanonFirm} < 3; $varSize += 5 if $$self{CanonFirm} == 4"#,
        port: hook_minus4_lt3_plus5_eq4,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += ($$self{CanonFirm} ? -8 : 0x10000) if $$self{CanonFirm} < 2"#,
        port: hook_minus8_or_skip_lt2,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $t = substr($val, 0x15a, 6); # 1 = firmware 3.4.6/3.6.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x17e, 6);    # 2 = firmware 4.1.1/1.0.6
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $self->Warn('Unrecognized CameraInfo5DmkII firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#,
        port: camera_info_5dmkii_firmware,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += ($$self{CanonFirm} ? -36 : 0x10000) if $$self{CanonFirm} < 2"#,
        port: hook_minus36_or_skip_lt2,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $t = substr($val, 0x22c, 6); # 1 = firmware 4.5.4/4.5.6
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x22d, 6);    # 2 = firmware 5.2.2/5.3.1/5.4.2
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $t = substr($val, 0x23c, 6);    # 3 = firmware 1.0.3/1.0.7
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 3, return undef;
            $t = substr($val, 0x242, 6);    # 4 = firmware 1.2.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 4, return undef;
            $t = substr($val, 0x247, 6);    # 5 = firmware 1.3.5
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 5, return undef;
            $self->Warn('Unrecognized CameraInfo5DmkIII firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#,
        port: camera_info_5dmkiii_firmware,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += ($$self{CanonFirm} ? -1 : 0x10000) if $$self{CanonFirm} < 3"#,
        port: hook_minus1_or_skip_lt3,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"
            $varSize -= 3 if $$self{CanonFirm} == 1;
            $varSize -= 2 if $$self{CanonFirm} == 2;
            $varSize += 6 if $$self{CanonFirm} >= 4;
        "#,
        port: hook_5dmkiii_focal_length,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"
            $varSize -= 4 if $$self{CanonFirm} < 3;
            $varSize += 5 if $$self{CanonFirm} > 4;
        "#,
        port: hook_5dmkiii_focus_distance_lower,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize -= 8 if $$self{CanonFirm} < 3"#,
        port: hook_minus8_lt3,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $t = substr($val, 0x1a8, 6); # 1 = firmware 3.7.5
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x1ac, 6);    # 2 = firmware 1.0.7/1.0.8/1.1.0/1.2.1/1.2.2
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $self->Warn('Unrecognized CameraInfo7D firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#,
        port: camera_info_7d_firmware,
    },
    HandPort {
        site: EvalSite::BinaryHook,
        text: r#"$varSize += ($$self{CanonFirm} ? -4 : 0x10000) if $$self{CanonFirm} < 2"#,
        port: hook_minus4_or_skip_lt2,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $t = substr($val, 0x15a, 6); # 1 = firmware 2.6.1
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 1, return undef;
            $t = substr($val, 0x15e, 6);    # 2 = firmware 2.9.1/3.1.1/1.0.2/1.0.3
            $t =~ /^\d+\.\d+\.\d+/ and $$self{CanonFirm} = 2, return undef;
            $self->Warn('Unrecognized CameraInfo50D firmware version');
            $$self{CanonFirm} = 0;
            return undef;   # not a real tag
        "#,
        port: camera_info_50d_firmware,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
                my $d = ($val & 0xffc00) >> 10;
                # we know there are missing bits if directory number is < 100
                $d += 0x40 while $d < 100;  # (repair the damage as best we can)
                return $d*10000 + (($val&0x3ff)<<4) + (($val>>20)&0x0f);
            "#,
        port: file_info_file_number_value,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val > 1800 and $val -= 3600; -$val / 10"#,
        port: roll_angle_value,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$val > 1800 and $val -= 3600; $val / 10"#,
        port: pitch_angle_value,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$self->OverrideFileType($1) if $val =~ /^Canon(\w{3})/i; $val",
        port: compressor_version,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            $$self{DOC_NUM} = ++$$self{DOC_COUNT};
            $self->ExtractInfo(\$val, { ReEntry => 1 });
            $$self{DOC_NUM} = 0;
            return \$val;
        "#,
        port: thm_image,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            my $fmt = GetByteOrder() eq 'MM' ? 'x2nCCCCCC' : 'x2vCCCCCC';
            sprintf('%.4d:%.2d:%.2d %.2d:%.2d:%.2d.%.2d', unpack($fmt, $val));
        "#,
        port: ctmd_time_stamp,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            return $val[0] if $val[0] and $val[0] =~ /^\d+$/;
            return undef unless $val[1] and $val[2];
            return $val[1] * $val[2] / 100;
        "#,
        port: iso_value,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r#"
            ToFloat(@val);
            return undef unless $val[2] and $val[2] == 3 and $val[0] and $val[1];
            return $val[1] / $val[0];
        "#,
        port: digital_zoom_raw,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            # fix the funny things that these numbers do when they wrap over 9999
            # (it seems that FileIndex and DirectoryIndex actually store the
            #  numbers from the previous image, so we need special logic
            #  to handle the FileIndex wrap properly)
            $val[1] == 10000 and $val[1] = 1, ++$val[0];
            return sprintf("%.3d%.4d",@val);
        "#,
        port: file_number_value,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$_=$val;s/(\d+)(\d{4})/$1-$2/;$_"#,
        port: file_number_composite_print,
    },
];

/// `OTHER => sub { shift }`: the value itself (`%psConv`, the picture-style
/// PrintConv in `%psInfo`; Canon::CameraSettings Clarity; Canon::AFConfig
/// AFTrackingSensitivity, AFAccelDecelTracking and AFPointSwitching).
fn other_shift(_env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    Ok(arg(args, 0))
}

/// Canon::ContrastInfo IntelligentContrast PrintConv OTHER sub: "On" or
/// "Off" with the value in hex (DPP's reading of bit 0x08); with `$inv`,
/// the number in a print value.
fn intelligent_contrast_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let v = arg(args, 0);
    if arg(args, 1).is_true() {
        string_use(env, &v, "$val", "pattern match (m//)")?;
        let bytes = v.to_bytes().into_owned();
        let m = match regex::find_at(br"(0x[0-9a-f]+)", "i", &bytes, 0)? {
            Some(m) => m,
            None => {
                string_use(env, &v, "$val", "pattern match (m//)")?;
                match regex::find_at(br"(\d+)", "", &bytes, 0)? {
                    Some(m) => m,
                    None => return Ok(Scalar::Undef),
                }
            }
        };
        let (a, b) = m.groups[0].expect("group 1 always takes part");
        return Ok(Scalar::Str(bytes[a..b].to_vec()));
    }
    numeric_use(env, &v, "$val", "bitwise and (&)")?;
    let format: &[u8] = if v.bit_and(&Scalar::Int(0x08)).is_true() {
        b"On (0x%.2x)"
    } else {
        string_use(env, &v, "$val", "sprintf")?;
        b"Off (0x%.2x)"
    };
    Ok(Scalar::Str(perl::sprintf(format, &[v])?))
}

/// Canon::AFConfig AFConfigTool PrintConv OTHER sub: `'Case ' . shift`.
fn af_config_tool_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let v = arg(args, 0);
    string_use(env, &v, "shift()", "concatenation (.) or string")?;
    Ok(Scalar::from("Case ").concat(&v))
}

const CANON_PM: &str = "Image/ExifTool/Canon.pm";

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon(CANON_PM, 1170),
        port: other_shift,
    },
    CodePort {
        code: CodeKey::Anon(CANON_PM, 2683),
        port: other_shift,
    },
    CodePort {
        code: CodeKey::Anon(CANON_PM, 6620),
        port: intelligent_contrast_other,
    },
    CodePort {
        code: CodeKey::Anon(CANON_PM, 9331),
        port: af_config_tool_other,
    },
    CodePort {
        code: CodeKey::Anon(CANON_PM, 9341),
        port: other_shift,
    },
    CodePort {
        code: CodeKey::Anon(CANON_PM, 9351),
        port: other_shift,
    },
    CodePort {
        code: CodeKey::Anon(CANON_PM, 9358),
        port: other_shift,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Canon::SwapWords"),
        port: crate::canon::swap_words,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::CanonCustom::ConvertPfn"),
        port: crate::canoncustom::convert_pfn,
    },
];
