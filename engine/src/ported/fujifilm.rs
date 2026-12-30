//! Hand-ported table code from FujiFilm.pm's tables, in source order.

use crate::expr::port::{group, numeric_use, string_use, substitute, tr_one};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::regex;

use super::exif::{get, put};
use super::olympus::split_val;
use super::sony::{pass_through, reading};

/// FujiFilm::Main InternalSerialNumber PrintConv: the hex digits as text and
/// the date of manufacture with separators.
fn internal_serial_number_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes().into_owned();
    let found = regex::find_at(
        br"^(.*?\s*)([0-9a-fA-F]*)(\d{2})(\d{2})(\d{2})(.{12})\s*\0*$",
        "s",
        &text,
        0,
    )?;
    if let Some(m) = found {
        let g = |n| group(&text, &m, n);
        let (month, day) = (g(4).to_iv(), g(5).to_iv());
        if (1..=12).contains(&month) && (1..=31).contains(&day) {
            let year = g(3).to_iv();
            let yr = year + if year < 70 { 2000 } else { 1900 };
            let sn = perl::pack(b"H*", &[g(2)])?;
            return Ok(Scalar::Str(
                [
                    &g(1).to_bytes()[..],
                    &sn,
                    format!(" {yr}:").as_bytes(),
                    &g(4).to_bytes(),
                    b":",
                    &g(5).to_bytes(),
                    b" ",
                    &g(6).to_bytes(),
                ]
                .concat(),
            ));
        }
    }
    // handle a couple of models which use a slightly different format
    string_use(env, &val, "$val", "substitution (s///)")?;
    let (text, n) = substitute(br"\b(592D(3[0-9])+)", "", false, &text, &mut |s, m| {
        Ok([&perl::pack(b"H*", &[group(s, m, 1)])?[..], b" "].concat())
    })?;
    if n > 0 {
        put(env, "val", Scalar::Str(text));
    }
    Ok(get(env, "val"))
}

/// FujiFilm::Main ShadowTone and HighlightTone PrintConv OTHER sub.
fn tone_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    numeric_use(env, &val, "$val", "negation (-)")?;
    val.neg().div(&Scalar::Int(16))
}

/// FujiFilm::Main FlickerReduction PrintConv.
fn flicker_reduction_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "right bitshift (>>)")?;
    let mode = val.shift_right(&Scalar::Int(8)).bit_and(&Scalar::Int(0x0f));
    let on = if mode.num_eq(&Scalar::Int(1)) {
        "On"
    } else {
        "Off"
    };
    numeric_use(env, &val, "$val", "sprintf")?;
    Ok(Scalar::Str(perl::sprintf(
        b"%s (0x%.4x)",
        &[Scalar::from(on), val],
    )?))
}

/// FujiFilm::FocusSettings AFAreaZoneSize PrintConv OTHER sub.
fn af_area_zone_size_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    numeric_use(env, &val, "$val", "bitwise and (&)")?;
    let (w, h) = (
        val.bit_and(&Scalar::Int(0x0f)),
        val.shift_right(&Scalar::Int(5)),
    );
    Ok(w.concat(&Scalar::from(" x ")).concat(&h))
}

/// FujiFilm::AFCSettings AF-CSetting PrintConv OTHER sub.
fn af_c_setting_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    numeric_use(env, &val, "$val", "sprintf")?;
    Ok(Scalar::Str(perl::sprintf(
        b"Set 6 (custom 0x%.3x)",
        &[val],
    )?))
}

/// FujiFilm::DriveSettings DriveSpeed PrintConv OTHER sub.
fn drive_speed_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let val = reading(args)?;
    string_use(env, &val, "$val", "concatenation (.) or string")?;
    Ok(val.concat(&Scalar::from(" fps")))
}

/// `my @v=reverse split(" ",$val);"@v"` in FujiFilm::RAF: width first.
fn width_first(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = split_val(env)?;
    v.reverse();
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// `$val=~tr/ /x/; $val` in FujiFilm::RAF.
fn size_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b' ', b'x')?;
    put(env, "val", val.clone());
    Ok(val)
}

/// FujiFilm::RAF RawImageAspectRatio PrintConv.
fn aspect_ratio_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut val = get(env, "val");
    tr_one(env, &mut val, "$val", b' ', b':')?;
    put(env, "val", val.clone());
    Ok(val)
}

