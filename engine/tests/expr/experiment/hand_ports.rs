//! Hand ports of the 60 sampled single-expression strings
//! (`hand_port_sample` in engine/tests/data/expr/expression-split.json), for
//! the expression experiment's size and pass-rate comparison with the
//! evaluator. Test-only: production runs these strings on the evaluator.
//!
//! ExifTool runs with `$^W = 1`, so the ports raise Perl's "Use of
//! uninitialized value" warnings with Perl's wording, for the operands
//! Perl names (no sample record carries a warning, so the goldens don't
//! check these texts; Perl 5.40.1 names `$val[0]` in `"$val[0] $val[1]"`
//! where these ports leave it unnamed). A
//! string that is not a number would also warn ("isn't numeric"), but only
//! the first time that scalar is numified, which a port can't know, so the
//! ports give up with Unsupported there. A reference used as a number or
//! string gives its address, which differs between Perl and Rust, so those
//! are Unsupported too.

use exif_oxide_engine::expr::registry::helper;
use exif_oxide_engine::expr::{perl_warn, Context, EvalEnv, Vars};
use exif_oxide_engine::perl::{self, PerlError, Scalar};
use exif_oxide_engine::regex;

/// A sampled string and its hand port. `kind` is the trace's `kind`
/// (`Condition`, `ValueConv`, ...).
pub struct SamplePort {
    pub kind: &'static str,
    pub text: &'static str,
    pub port: fn(&mut EvalEnv) -> Result<Scalar, PerlError>,
}

// ----- shared pieces -----------------------------------------------------------

type R = Result<Scalar, PerlError>;

