//! Hand-ported table code from APP12.pm, GPS.pm, XMP.pm, IPTC.pm, ICC_Profile.pm, Photoshop.pm,
//! MPF.pm and PLUS.pm tables, and their Composite tags.

use crate::exiftool::is_float;
use crate::expr::binding::{array_var, scalar_var};
use crate::expr::port::{group, grps_from_val0, numeric_use, reader_call, string_use};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{perl_warn, Context, EvalEnv, EvalSite};
use crate::perl::{lc, length, split_awk, uc, unpack_scalar, PerlError, Scalar};
use crate::reader::hget;
use crate::regex;

use super::exif::other_for_writing;

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/^[A-Za-z ]*//;$val",
        port: app12_f_number_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val=~tr/-/x/;$val",
        port: app12_image_size_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"$val =~ tr/ /./; $val",
        port: gps_version_id_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: "$val =~ s{http://ns.useplus.org/ldf/vocab/}{}; $val",
        port: plus_vocab_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val =~ s/px$//; $val",
        port: svg_size_value_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            if ($val eq 'ModdXML' and $$self{FILE_TYPE} eq 'XMP') {
                $self->OverrideFileType('MODD');
            }
            return $val;
        ",
        port: xml_file_type_raw_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"$val =~ s/\0+$//; $val",
        port: gps_date_stamp_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            foreach (0,2) {
                next unless defined $val[$_] and IsFloat($val[$_]) and defined $val[$_+1];
                return $val[$_+1] ? -abs($val[$_]) : $val[$_];
            }
            return undef;
        ",
        port: gps_altitude_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            foreach (0,2) {
                next unless defined $val[$_] and IsFloat($val[$_]);
                next unless defined $prt[$_+1] and $prt[$_+1] =~ /Sea/;
                return((int($val[$_]*10)/10) . ' m ' . $prt[$_+1]);
            }
            $val = int($val * 10) / 10;
            return(($val =~ s/^-// ? "$val m Below" : "$val m Above") . " Sea Level");
        "#,
        port: gps_altitude_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            IsFloat($val[0]) and return $val[0] < 0 ? "S" : "N";
            $val[0] =~ /^.*([NS])/;
            return $1;
        "#,
        port: xmp_latitude_ref_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
            IsFloat($val[0]) and return $val[0] < 0 ? "W" : "E";
            $val[0] =~ /^.*([EW])/;
            return $1;
        "#,
        port: xmp_longitude_ref_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"
            if (ref $val[5] eq 'HASH') {
                # copy structure fields into value array
                my $i = 0;
                $val[$i++] = $val[5]{$_} foreach qw(Fired Return Mode Function RedEyeMode);
            }
            return((($val[0] and lc($val[0]) eq 'true') ? 0x01 : 0) |
                   (($val[1] || 0) << 1) |
                   (($val[2] || 0) << 3) |
                   (($val[3] and lc($val[3]) eq 'true') ? 0x20 : 0) |
                   (($val[4] and lc($val[4]) eq 'true') ? 0x40 : 0));
        ",
        port: xmp_flash_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            $val =~ s[\s*(\d+):\s*(\d+):\s*(\d+):\s*(\S*)]
                     [Tagged:$1, ColorClass:$2, Rating:$3, FrameNum:$4];
            return $val;
        ",
        port: prefs_print_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"my $img=substr($val,0x1c); $self->ValidateImage(\$img,$tag)",
        port: photoshop_thumbnail_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/\0.*//; $val",
        port: icc_text_value_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r"$val=~s/\0.*//; length $val > 128 ? \$val : $val",
        port: icc_char_target_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            my @v = split ' ', $val;
            ($v[1] & 0x01 ? "Transparency, " : "Reflective, ") .
            ($v[1] & 0x02 ? "Matte, " : "Glossy, ") .
            ($v[1] & 0x04 ? "Negative, " : "Positive, ") .
            ($v[1] & 0x08 ? "B&W" : "Color");
        "#,
        port: icc_device_attributes_print_conv,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            require Image::ExifTool::MPF;
            @grps = $self->GetGroup($$val{0});  # set groups from input tag
            Image::ExifTool::MPF::ExtractMPImages($self);
        ",
        port: mp_image_raw_conv,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/GPS.pm", 27),
        port: other_for_writing,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/GPS.pm", 41),
        port: other_for_writing,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/GPS.pm", 109),
        port: other_for_writing,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::IPTC::PrintCodedCharset"),
        port: print_coded_charset,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::XMP::ConvertRationalList"),
        port: convert_rational_list,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/XMP.pm", 2635),
        port: xmp_approximate_focus_distance_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Photoshop.pm", 231),
        port: photoshop_url_list_value_conv,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/PLUS.pm", 116),
        port: media_matrix_other,
    },
];

