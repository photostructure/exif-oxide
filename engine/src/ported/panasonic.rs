//! Hand-ported table code from Panasonic.pm's tables and Composite tags, in
//! source order.

use crate::exiftool::require_module;
use crate::expr::port::{arg, group, numeric_use, string_use, subst_literal, substitute};
use crate::expr::registry::{CodeKey, CodePort, HandPort};
use crate::expr::{EvalEnv, EvalSite};
use crate::perl::{self, PerlError, Scalar};
use crate::reader::{hget, package_var};
use crate::regex;

use super::exif::{get, matches};
use super::sony::pass_through;

/// `%leicaLensTypes` OTHER sub: the lens for the ID without the frame
/// selector bits.
fn leica_lens_types_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    if arg(args, 1).is_true() {
        return Ok(Scalar::Undef);
    }
    let mut val = arg(args, 0);
    if subst_literal(env, &mut val, "$val", b" .*", "", false, b"")? == 0 {
        return Ok(Scalar::Undef);
    }
    Ok(hget(&arg(args, 2), &val.to_bytes()))
}

/// Panasonic::Main TimeSincePowerOn PrintConv sub: "[DD days ]HH:MM:SS.ss".
fn time_since_power_on(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = arg(args, 0);
    numeric_use(env, &val, "$val", "numeric ge (>=)")?;
    let ge = |a: &Scalar, b: &Scalar| a.num_cmp(b).is_some_and(|o| o.is_ge());
    let mut out = Vec::new();
    let day = Scalar::Int(24 * 3600);
    if ge(&val, &day) {
        let d = val.div(&day)?.int();
        out.extend_from_slice(&d.to_bytes());
        out.extend_from_slice(b" days ");
        val = val.sub(&d.mul(&day));
    }
    let hour = Scalar::Int(3600);
    let mut h = val.div(&hour)?.int();
    val = val.sub(&h.mul(&hour));
    let minute = Scalar::Int(60);
    let mut m = val.div(&minute)?.int();
    val = val.sub(&m.mul(&minute));
    let mut ss = perl::sprintf(b"%05.2f", &[val])?;
    if ge(&Scalar::Str(ss.clone()), &minute) {
        ss = b"00.00".to_vec();
        m = m.add(&Scalar::Int(1));
        if ge(&m, &minute) {
            m = m.sub(&minute);
            h = h.add(&Scalar::Int(1));
        }
    }
    out.extend(perl::sprintf(b"%.2d:%.2d:%s", &[h, m, Scalar::Str(ss)])?);
    Ok(Scalar::Str(out))
}

/// Panasonic::Main AFPointPosition PrintConv.
fn af_point_position(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "string eq")?;
    if val.to_bytes().as_ref() == b"16777216 16777216" {
        return Ok(Scalar::from("none"));
    }
    if matches(env, &val, "$val", br"^4194303\.9")? {
        return Ok(Scalar::from("n/a"));
    }
    string_use(env, &val, "$val", "split")?;
    let a = perl::split_awk(&val, 0);
    if a.len() != 2 {
        return Err(PerlError::Unsupported(
            "AFPointPosition without 2 values (Perl warns of the missing or redundant argument)"
                .into(),
        ));
    }
    for x in &a {
        numeric_use(env, x, "", "sprintf")?;
    }
    Ok(Scalar::Str(perl::sprintf(b"%.2g %.2g", &a)?))
}

/// Panasonic::Main LensTypeModel RawConv.
fn lens_type_model_raw_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if !val.is_true() {
        return Ok(Scalar::Undef);
    }
    require_module("Image::ExifTool::Olympus")?; // (to load Composite LensID)
    Ok(val)
}

/// Panasonic::Main LensTypeModel ValueConv.
fn lens_type_model_value_conv(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    numeric_use(env, &val, "$val", "sprintf")?;
    let hex = perl::sprintf(b"%.4x", &[val])?;
    let (out, _) = substitute(b"(..)(..)", "", false, &hex, &mut |s, m| {
        let g = |n| group(s, m, n).to_bytes().into_owned();
        Ok([&g(2)[..], b" ", &g(1)].concat())
    })?;
    Ok(Scalar::Str(out))
}

/// Panasonic::Main InternalSerialNumber PrintConv.
fn main_serial_number(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    internal_serial_number(env, br"^([A-Z][0-9A-Z]{2})(\d{2})(\d{2})(\d{2})(\d{4})")
}

/// Panasonic::Leica5 InternalSerialNumber PrintConv.
fn leica5_serial_number(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    internal_serial_number(env, br"^(.{3})(\d{2})(\d{2})(\d{2})(\d{4})")
}

/// The two InternalSerialNumber PrintConvs, which differ in their pattern:
/// the date of manufacture with separators.
fn internal_serial_number(env: &mut EvalEnv, pattern: &[u8]) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes().into_owned();
    let Some(m) = regex::find_at(pattern, "", &text, 0)? else {
        return Ok(val);
    };
    let g = |n| group(&text, &m, n);
    let century = if g(2).num_lt(&Scalar::Int(70)) {
        2000
    } else {
        1900
    };
    let yr = g(2).add(&Scalar::Int(century));
    Ok(Scalar::Str(
        [
            &b"("[..],
            &g(1).to_bytes(),
            b") ",
            &yr.to_bytes(),
            b":",
            &g(3).to_bytes(),
            b":",
            &g(4).to_bytes(),
            b" no. ",
            &g(5).to_bytes(),
        ]
        .concat(),
    ))
}