/// Perl's `looks_like_number` on a byte string: optional surrounding
/// whitespace, a sign, digits with an optional fraction and exponent, or
/// `Inf`/`Infinity`/`NaN`, or `"0 but true"`.
fn looks_like_number(s: &[u8]) -> bool {
    if s == b"0 but true" {
        return true;
    }
    let space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = s.iter().position(|b| !space(b)).unwrap_or(s.len());
    let end = s.iter().rposition(|b| !space(b)).map_or(start, |e| e + 1);
    let mut t = &s[start..end];
    if let [b'+' | b'-', rest @ ..] = t {
        t = rest;
    }
    let lower = t.to_ascii_lowercase();
    if matches!(lower.as_slice(), b"inf" | b"infinity" | b"nan") {
        return true;
    }
    let mut i = 0;
    let digits = |i: &mut usize| {
        let s0 = *i;
        while *i < t.len() && t[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - s0
    };
    let mut n = digits(&mut i);
    if i < t.len() && t[i] == b'.' {
        i += 1;
        n += digits(&mut i);
    }
    if n == 0 {
        return false;
    }
    if i < t.len() && (t[i] == b'e' || t[i] == b'E') {
        i += 1;
        if i < t.len() && (t[i] == b'+' || t[i] == b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == t.len()
}

fn uninit(env: &mut EvalEnv, name: Option<&str>, op: &str) -> Result<(), PerlError> {
    let text = match name {
        Some(n) => format!("Use of uninitialized value {n} in {op}"),
        None => format!("Use of uninitialized value in {op}"),
    };
    perl_warn(env, &text)
}

/// A numeric operand: warns for undef; Unsupported for a string that is not
/// a number or a reference.
fn num_arg(env: &mut EvalEnv, v: &Scalar, name: Option<&str>, op: &str) -> Result<(), PerlError> {
    match v {
        Scalar::Undef => uninit(env, name, op),
        Scalar::Int(_) | Scalar::UInt(_) | Scalar::Float(_) => Ok(()),
        Scalar::Str(s) if looks_like_number(s) => Ok(()),
        Scalar::Str(s) => Err(PerlError::Unsupported(format!(
            "Argument {:?} isn't numeric in {op}",
            String::from_utf8_lossy(s)
        ))),
        _ => Err(PerlError::Unsupported(format!(
            "reference used as a number in {op}"
        ))),
    }
}

/// A string operand whose bytes reach the result: warns for undef;
/// Unsupported for a reference (its address).
fn str_arg(env: &mut EvalEnv, v: &Scalar, name: Option<&str>, op: &str) -> Result<(), PerlError> {
    match v {
        Scalar::Undef => uninit(env, name, op),
        Scalar::ScalarRef(_) | Scalar::ArrayRef(_) | Scalar::HashRef(_) | Scalar::CodeRef(_) => {
            Err(PerlError::Unsupported(format!(
                "reference used as a string in {op}"
            )))
        }
        _ => Ok(()),
    }
}

/// `$a eq $b` / `$a ne $b` against a constant: warns for undef. A
/// reference's `HASH(0x...)` never equals the constants used here.
fn str_eq(
    env: &mut EvalEnv,
    v: &Scalar,
    name: Option<&str>,
    op: &str,
    lit: &str,
) -> Result<bool, PerlError> {
    if !v.is_defined() {
        uninit(env, name, op)?;
    }
    Ok(v.str_eq(&Scalar::from(lit)))
}

/// `$target =~ /pattern/flags`
fn re_match(
    env: &mut EvalEnv,
    target: &Scalar,
    name: Option<&str>,
    pattern: &str,
    flags: &str,
) -> Result<bool, PerlError> {
    if !target.is_defined() {
        uninit(env, name, "pattern match (m//)")?;
    }
    Ok(regex::find_at(pattern.as_bytes(), flags, &target.to_bytes(), 0)?.is_some())
}

/// `$$self{name}` (undef when absent)
fn member(env: &EvalEnv, name: &str) -> Scalar {
    env.reader.member(name.as_bytes()).unwrap_or_default()
}

/// `$val`
fn val(env: &EvalEnv) -> Scalar {
    match &env.vars {
        Vars::Conv { val, .. }
        | Vars::RawConv { val, .. }
        | Vars::IsOffset { val }
        | Vars::Validate { val, .. }
        | Vars::Other { val, .. } => val.clone(),
        other => panic!("no $val in {other:?}"),
    }
}

/// `@val`
fn val_list(env: &EvalEnv) -> Vec<Scalar> {
    match &env.vars {
        Vars::Conv { val_list, .. } | Vars::RawConv { val_list, .. } => val_list.clone(),
        other => panic!("no @val in {other:?}"),
    }
}

/// `$val[i]`
fn val_at(env: &EvalEnv, i: usize) -> Scalar {
    val_list(env).get(i).cloned().unwrap_or_default()
}

/// `$prt[i]`
fn prt_at(env: &EvalEnv, i: usize) -> Scalar {
    match &env.vars {
        Vars::Conv { prt, .. } => prt.get(i).cloned().unwrap_or_default(),
        other => panic!("no @prt in {other:?}"),
    }
}

/// A call to the ExifTool sub `name` in scalar context. `passes_self`: the
/// Perl passes the ExifTool object first (it is not in `args`).
fn call_sub(env: &mut EvalEnv, name: &str, args: &[Scalar], passes_self: bool) -> R {
    match helper(name) {
        Some(h) if h.takes_reader == passes_self => (h.port)(env, args),
        Some(_) => Err(PerlError::Unsupported(format!(
            "{name} called with a different first argument than its port takes"
        ))),
        None if passes_self => Ok(env
            .reader
            .call(name, args, Context::Scalar)?
            .into_iter()
            .next()
            .unwrap_or_default()),
        None => Err(PerlError::Unsupported(format!("{name} is not ported"))),
    }
}

/// A call to `name` in list context where exactly one value is needed (an
/// argument of `sprintf`).
fn call_sub_one_value(env: &mut EvalEnv, name: &str, args: &[Scalar]) -> R {
    match helper(name) {
        Some(h) if !h.takes_reader && h.one_value => (h.port)(env, args),
        Some(_) => Err(PerlError::Unsupported(format!("{name} in list context"))),
        None => Err(PerlError::Unsupported(format!("{name} is not ported"))),
    }
}

fn log2() -> R {
    perl::log(&Scalar::Int(2))
}

fn sprintf1(env: &mut EvalEnv, format: &str, v: &Scalar, name: Option<&str>) -> R {
    num_arg(env, v, name, "sprintf")?;
    Ok(Scalar::Str(perl::sprintf(
        format.as_bytes(),
        std::slice::from_ref(v),
    )?))
}

// ----- the ports ---------------------------------------------------------------

// Condition (Exif SubIFD/IFD0 JpgFromRaw-style compression test)
fn p00(env: &mut EvalEnv) -> R {
    let c = member(env, "Compression");
    if !c.is_true() {
        return Ok(c);
    }
    Ok(Scalar::from_bool(c.str_eq(&Scalar::from("34892"))))
}

fn member_num_eq(env: &mut EvalEnv, name: &str, n: i64) -> R {
    let m = member(env, name);
    num_arg(env, &m, None, "numeric eq (==)")?;
    Ok(Scalar::from_bool(m.num_eq(&Scalar::Int(n))))
}

// Condition (Canon CameraInfo table choice)
fn p01(env: &mut EvalEnv) -> R {
    member_num_eq(env, "CameraInfoCount", 96)
}

// ValueConv: exp($val/2400)
fn p02(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "division (/)")?;
    Ok(perl::exp(&v.div(&Scalar::Int(2400))?))
}

// ValueConv: Canon ISO from an APEX-style value
fn p03(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "division (/)")?;
    let x = v.div(&Scalar::Int(8))?.sub(&Scalar::Int(9)).mul(&log2()?);
    Ok(Scalar::Int(100).mul(&perl::exp(&x)))
}

fn model_matches(env: &mut EvalEnv, pattern: &str) -> R {
    let m = member(env, "Model");
    Ok(Scalar::from_bool(re_match(env, &m, None, pattern, "")?))
}

// Condition: Canon model test
fn p04(env: &mut EvalEnv) -> R {
    model_matches(env, r"EOS R\d")
}

// Condition: Canon model test
fn p05(env: &mut EvalEnv) -> R {
    model_matches(env, r"EOS-1D X$")
}

// ValueConv: Composite GPS latitude/longitude sign from the reference
fn p06(env: &mut EvalEnv) -> R {
    let r = val_at(env, 1);
    if re_match(env, &r, Some("$val[1]"), "^S", "i")? {
        let v = val_at(env, 0);
        match &v {
            Scalar::Str(s)
                if s.first()
                    .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_' || b == b'+')
                    || (s.first() == Some(&b'-') && !looks_like_number(s)) => {}
            _ => num_arg(env, &v, Some("$val[0]"), "negation (-)")?,
        }
        Ok(v.neg())
    } else {
        Ok(val_at(env, 0))
    }
}

// Format: Canon serial data count from %val
fn p07(env: &mut EvalEnv) -> R {
    let Vars::SerialFormat { val, .. } = &env.vars else {
        panic!("no %val in {:?}", env.vars)
    };
    let Scalar::HashRef(h) = val else {
        panic!("%val is not a hash")
    };
    let v = h.borrow().get(b"2".as_slice()).cloned().unwrap_or_default();
    num_arg(env, &v, Some("$val{\"2\"}"), "addition (+)")?;
    let x = v.add(&Scalar::Int(15)).div(&Scalar::Int(16))?;
    Ok(perl::int(&x).add(&Scalar::Int(1)))
}

// ValueConv: Canon exposure-related value
fn p08(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "division (/)")?;
    let x = v.div(&Scalar::Int(32))?.mul(&log2()?);
    perl::exp(&x).mul(&Scalar::Int(100)).div(&Scalar::Int(32))
}