fn var(env: &mut EvalEnv, name: &str) -> Scalar {
    scalar_var(&mut env.vars, name)
        .unwrap_or_else(|| panic!("site without ${name}"))
        .clone()
}

fn set_var(env: &mut EvalEnv, name: &str, value: Scalar) {
    *scalar_var(&mut env.vars, name).unwrap_or_else(|| panic!("site without ${name}")) = value;
}

fn list(env: &mut EvalEnv, name: &str) -> Vec<Scalar> {
    array_var(&mut env.vars, name)
        .unwrap_or_else(|| panic!("site without @{name}"))
        .clone()
}

/// `$val =~ s/PATTERN//; $val`: the substitution on the site's `$val`.
fn strip_val(env: &mut EvalEnv, pattern: &[u8]) -> Result<Scalar, PerlError> {
    let val = var(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let (out, n) =
        crate::expr::port::substitute(pattern, "", false, &val.to_bytes(), &mut |_, _| {
            Ok(Vec::new())
        })?;
    if n == 0 {
        return Ok(val);
    }
    set_var(env, "val", Scalar::Str(out.clone()));
    Ok(Scalar::Str(out))
}

/// `IsFloat($val[$i])`, which changes the element in place when it has a
/// comma for the decimal point.
fn is_float_elem(env: &mut EvalEnv, name: &str, i: usize) -> Result<(bool, Scalar), PerlError> {
    let mut x = list(env, name).get(i).cloned().unwrap_or_default();
    let before = x.to_bytes().into_owned();
    let f = is_float(env, &mut x)?;
    if x.to_bytes().as_ref() != before.as_slice() {
        array_var(&mut env.vars, name).expect("site has the array")[i] = x.clone();
    }
    Ok((f, x))
}

/// APP12::PictureInfo FNumber ValueConv: `$val=~s/^[A-Za-z ]*//;$val`.
fn app12_f_number_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    strip_val(env, b"^[A-Za-z ]*")
}

/// APP12::PictureInfo ImageSize PrintConv: `$val=~tr/-/x/;$val`.
fn app12_image_size_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    translate_val(env, b'-', b'x')
}

/// XMP::SVG width and height ValueConv: `$val =~ s/px$//; $val`.
fn svg_size_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    strip_val(env, b"px$")
}

/// PLIST::Main XMLFileType RawConv: recognize MODD files by their content.
fn xml_file_type_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = var(env, "val");
    let file_type = env.reader.member(b"FILE_TYPE").unwrap_or_default();
    if val.to_bytes().as_ref() == b"ModdXML" && file_type.to_bytes().as_ref() == b"XMP" {
        let args = [Scalar::from("MODD")];
        reader_call(env, "Image::ExifTool::OverrideFileType", &args)?;
    }
    Ok(val)
}

/// GPS::Main GPSVersionID PrintConv: `$val =~ tr/ /./; $val`.
fn gps_version_id_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    translate_val(env, b' ', b'.')
}

/// `%plusVocab`'s ValueConv: a PLUS::XMP value without its vocabulary's URL.
fn plus_vocab_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    strip_val(env, b"http://ns.useplus.org/ldf/vocab/")
}