/// Panasonic::Leica6 PreviewImage RawConv.
fn preview_image(env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let val = get(env, "val");
    if matches(env, &val, "$val", b"^Binary")? || matches(env, &val, "$val", br"^\xff\xd8\xff")? {
        return Ok(Scalar::new_scalar_ref(val));
    }
    string_use(env, &val, "$val", "string eq")?;
    if val.to_bytes().as_ref() != b"none" {
        env.reader.set_member(b"PreviewError", Scalar::Int(1));
    }
    Ok(Scalar::Undef)
}

/// Composite AdvancedSceneMode PrintConv OTHER sub: the name for the scene
/// mode and type of any model, or for the shooting mode.
fn advanced_scene_mode_other(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let mut val = arg(args, 0);
    string_use(env, &val, "$val", "substitution (s///)")?;
    // drop model name
    let (text, n) = substitute(br".* (\d+ \d+)", "", false, &val.to_bytes(), &mut |s, m| {
        Ok(group(s, m, 1).to_bytes().into_owned())
    })?;
    if n > 0 {
        val = Scalar::Str(text);
    }
    let name = hget(&arg(args, 2), &val.to_bytes());
    if name.is_true() {
        return Ok(name);
    }
    let v = perl::split_awk(&val, 0);
    string_use(env, &arg(&v, 0), "$v[0]", "hash element")?;
    let shooting_mode = package_var("my %Image::ExifTool::Panasonic::shootingMode")?;
    let prt = hget(&shooting_mode, &arg(&v, 0).to_bytes());
    // AdvancedSceneType=1 for non-automatic modes P,A,S,SCN (ref 19)
    // AdvancedSceneType=5 for automatic mode iA (ref 19)
    if prt.is_true() {
        let kind = arg(&v, 1);
        for (n, suffix) in [
            (1, ""),
            (5, " (intelligent auto)"),
            (7, " (intelligent auto plus)"),
        ] {
            numeric_use(env, &kind, "$v[1]", "numeric eq (==)")?;
            if kind.num_eq(&Scalar::Int(n)) {
                return Ok(prt.concat(&Scalar::from(suffix)));
            }
        }
        string_use(env, &kind, "$v[1]", "concatenation (.) or string")?;
        return Ok(Scalar::Str(
            [&prt.to_bytes()[..], b" (", &kind.to_bytes(), b")"].concat(),
        ));
    }
    Ok(Scalar::Str(
        [&b"Unknown ("[..], &val.to_bytes(), b")"].concat(),
    ))
}

pub(crate) static HAND_PORTS: &[HandPort] = &[
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return $val unless $val=~/^([A-Z][0-9A-Z]{2})(\d{2})(\d{2})(\d{2})(\d{4})/;
            my $yr = $2 + ($2 < 70 ? 2000 : 1900);
            return "($1) $yr:$3:$4 no. $5";
        "#,
        port: main_serial_number,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return 'none' if $val eq '16777216 16777216';
            return 'n/a' if $val =~ /^4194303\.9/;
            my @a = split ' ', $val;
            sprintf("%.2g %.2g",@a);
        "#,
        port: af_point_position,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return undef unless $val;
            require Image::ExifTool::Olympus; # (to load Composite LensID)
            return $val;
        ",
        port: lens_type_model_raw_conv,
    },
    HandPort {
        site: EvalSite::ValueConv,
        text: r#"$_=sprintf("%.4x",$val); s/(..)(..)/$2 $1/; $_"#,
        port: lens_type_model_value_conv,
    },
    HandPort {
        site: EvalSite::PrintConv,
        text: r#"
            return $val unless $val=~/^(.{3})(\d{2})(\d{2})(\d{2})(\d{4})/;
            my $yr = $2 + ($2 < 70 ? 2000 : 1900);
            return "($1) $yr:$3:$4 no. $5";
        "#,
        port: leica5_serial_number,
    },
    HandPort {
        site: EvalSite::FoundTagRawConv,
        text: r"
            return \$val if $val =~ /^Binary/;
            return \$val if $val =~ /^\xff\xd8\xff/;
            $$self{PreviewError} = 1 unless $val eq 'none';
            return undef;
        ",
        port: preview_image,
    },
];

pub(crate) static CODE_PORTS: &[CodePort] = &[
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Panasonic.pm", 48),
        port: leica_lens_types_other,
    },
    // Panasonic::Main VideoFrameRate and ProgramISO, and Panasonic::Leica9
    // ISOSelected
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Panasonic.pm", 473),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Panasonic.pm", 501),
        port: time_since_power_on,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Panasonic.pm", 797),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Named("Image::ExifTool::Panasonic::WhiteBalanceConv"),
        port: crate::panasonic::white_balance_conv,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Panasonic.pm", 2228),
        port: pass_through,
    },
    CodePort {
        code: CodeKey::Anon("Image/ExifTool/Panasonic.pm", 2613),
        port: advanced_scene_mode_other,
    },
];