// ValueConv: Composite joining two values
fn p09(env: &mut EvalEnv) -> R {
    let a = val_at(env, 0);
    let b = val_at(env, 1);
    str_arg(env, &a, None, "concatenation (.) or string")?;
    str_arg(env, &b, None, "concatenation (.) or string")?;
    Ok(a.concat(&Scalar::from(" ")).concat(&b))
}

// Condition on the value count
fn p10(env: &mut EvalEnv) -> R {
    let Vars::Condition { count, .. } = &env.vars else {
        panic!("no $count")
    };
    let c = count.clone();
    num_arg(env, &c, Some("$count"), "numeric eq (==)")?;
    Ok(Scalar::from_bool(c.num_eq(&Scalar::Int(5120))))
}

// RawConv: drop an all-zero 16-byte value
fn p11(env: &mut EvalEnv) -> R {
    let v = val(env);
    let zeros = String::from_utf8(vec![0u8; 16]).unwrap();
    if str_eq(env, &v, Some("$val"), "string eq", &zeros)? {
        Ok(Scalar::Undef)
    } else {
        Ok(v)
    }
}

fn interp_val(env: &mut EvalEnv, before: &str, after: &str) -> R {
    let v = val(env);
    str_arg(env, &v, Some("$val"), "concatenation (.) or string")?;
    Ok(Scalar::from(before).concat(&v).concat(&Scalar::from(after)))
}