/// `%mediaMatrix`'s OTHER sub: a PLUS Media Summary Code with descriptions of
/// its parts.
///
/// ```perl
/// my ($val, $inv, $conv) = @_;
/// $val = uc $val; # convert to upper case
/// if ($inv) {
///     ...
/// } elsif ($val =~ /^\|PLUS\|(.*?)\|(.*?)\|(.*)/s) {
///     # add human-readable descriptions
///     my ($ver,$num,$code) = ($1,$2,$3);
///     $ver .= " (LDF Version $1.$2)" if $ver =~ /V0*(\d+)(\d{2})$/;
///     $num .= " ($1 Media Usages:)" if $num =~ /U0*(\d+)/;
///     $code =~ tr/0-9A-Z|//dc;    # remove extraneous characters
///     $val = "PLUS $ver $num";
///     while ($code =~ /(\d[A-Z]{3})/g) {
///         my $mmid = $1;
///         if (defined $$conv{$mmid}) {
///             $val .= " $mmid ($$conv{$mmid})";
///         } elsif ($mmid =~ /^1I([A-Z])([A-Z])/) {    # decode Usage Item count
///             my $n = (ord($1)-65) * 26 + ord($2)-65 + 1;
///             # (add a separator before each new Media Usage Code)
///             $val .= "; $mmid ($n Usage Items:)";
///         } elsif ($mmid =~ /^1UN([A-Z])/) {          # decode Usage Number
///             $val .= " (Usage Number $1)";
///         } else {
///             $val .= " $mmid";
///         }
///     }
/// }
/// return $val;
/// ```
fn media_matrix_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let (val, conv) = (&args[0], &args[2]);
    string_use(env, val, "$val", "uc")?;
    if args[1].is_true() {
        return Err(PerlError::Unsupported("inverse conversion".into()));
    }
    let val = uc(val);
    let text = val.to_bytes();
    let Some(m) = regex::find_at(br"^\|PLUS\|(.*?)\|(.*?)\|(.*)", "s", &text, 0)? else {
        return Ok(val);
    };
    let part = |n| group(&text, &m, n).to_bytes().into_owned();
    let (mut ver, mut num, mut code) = (part(1), part(2), part(3));
    if let Some(m) = regex::find_at(br"V0*(\d+)(\d{2})$", "", &ver, 0)? {
        let (major, minor) = (group(&ver, &m, 1), group(&ver, &m, 2));
        let digits = [&major.to_bytes()[..], b".", &minor.to_bytes()].concat();
        ver.extend([b" (LDF Version ", &digits[..], b")"].concat());
    }
    if let Some(m) = regex::find_at(br"U0*(\d+)", "", &num, 0)? {
        let count = group(&num, &m, 1);
        num.extend([b" (", &count.to_bytes()[..], b" Media Usages:)"].concat());
    }
    code.retain(|b| matches!(b, b'0'..=b'9' | b'A'..=b'Z' | b'|'));
    let mut out = [b"PLUS ", &ver[..], b" ", &num].concat();
    for m in regex::find_all(br"(\d[A-Z]{3})", "", &code)? {
        let mmid = &code[m.start..m.end];
        let description = hget(conv, mmid);
        if description.is_defined() {
            out.extend([b" ", mmid, b" (", &description.to_bytes(), b")"].concat());
        } else if mmid.starts_with(b"1I") {
            let n = i64::from(mmid[2] - 65) * 26 + i64::from(mmid[3] - 65) + 1;
            let n = n.to_string();
            out.extend([b"; ", mmid, b" (", n.as_bytes(), b" Usage Items:)"].concat());
        } else if mmid.starts_with(b"1UN") {
            out.extend([b" (Usage Number ", &mmid[3..], b")"].concat());
        } else {
            out.extend([b" ", mmid].concat());
        }
    }
    Ok(Scalar::Str(out))
}

/// `$val =~ tr/FROM/TO/; $val`: one character on the site's `$val`.
fn translate_val(env: &mut EvalEnv, from: u8, to: u8) -> Result<Scalar, PerlError> {
    let val = var(env, "val");
    string_use(env, &val, "$val", "transliteration (tr///)")?;
    if !val.is_defined() {
        return Ok(val);
    }
    let out: Vec<u8> = val
        .to_bytes()
        .iter()
        .map(|&b| if b == from { to } else { b })
        .collect();
    set_var(env, "val", Scalar::Str(out.clone()));
    Ok(Scalar::Str(out))
}

/// GPS::Main GPSDateStamp RawConv: `$val =~ s/\0+$//; $val`.
fn gps_date_stamp_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    strip_val(env, br"\0+$")
}