/// The RawImageSize ValueConvs' doubled and halved numbers. A value of one
/// number, which Perl fills up with a warning, is Unsupported.
fn stretch(mut v: Vec<Scalar>, double: usize, halve: usize) -> Result<Vec<Scalar>, PerlError> {
    let two = Scalar::Int(2);
    if v.len() < 2 {
        return Err(PerlError::Unsupported("RawImageSize of one number".into()));
    }
    v[double] = v[double].mul(&two);
    v[halve] = v[halve].div(&two)?;
    Ok(v)
}

/// FujiFilm::RAF RawImageSize ValueConv of the FinePix S2 Pro.
fn s2_pro_raw_image_size(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = stretch(split_val(env)?, 0, 1)?;
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// FujiFilm::RAF RawImageSize ValueConv: width first, adjusted for the layout.
fn raw_image_size(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut v = split_val(env)?;
    v.reverse();
    let layout = env.reader.member(b"FujiLayout").unwrap_or_default();
    if layout.is_true() {
        v = stretch(v, 1, 0)?;
    }
    Ok(perl::join(&Scalar::from(" "), &v))
}

/// FujiFilm::RAF FujiLayout RawConv.
fn fuji_layout_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let v = split_val(env)?.into_iter().next().unwrap_or_default();
    numeric_use(env, &v, "$v", "bitwise and (&)")?;
    let layout = v.bit_and(&Scalar::Int(0x80)).is_true();
    env.reader
        .set_member(b"FujiLayout", Scalar::Int(layout.into()));
    Ok(get(env, "val"))
}

/// FujiFilm::RAF XTransLayout PrintConv: the rows of six colors.
fn x_trans_layout_print_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "transliteration (tr///)")?;
    string_use(env, &val, "$val", "pattern match (m//)")?;
    if !val.is_defined() {
        return Ok(Scalar::from(""));
    }
    let colors: Vec<u8> = val
        .to_bytes()
        .iter()
        .filter(|&&c| c != b' ')
        .map(|&c| match c {
            b'0' => b'R',
            b'1' => b'G',
            b'2' => b'B',
            c => c,
        })
        .collect();
    put(env, "val", Scalar::Str(colors.clone()));
    // (`.` matches any byte but a newline, and int8u values have none)
    let rows: Vec<&[u8]> = colors.chunks_exact(6).collect();
    Ok(Scalar::Str(rows.join(&b' ')))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            if ($val =~ /^(.*?\s*)([0-9a-fA-F]*)(\d{2})(\d{2})(\d{2})(.{12})\s*\0*$/s
                and $4 >= 1 and $4 <= 12 and $5 >= 1 and $5 <= 31)
            {
                my $yr = $3 + ($3 < 70 ? 2000 : 1900);
                my $sn = pack 'H*', $2;
                return "$1$sn $yr:$4:$5 $6";
            } else {
                # handle a couple of models which use a slightly different format
                $val =~ s/\b(592D(3[0-9])+)/pack("H*",$1).' '/e;
            }
            return $val;
        "#,
        port: internal_serial_number_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r"
            my $on = ((($val >> 8) & 0x0f) == 1) ? 'On' : 'Off';
            return sprintf('%s (0x%.4x)', $on, $val);
        ",
        port: flicker_reduction_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"my @v=reverse split(" ",$val);"@v""#,
        port: width_first,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~tr/ /x/; $val",
        port: size_print_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: "$val=~tr/ /:/; $val",
        port: aspect_ratio_print_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
                my @v=split(" ",$val);
                $v[0]*=2, $v[1]/=2;
                return "@v";
            "#,
        port: s2_pro_raw_image_size,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"
                my @v=reverse split(" ",$val);
                $$self{FujiLayout} and $v[0]/=2, $v[1]*=2;
                return "@v";
            "#,
        port: raw_image_size,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            my ($v) = split ' ', $val;
            $$self{FujiLayout} = $v & 0x80 ? 1 : 0;
            return $val;
        ",
        port: fuji_layout_raw_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"$val =~ tr/012 /RGB/d; join " ", $val =~ /....../g"#,
        port: x_trans_layout_print_conv,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    // FujiFilm::Main ShadowTone
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/FujiFilm.pm", 444),
        port: tone_other,
    },
    // FujiFilm::Main HighlightTone
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/FujiFilm.pm", 465),
        port: tone_other,
    },
    // FujiFilm::FocusSettings AFAreaPointSize
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/FujiFilm.pm", 1089),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/FujiFilm.pm", 1098),
        port: af_area_zone_size_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/FujiFilm.pm", 1132),
        port: af_c_setting_other,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/FujiFilm.pm", 1181),
        port: drive_speed_other,
    },
];