// PrintConv: "Soft $val"
fn p12(env: &mut EvalEnv) -> R {
    interp_val(env, "Soft ", "")
}

// PrintConv: version number from packed nibbles
fn p13(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "right bitshift (>>)")?;
    let a = v.shift_right(&Scalar::Int(8));
    num_arg(env, &v, Some("$val"), "bitwise and (&)")?;
    let b = v.bit_and(&Scalar::Int(0xf0)).shift_right(&Scalar::Int(4));
    num_arg(env, &v, Some("$val"), "bitwise and (&)")?;
    let c = v.bit_and(&Scalar::Int(0x0f));
    Ok(a.concat(&Scalar::from("."))
        .concat(&b)
        .concat(&Scalar::from("."))
        .concat(&c))
}

// IsOffset (Exif): offsets are relative except in JPEG
fn p14(env: &mut EvalEnv) -> R {
    let v = val(env);
    if !v.is_true() {
        return Ok(v);
    }
    let ft = member(env, "FILE_TYPE");
    Ok(Scalar::from_bool(!str_eq(
        env,
        &ft,
        None,
        "string ne",
        "JPEG",
    )?))
}

// Condition: Exif StripOffsets/PreviewImageStart choice
fn p15(env: &mut EvalEnv) -> R {
    // not ($$self{TIFF_TYPE} eq 'CR2' and $$self{DIR_NAME} eq 'IFD0')
    let tt = member(env, "TIFF_TYPE");
    let inner = str_eq(env, &tt, None, "string eq", "CR2")? && {
        let dn = member(env, "DIR_NAME");
        str_eq(env, &dn, None, "string eq", "IFD0")?
    };
    if inner {
        return Ok(Scalar::no());
    }
    // not ($$self{TIFF_TYPE} =~ /^(DNG|TIFF)$/ and $$self{Compression} eq '7'
    //      and $$self{SubfileType} ne '0')
    let tt = member(env, "TIFF_TYPE");
    let inner = re_match(env, &tt, None, "^(DNG|TIFF)$", "")?
        && {
            let c = member(env, "Compression");
            str_eq(env, &c, None, "string eq", "7")?
        }
        && {
            let s = member(env, "SubfileType");
            !str_eq(env, &s, None, "string ne", "0")?
        };
    if inner {
        return Ok(Scalar::no());
    }
    // not ($$self{TIFF_TYPE} eq 'APP1' and $$self{DIR_NAME} eq 'IFD2')
    let tt = member(env, "TIFF_TYPE");
    let inner = str_eq(env, &tt, None, "string eq", "APP1")? && {
        let dn = member(env, "DIR_NAME");
        str_eq(env, &dn, None, "string eq", "IFD2")?
    };
    Ok(Scalar::from_bool(!inner))
}

// Validate (Exif): Canon maker notes
fn p16(env: &mut EvalEnv) -> R {
    let name = "Image::ExifTool::Canon::Validate";
    if helper(name).is_none() {
        return Err(PerlError::Unsupported(format!("{name} is not ported")));
    }
    let Vars::Validate {
        dir_data,
        subdir_start,
        size,
        ..
    } = &env.vars
    else {
        panic!("not Validate vars")
    };
    let (dir_data, subdir_start, size) = (dir_data.clone(), subdir_start.clone(), size.clone());
    num_arg(env, &subdir_start, Some("$subdirStart"), "addition (+)")?;
    let start = subdir_start.add(&Scalar::Int(2));
    call_sub(env, name, &[dir_data, start, size], false)
}

// Condition: Canon model test
fn p17(env: &mut EvalEnv) -> R {
    model_matches(env, r"\b1Ds?\b")
}

// ValueConv: GPS coordinate to degrees
fn p18(env: &mut EvalEnv) -> R {
    let v = val(env);
    call_sub(env, "Image::ExifTool::GPS::ToDegrees", &[v], false)
}

// Condition (Canon CameraInfo table choice)
fn p19(env: &mut EvalEnv) -> R {
    member_num_eq(env, "CameraInfoCount", 171)
}

// ValueConv (Canon Composite): product with a default factor
fn p20(env: &mut EvalEnv) -> R {
    let v2 = val_at(env, 2);
    let right = if v2.is_true() { v2 } else { Scalar::Int(1) };
    num_arg(env, &right, None, "multiplication (*)")?;
    let left = val_at(env, 3);
    num_arg(env, &left, None, "multiplication (*)")?;
    Ok(left.mul(&right))
}