/// GPS::Composite GPSAltitude ValueConv: the first of GPS:GPSAltitude and
/// XMP:GPSAltitude that is a number and has its reference, negative below
/// sea level.
fn gps_altitude_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    for i in [0, 2] {
        if !list(env, "val").get(i).is_some_and(Scalar::is_defined) {
            continue;
        }
        let (float, x) = is_float_elem(env, "val", i)?;
        if !float {
            continue;
        }
        let r = list(env, "val").get(i + 1).cloned().unwrap_or_default();
        if !r.is_defined() {
            continue;
        }
        return Ok(if r.is_true() { x.abs().neg() } else { x });
    }
    Ok(Scalar::Undef)
}

/// GPS::Composite GPSAltitude PrintConv: the altitude to a tenth of a meter
/// with its reference's printed value, or "Above/Below Sea Level".
fn gps_altitude_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    for i in [0, 2] {
        if !list(env, "val").get(i).is_some_and(Scalar::is_defined) {
            continue;
        }
        let (float, x) = is_float_elem(env, "val", i)?;
        if !float {
            continue;
        }
        let p = list(env, "prt").get(i + 1).cloned().unwrap_or_default();
        if !p.is_defined() || regex::find_at(b"Sea", "", &p.to_bytes(), 0)?.is_none() {
            continue;
        }
        let v = x.mul(&Scalar::Int(10)).int().div(&Scalar::Int(10))?;
        return Ok(Scalar::Str(
            [v.to_bytes().as_ref(), b" m ", &p.to_bytes()].concat(),
        ));
    }
    altitude_print_conv(env)
}

/// The statements at the end of [`gps_altitude_print_conv`], which are all of
/// the OpenEXR::Main altitude PrintConv.
pub(super) fn altitude_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = var(env, "val");
    numeric_use(env, &val, "$val", "multiplication (*)")?;
    let mut val = val.mul(&Scalar::Int(10)).int().div(&Scalar::Int(10))?;
    let (out, below) =
        crate::expr::port::substitute(b"^-", "", false, &val.to_bytes(), &mut |_, _| {
            Ok(Vec::new())
        })?;
    if below > 0 {
        val = Scalar::Str(out);
    }
    set_var(env, "val", val.clone());
    let side: &[u8] = if below > 0 { b" m Below" } else { b" m Above" };
    Ok(Scalar::Str(
        [val.to_bytes().as_ref(), side, b" Sea Level"].concat(),
    ))
}

/// XMP::Composite GPSLatitudeRef/GPSLongitudeRef (and the GPSDest ones,
/// which have the same text) ValueConv: the reference from the sign of a
/// numeric coordinate, else the last of `refs` in its text.
fn xmp_ref_value_conv(
    env: &mut EvalEnv,
    negative: &str,
    positive: &str,
    pattern: &[u8],
) -> Result<Scalar, PerlError> {
    let (float, x) = is_float_elem(env, "val", 0)?;
    if float {
        return Ok(Scalar::from(if x.num_lt(&Scalar::Int(0)) {
            negative
        } else {
            positive
        }));
    }
    string_use(env, &x, "$val[0]", "pattern match (m//)")?;
    let text = x.to_bytes();
    match regex::find_at(pattern, "", &text, 0)? {
        Some(m) => Ok(group(&text, &m, 1)),
        None => Ok(env.reader.outer_capture()),
    }
}

fn xmp_latitude_ref_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    xmp_ref_value_conv(env, "S", "N", b"^.*([NS])")
}

fn xmp_longitude_ref_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    xmp_ref_value_conv(env, "W", "E", b"^.*([EW])")
}