// ValueConv: 2 ** ($val / 2)
fn p21(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "division (/)")?;
    Ok(Scalar::Int(2).pow(&v.div(&Scalar::Int(2))?))
}

// Condition: non-EOS Canon without AFInfo3
fn p22(env: &mut EvalEnv) -> R {
    let m = member(env, "Model");
    if re_match(env, &m, None, "EOS", "")? {
        return Ok(Scalar::no());
    }
    let af = member(env, "AFInfo3");
    Ok(Scalar::from_bool(!af.is_true()))
}

// RawConv: -1 means unknown
fn p23(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "numeric eq (==)")?;
    if v.num_eq(&Scalar::Int(-1)) {
        Ok(Scalar::Undef)
    } else {
        Ok(v)
    }
}

// PrintConv (Canon Composite Lens): add the 35 mm equivalent range
fn p24(env: &mut EvalEnv) -> R {
    let p3 = prt_at(env, 3);
    let right = if val_at(env, 2).is_true() {
        let args = val_list(env);
        let r = call_sub_one_value(env, "Image::ExifTool::Canon::PrintFocalRange", &args)?;
        str_arg(env, &r, None, "sprintf")?;
        Scalar::Str(perl::sprintf(b" (35 mm equivalent: %s)", &[r])?)
    } else {
        Scalar::from("")
    };
    str_arg(env, &p3, None, "concatenation (.) or string")?;
    Ok(p3.concat(&right))
}

// Condition (Canon ColorData table choice)
fn p25(env: &mut EvalEnv) -> R {
    member_num_eq(env, "ColorDataVersion", 14)
}

// PrintConv: Canon serial number, zero padded
fn p26(env: &mut EvalEnv) -> R {
    let v = val(env);
    sprintf1(env, "%.6u", &v, Some("$val"))
}

// ValueConv (ICC_Profile): date from six numbers
fn p27(env: &mut EvalEnv) -> R {
    let v = val(env);
    str_arg(env, &v, Some("$val"), "split")?;
    let fields = perl::split_awk(&v, 0);
    for f in fields.iter().take(6) {
        num_arg(env, f, None, "sprintf")?;
    }
    for _ in fields.len()..6 {
        perl_warn(env, "Missing argument in sprintf")?;
    }
    let out = perl::sprintf(b"%.4d:%.2d:%.2d %.2d:%.2d:%.2d", &fields)?;
    if fields.len() > 6 {
        perl_warn(env, "Redundant argument in sprintf")?;
    }
    Ok(Scalar::Str(out))
}

// ValueConv: exp(($val-8)/16*log(2))
fn p28(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "subtraction (-)")?;
    let x = v.sub(&Scalar::Int(8)).div(&Scalar::Int(16))?.mul(&log2()?);
    Ok(perl::exp(&x))
}

// Condition: Nikon maker note header
fn p29(env: &mut EvalEnv) -> R {
    let Vars::Condition { val_pt, .. } = &env.vars else {
        panic!("no $valPt")
    };
    let Scalar::ScalarRef(r) = val_pt else {
        return Err(PerlError::Unsupported(
            "$$valPt with $valPt not a SCALAR reference".into(),
        ));
    };
    let data = r.borrow().clone();
    Ok(Scalar::from_bool(re_match(
        env,
        &data,
        None,
        r"^Nikon\x00\x02",
        "",
    )?))
}

// ValueConv: Unix time to date/time
fn p30(env: &mut EvalEnv) -> R {
    let v = val(env);
    call_sub(env, "Image::ExifTool::ConvertUnixTime", &[v], false)
}

// Format size: constant 9
fn p31(_env: &mut EvalEnv) -> R {
    Ok(Scalar::Int(9))
}

// Condition: Canon model test
fn p32(env: &mut EvalEnv) -> R {
    model_matches(env, r"\b1D\b")
}

// PrintConv: "$val C"
fn p33(env: &mut EvalEnv) -> R {
    interp_val(env, "", " C")
}

// ValueConv: Unix time to local date/time
fn p34(env: &mut EvalEnv) -> R {
    let v = val(env);
    call_sub(
        env,
        "Image::ExifTool::ConvertUnixTime",
        &[v, Scalar::Int(1)],
        false,
    )
}

// ValueConv (Canon Composite): bit 14 flag
fn p35(env: &mut EvalEnv) -> R {
    let v = val_at(env, 0);
    num_arg(env, &v, Some("$val[0]"), "bitwise and (&)")?;
    Ok(Scalar::Int(if v.bit_and(&Scalar::Int(1 << 14)).is_true() {
        1
    } else {
        0
    }))
}

// Condition: Minolta DiMAGE A200 MRW IFD0
fn p36(env: &mut EvalEnv) -> R {
    let tt = member(env, "TIFF_TYPE");
    if !str_eq(env, &tt, None, "string eq", "MRW")? {
        return Ok(Scalar::no());
    }
    let dn = member(env, "DIR_NAME");
    if !str_eq(env, &dn, None, "string eq", "IFD0")? {
        return Ok(Scalar::no());
    }
    model_matches(env, "^DiMAGE A200")
}

// ValueConv: exp(($val/8-1)*log(2)/2)
fn p37(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "division (/)")?;
    let x = v
        .div(&Scalar::Int(8))?
        .sub(&Scalar::Int(1))
        .mul(&log2()?)
        .div(&Scalar::Int(2))?;
    Ok(perl::exp(&x))
}

// ValueConv: Canon exposure time from CanonEv
fn p38(env: &mut EvalEnv) -> R {
    let v = val(env);
    let ev = call_sub(env, "Image::ExifTool::Canon::CanonEv", &[v], false)?;
    match &ev {
        Scalar::Str(s)
            if s.first()
                .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_' || b == b'+')
                || (s.first() == Some(&b'-') && !looks_like_number(s)) => {}
        _ => num_arg(env, &ev, None, "negation (-)")?,
    }
    let n = ev.neg();
    num_arg(env, &n, None, "multiplication (*)")?;
    let e = perl::exp(&n.mul(&log2()?));
    e.mul(&Scalar::Int(1000)).div(&Scalar::Int(32))
}

// ValueConv: GPS coordinate to signed degrees
fn p39(env: &mut EvalEnv) -> R {
    let v = val(env);
    call_sub(
        env,
        "Image::ExifTool::GPS::ToDegrees",
        &[v, Scalar::Int(1)],
        false,
    )
}

// PrintConv: one decimal
fn p40(env: &mut EvalEnv) -> R {
    let v = val(env);
    sprintf1(env, "%.1f", &v, Some("$val"))
}

// Format size: constant 0x164
fn p41(_env: &mut EvalEnv) -> R {
    Ok(Scalar::Int(0x164))
}

// PrintConv: lower case
fn p42(env: &mut EvalEnv) -> R {
    let v = val(env);
    str_arg(env, &v, Some("$val"), "lc")?;
    Ok(perl::lc(&v))
}

// Condition: big-endian data
fn p43(env: &mut EvalEnv) -> R {
    let bo = env
        .reader
        .call("Image::ExifTool::GetByteOrder", &[], Context::Scalar)?
        .into_iter()
        .next()
        .unwrap_or_default();
    Ok(Scalar::from_bool(str_eq(
        env,
        &bo,
        None,
        "string eq",
        "MM",
    )?))
}

// PrintConv (CanonCustom): manual aperture
fn p44(env: &mut EvalEnv) -> R {
    let v = val(env);
    sprintf1(env, "Manual: Closed %.2g", &v, Some("$val"))
}

// ValueConv: $val / 32
fn p45(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "division (/)")?;
    v.div(&Scalar::Int(32))
}

// ValueConv: Canon camera ISO
fn p46(env: &mut EvalEnv) -> R {
    let v = val(env);
    call_sub(env, "Image::ExifTool::Canon::CameraISO", &[v], false)
}

// Condition: Canon lens type 124
fn p47(env: &mut EvalEnv) -> R {
    let lt = member(env, "LensType");
    if !lt.is_true() {
        return Ok(lt);
    }
    num_arg(env, &lt, None, "numeric eq (==)")?;
    Ok(Scalar::from_bool(lt.num_eq(&Scalar::Int(124))))
}

// ValueConv: 0xffffffff means 0xffff
fn p48(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "numeric eq (==)")?;
    if v.num_eq(&Scalar::Int(0xffffffff)) {
        Ok(Scalar::Int(0xffff))
    } else {
        Ok(v)
    }
}