/// XMP::Composite Flash ValueConv: the EXIF Flash bits from the XMP flash
/// fields (or the XMP:Flash structure).
fn xmp_flash_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut vals = list(env, "val");
    if let Some(Scalar::HashRef(h)) = vals.get(5).cloned() {
        // copy structure fields into value array
        for (i, field) in ["Fired", "Return", "Mode", "Function", "RedEyeMode"]
            .iter()
            .enumerate()
        {
            vals[i] = h
                .borrow()
                .get(field.as_bytes())
                .cloned()
                .unwrap_or_default();
        }
        *array_var(&mut env.vars, "val").expect("site has @val") = vals.clone();
    }
    let get = |i: usize| vals.get(i).cloned().unwrap_or_default();
    let is_true_word = |v: Scalar| v.is_true() && lc(&v).to_bytes().as_ref() == b"true";
    let flag = |v: Scalar, bit: i64| Scalar::Int(if is_true_word(v) { bit } else { 0 });
    let field = |env: &mut EvalEnv, v: Scalar, shift: i64| -> Result<Scalar, PerlError> {
        let v = if v.is_true() { v } else { Scalar::Int(0) };
        numeric_use(env, &v, "", "left bitshift (<<)")?;
        Ok(v.shift_left(&Scalar::Int(shift)))
    };
    let ret = field(env, get(1), 1)?;
    let mode = field(env, get(2), 3)?;
    Ok(flag(get(0), 0x01)
        .bit_or(&ret)
        .bit_or(&mode)
        .bit_or(&flag(get(3), 0x20))
        .bit_or(&flag(get(4), 0x40)))
}

/// PhotoMechanic::XMP and IPTC::ApplicationRecord Prefs PrintConv (the
/// same text in both tables).
fn prefs_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = var(env, "val");
    string_use(env, &val, "$val", "substitution (s///)")?;
    let (out, n) = crate::expr::port::substitute(
        br"\s*(\d+):\s*(\d+):\s*(\d+):\s*(\S*)",
        "",
        false,
        &val.to_bytes(),
        &mut |s, m| {
            let g = |n| group(s, m, n).to_bytes().into_owned();
            Ok([
                b"Tagged:".as_slice(),
                &g(1),
                b", ColorClass:",
                &g(2),
                b", Rating:",
                &g(3),
                b", FrameNum:",
                &g(4),
            ]
            .concat())
        },
    )?;
    if n == 0 {
        return Ok(val);
    }
    set_var(env, "val", Scalar::Str(out.clone()));
    Ok(Scalar::Str(out))
}

/// Photoshop::Main PhotoshopThumbnail/PhotoshopBGRThumbnail RawConv (from
/// `%thumbnailInfo`): the JPEG after the 28-byte header, validated.
fn photoshop_thumbnail_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = var(env, "val");
    if !val.is_defined() {
        return Err(PerlError::Unsupported(
            "substr of an undefined thumbnail".into(),
        ));
    }
    let bytes = val.to_bytes().into_owned();
    let img = if bytes.len() < 0x1c {
        perl_warn(env, "substr outside of string")?;
        Scalar::Undef
    } else {
        Scalar::Str(bytes[0x1c..].to_vec())
    };
    let tag = var(env, "tag");
    let mut r = env.reader.call(
        "Image::ExifTool::ValidateImage",
        &[Scalar::new_scalar_ref(img), tag],
        Context::Scalar,
    )?;
    Ok(if r.is_empty() {
        Scalar::Undef
    } else {
        r.swap_remove(0)
    })
}

/// ICC_Profile::Main ProfileCopyright (and the other text tags) ValueConv:
/// `$val=~s/\0.*//; $val`.
fn icc_text_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    strip_val(env, br"\0.*")
}

/// ICC_Profile::Main CharTarget ValueConv: the text up to the first null,
/// as binary data (a reference) when it is longer than 128 bytes.
fn icc_char_target_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = strip_val(env, br"\0.*")?;
    let len = length(&val);
    numeric_use(env, &len, "length($val)", "numeric gt (>)")?;
    Ok(if len.num_gt(&Scalar::Int(128)) {
        Scalar::new_scalar_ref(val)
    } else {
        val
    })
}

/// ICC_Profile::Header DeviceAttributes PrintConv: the four attribute bits
/// of the second word.
fn icc_device_attributes_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = var(env, "val");
    string_use(env, &val, "$val", "split")?;
    let v1 = split_awk(&val, 0).get(1).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for (bit, yes, no) in [
        (0x01, "Transparency, ", "Reflective, "),
        (0x02, "Matte, ", "Glossy, "),
        (0x04, "Negative, ", "Positive, "),
        (0x08, "B&W", "Color"),
    ] {
        numeric_use(env, &v1, "$v[1]", "bitwise and (&)")?;
        let set = v1.bit_and(&Scalar::Int(bit)).is_true();
        out.extend_from_slice(if set { yes } else { no }.as_bytes());
    }
    Ok(Scalar::Str(out))
}