// RawConv: keep a false value only for CRW files
fn p49(env: &mut EvalEnv) -> R {
    let v = val(env);
    let keep = v.is_true() || {
        let ft = member(env, "FILE_TYPE");
        str_eq(env, &ft, None, "string eq", "CRW")?
    };
    Ok(if keep { v } else { Scalar::Undef })
}

// PrintConv: one decimal
fn p50(env: &mut EvalEnv) -> R {
    let v = val(env);
    sprintf1(env, "%.1f", &v, Some("$val"))
}

// PrintConv: f-number
fn p51(env: &mut EvalEnv) -> R {
    let v = val(env);
    call_sub(env, "Image::ExifTool::Exif::PrintFNumber", &[v], false)
}

// PrintConv: no decimals
fn p52(env: &mut EvalEnv) -> R {
    let v = val(env);
    sprintf1(env, "%.0f", &v, Some("$val"))
}

// ValueConv: $val + 1
fn p53(env: &mut EvalEnv) -> R {
    let v = val(env);
    num_arg(env, &v, Some("$val"), "addition (+)")?;
    Ok(v.add(&Scalar::Int(1)))
}

// Condition: Canon model test
fn p54(env: &mut EvalEnv) -> R {
    model_matches(env, "EOS 80D$")
}

// PrintConv: "Lo " exposure time
fn p55(env: &mut EvalEnv) -> R {
    let v = val(env);
    let t = call_sub(env, "Image::ExifTool::Exif::PrintExposureTime", &[v], false)?;
    str_arg(env, &t, None, "concatenation (.) or string")?;
    Ok(Scalar::from("Lo ").concat(&t))
}

// ValueConv: Composite red/blue balance
fn p56(env: &mut EvalEnv) -> R {
    let mut args = vec![Scalar::Int(1)];
    args.extend(val_list(env));
    call_sub(env, "Image::ExifTool::Exif::RedBlueBalance", &args, false)
}

// Format size: constant 0x24d
fn p57(_env: &mut EvalEnv) -> R {
    Ok(Scalar::Int(0x24d))
}

// RawConv (JFIF): remember the Y resolution
fn p58(env: &mut EvalEnv) -> R {
    let v = val(env);
    env.reader.set_member(b"JFIFYResolution", v.clone());
    Ok(v)
}

// Condition (Canon ColorData table choice)
fn p59(env: &mut EvalEnv) -> R {
    member_num_eq(env, "ColorDataVersion", 11)
}

macro_rules! ports {
    ($(($kind:expr, $text:expr, $port:ident)),* $(,)?) => {
        pub static SAMPLE_PORTS: &[SamplePort] = &[$(SamplePort { kind: $kind, text: $text, port: $port }),*];
    };
}

ports![
    ("Condition", r#"$$self{Compression} and $$self{Compression} eq "34892""#, p00),
    ("Condition", r#"$$self{CameraInfoCount} == 96"#, p01),
    ("ValueConv", r#"exp($val/2400)"#, p02),
    ("ValueConv", r#"100*exp(($val/8-9)*log(2))"#, p03),
    ("Condition", r#"$$self{Model} =~ /EOS R\d/"#, p04),
    ("Condition", r#"$$self{Model} =~ /EOS-1D X$/"#, p05),
    ("ValueConv", r#"$val[1] =~ /^S/i ? -$val[0] : $val[0]"#, p06),
    ("Format", r#"int(($val{2}+15)/16)+1"#, p07),
    ("ValueConv", r#"exp($val/32*log(2))*100/32"#, p08),
    ("ValueConv", r#""$val[0] $val[1]""#, p09),
    ("Condition", r#"$count == 5120"#, p10),
    ("RawConv", r#"$val eq "\0" x 16 ? undef : $val"#, p11),
    ("PrintConv", r#""Soft $val""#, p12),
    ("PrintConv", r#"($val >> 8).".".(($val & 0xf0)>>4).".".($val & 0x0f)"#, p13),
    ("IsOffset", r#"$val and $$et{FILE_TYPE} ne "JPEG""#, p14),
    ("Condition", "\n                not ($$self{TIFF_TYPE} eq 'CR2' and $$self{DIR_NAME} eq 'IFD0') and\n                not ($$self{TIFF_TYPE} =~ /^(DNG|TIFF)$/ and $$self{Compression} eq '7' and $$self{SubfileType} ne '0') and\n                not ($$self{TIFF_TYPE} eq 'APP1' and $$self{DIR_NAME} eq 'IFD2')\n            ", p15),
    ("Validate", r#"Image::ExifTool::Canon::Validate($dirData,$subdirStart+2,$size)"#, p16),
    ("Condition", r#"$$self{Model} =~ /\b1Ds?\b/"#, p17),
    ("ValueConv", r#"Image::ExifTool::GPS::ToDegrees($val)"#, p18),
    ("Condition", r#"$$self{CameraInfoCount} == 171"#, p19),
    ("ValueConv", r#"$val[3] * ($val[2] ? $val[2] : 1)"#, p20),
    ("ValueConv", r#"2 ** ($val / 2)"#, p21),
    ("Condition", r#"$$self{Model} !~ /EOS/ and not $$self{AFInfo3}"#, p22),
    ("RawConv", r#"$val==-1 ? undef : $val"#, p23),
    ("PrintConv", r#"$prt[3] . ($val[2] ? sprintf(" (35 mm equivalent: %s)",Image::ExifTool::Canon::PrintFocalRange(@val)) : "")"#, p24),
    ("Condition", r#"$$self{ColorDataVersion} == 14"#, p25),
    ("PrintConv", r#"sprintf("%.6u",$val)"#, p26),
    ("ValueConv", r#"sprintf("%.4d:%.2d:%.2d %.2d:%.2d:%.2d",split(" ",$val));"#, p27),
    ("ValueConv", r#"exp(($val-8)/16*log(2))"#, p28),
    ("Condition", r#"$$valPt=~/^Nikon\x00\x02/"#, p29),
    ("ValueConv", r#"ConvertUnixTime($val)"#, p30),
    ("Format size", r#"9"#, p31),
    ("Condition", r#"$$self{Model} =~ /\b1D\b/"#, p32),
    ("PrintConv", r#""$val C""#, p33),
    ("ValueConv", r#"ConvertUnixTime($val,1)"#, p34),
    ("ValueConv", r#"$val[0]&(1<<14)? 1 : 0"#, p35),
    ("Condition", "\n                $$self{TIFF_TYPE} eq 'MRW' and $$self{DIR_NAME} eq 'IFD0' and\n                $$self{Model} =~ /^DiMAGE A200/\n            ", p36),
    ("ValueConv", r#"exp(($val/8-1)*log(2)/2)"#, p37),
    ("ValueConv", r#"exp(-Image::ExifTool::Canon::CanonEv($val)*log(2))*1000/32"#, p38),
    ("ValueConv", r#"Image::ExifTool::GPS::ToDegrees($val, 1)"#, p39),
    ("PrintConv", r#"sprintf("%.1f",$val)"#, p40),
    ("Format size", r#"0x164"#, p41),
    ("PrintConv", r#"lc $val"#, p42),
    ("Condition", r#"GetByteOrder() eq "MM""#, p43),
    ("PrintConv", r#"sprintf("Manual: Closed %.2g",$val)"#, p44),
    ("ValueConv", r#"$val / 32"#, p45),
    ("ValueConv", r#"Image::ExifTool::Canon::CameraISO($val)"#, p46),
    ("Condition", r#"$$self{LensType} and $$self{LensType} == 124"#, p47),
    ("ValueConv", r#"$val == 0xffffffff ? 0xffff : $val"#, p48),
    ("RawConv", r#"($val or $$self{FILE_TYPE} eq "CRW") ? $val : undef"#, p49),
    ("PrintConv", r#"sprintf("%.1f", $val)"#, p50),
    ("PrintConv", r#"Image::ExifTool::Exif::PrintFNumber($val)"#, p51),
    ("PrintConv", r#"sprintf("%.0f",$val)"#, p52),
    ("ValueConv", r#"$val + 1"#, p53),
    ("Condition", r#"$$self{Model} =~ /EOS 80D$/"#, p54),
    ("PrintConv", r#""Lo " . Image::ExifTool::Exif::PrintExposureTime($val)"#, p55),
    ("ValueConv", r#"Image::ExifTool::Exif::RedBlueBalance(1,@val)"#, p56),
    ("Format size", r#"0x24d"#, p57),
    ("RawConv", r#"$$self{JFIFYResolution} = $val"#, p58),
    ("Condition", r#"$$self{ColorDataVersion} == 11"#, p59),
];