/// `\&PrintCodedCharset`, IPTC::EnvelopeRecord CodedCharacterSet PrintConv.
fn print_coded_charset(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    crate::iptc::print_coded_charset(env, &args[0])
}

/// `\&ConvertRationalList`, XMP::aux LensInfo ValueConv.
fn convert_rational_list(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    crate::xmp::convert_rational_list(env, &args[0])
}

/// XMP::aux ApproximateFocusDistance PrintConv OTHER sub:
///
/// ```perl
/// my ($val, $inv) = @_;
/// return $val eq 'infinity' ? 4294967295 : $val if $inv;
/// return $val eq 4294967295 ? 'infinity' : $val;
/// ```
fn xmp_approximate_focus_distance_other(
    env: &mut EvalEnv,
    args: &[Scalar],
) -> Result<Scalar, PerlError> {
    let val = &args[0];
    let inv = args.get(1).cloned().unwrap_or_default();
    string_use(env, val, "$val", "string eq")?;
    if inv.is_true() {
        return Ok(if val.to_bytes().as_ref() == b"infinity" {
            Scalar::Int(4294967295)
        } else {
            val.clone()
        });
    }
    Ok(if val.to_bytes().as_ref() == b"4294967295" {
        Scalar::from("infinity")
    } else {
        val.clone()
    })
}

/// Photoshop::Main URL_List ValueConv, an anonymous sub: the UTF-16 URLs of
/// the list, decoded.
///
/// ```perl
/// my ($val, $et) = @_;
/// return '<err>' if length($val) < 4;
/// my $num = unpack('N', $val);
/// my ($i, @vals);
/// my $pos = 4;
/// for ($i=0; $i<$num; ++$i) {
///     $pos += 8;  # (skip word and ID)
///     last if length($val) < $pos + 4;
///     my $len = unpack("x${pos}N", $val) * 2;
///     last if length($val) < $pos + 4 + $len;
///     push @vals, $et->Decode(substr($val,$pos+4,$len), 'UTF16', 'MM');
///     $pos += 4 + $len;
/// }
/// return \@vals;
/// ```
fn photoshop_url_list_value_conv(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = &args[0];
    if !val.is_defined() {
        perl_warn(
            env,
            "Use of uninitialized value length($val) in numeric lt (<)",
        )?;
        return Ok(Scalar::from("<err>"));
    }
    let bytes = val.to_bytes().into_owned();
    let len = bytes.len() as i64;
    if len < 4 {
        return Ok(Scalar::from("<err>"));
    }
    let num = unpack_scalar(b"N", &bytes)?.to_iv();
    let mut vals = Vec::new();
    let mut pos: i64 = 4;
    let mut i = 0;
    while i < num {
        pos += 8; // (skip word and ID)
        if len < pos + 4 {
            break;
        }
        let n = unpack_scalar(format!("x{pos}N").as_bytes(), &bytes)?.to_iv() * 2;
        if len < pos + 4 + n {
            break;
        }
        let start = (pos + 4) as usize;
        let args = [
            Scalar::Str(bytes[start..start + n as usize].to_vec()),
            Scalar::from("UTF16"),
            Scalar::from("MM"),
        ];
        vals.extend(
            env.reader
                .call("Image::ExifTool::Decode", &args, Context::List)?,
        );
        pos += 4 + n;
        i += 1;
    }
    Ok(Scalar::new_array(vals))
}

/// MPF.pm Composite MPImage RawConv: every MPF image as a Composite tag,
/// with the groups of the MPImageStart tag (`require Image::ExifTool::MPF`
/// is a no-op here: the table is MPF.pm's own, so the module is loaded).
fn mp_image_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    grps_from_val0(env)?;
    reader_call(env, "Image::ExifTool::MPF::ExtractMPImages", &[])
}
