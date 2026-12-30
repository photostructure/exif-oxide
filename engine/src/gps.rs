//! Ports of subs from `lib/Image/ExifTool/GPS.pm`, in source order.

use crate::expr::port::{group, numeric_use, string_use};
use crate::expr::registry::Helper;
use crate::expr::EvalEnv;
use crate::perl::{self, split_awk, sprintf, PerlError, Scalar};
use crate::regex;

/// GPS.pm `ConvertTimeStamp`: hours, minutes and seconds (space-separated)
/// as `HH:MM:SS`, with fractional seconds and no trailing zeros.
pub fn convert_time_stamp(env: &mut EvalEnv, val: &Scalar) -> Result<Scalar, PerlError> {
    string_use(env, val, "$val", "split")?;
    let parts = split_awk(val, 0);
    let part = |i: usize| -> Scalar {
        match parts.get(i) {
            Some(p) if p.is_true() => p.clone(),
            _ => Scalar::Int(0),
        }
    };
    let (h, m, s) = (part(0), part(1), part(2));
    for v in [&h, &m, &s] {
        numeric_use(env, v, "", "multiplication (*)")?;
    }
    let mut f = h
        .mul(&Scalar::Int(60))
        .add(&m)
        .mul(&Scalar::Int(60))
        .add(&s);
    let mut h = f.div(&Scalar::Int(3600))?.int();
    f = f.sub(&h.mul(&Scalar::Int(3600)));
    let mut m = f.div(&Scalar::Int(60))?.int();
    f = f.sub(&m.mul(&Scalar::Int(60)));
    let mut ss = Scalar::Str(sprintf(b"%012.9f", &[f])?);
    // `$ss >= 60`: "000000000NaN" (from an `inf` component) warns "isn't
    // numeric"
    numeric_use(env, &ss, "", "numeric ge (>=)")?;
    if at_least(&ss, 60) {
        ss = Scalar::from("00");
        m = m.add(&Scalar::Int(1));
        if at_least(&m, 60) {
            m = m.sub(&Scalar::Int(60));
            h = h.add(&Scalar::Int(1));
        }
    } else {
        // trim trailing zeros + decimal
        let (out, _) =
            crate::expr::port::substitute(br"\.?0+$", "", false, &ss.to_bytes(), &mut |_, _| {
                Ok(Vec::new())
            })?;
        ss = Scalar::Str(out);
    }
    Ok(Scalar::Str(sprintf(b"%.2d:%.2d:%s", &[h, m, ss])?))
}

/// Perl's `$x >= $n`: false when `$x` is NaN.
fn at_least(x: &Scalar, n: i64) -> bool {
    matches!(
        x.num_cmp(&Scalar::Int(n)),
        Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
    )
}

fn convert_time_stamp_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    convert_time_stamp(env, &args.first().cloned().unwrap_or_default())
}

/// GPS.pm `PrintTimeStamp`: `HH:MM:SS.sss` with the seconds rounded to six
/// decimals; other values unchanged.
pub fn print_time_stamp(env: &mut EvalEnv, val: &Scalar) -> Result<Scalar, PerlError> {
    string_use(env, val, "$val", "substitution (s///)")?;
    let mut secs = Scalar::Undef;
    let (rest, n) = crate::expr::port::substitute(
        br":(\d{2}\.\d+)$",
        "",
        false,
        &val.to_bytes(),
        &mut |s, m| {
            secs = group(s, m, 1);
            Ok(Vec::new())
        },
    )?;
    if n == 0 {
        return Ok(val.clone());
    }
    let mut s = secs
        .mul(&Scalar::Int(1000000))
        .add(&Scalar::Float(0.5))
        .int()
        .div(&Scalar::Int(1000000))?;
    if s.num_lt(&Scalar::Int(10)) {
        s = Scalar::Str([b"0", s.to_bytes().as_ref()].concat());
    }
    Ok(Scalar::Str(
        [rest.as_slice(), b":", s.to_bytes().as_ref()].concat(),
    ))
}

fn print_time_stamp_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    print_time_stamp(env, &args.first().cloned().unwrap_or_default())
}

/// `$s eq $t` for a value already known to be true (so defined).
fn is(s: &Scalar, t: &str) -> bool {
    s.to_bytes().as_ref() == t.as_bytes()
}

/// GPS.pm `ToDMS`: decimal degrees as degrees, minutes and seconds.
/// `do_print_conv` 1 formats with the CoordFormat option (default
/// `%d deg %d' %.2f"`), 2 in XMP's `D,M.MMMMMMMM` form, 3 as signed
/// numbers, false as unsigned numbers. `ref_` is the positive reference
/// direction (`N` or `E`) appended to the result, false for none.
pub fn to_dms(
    env: &mut EvalEnv,
    val: &Scalar,
    do_print_conv: &Scalar,
    ref_: &Scalar,
) -> Result<Scalar, PerlError> {
    let mut val = val.clone();
    let mut dpc = do_print_conv.clone();
    if val.to_bytes().is_empty() {
        // don't convert an empty value
        if dpc.is_true() && is(&dpc, "1") {
            return Ok(val); // avoid hiding existing tag when extracting
        }
        return Ok(Scalar::Undef); // avoid writing empty value
    }
    let mut neg = false;
    let reference;
    if ref_.is_true() {
        numeric_use(env, &val, "$val", "numeric lt (<)")?;
        let mut r = ref_.clone();
        if val.num_lt(&Scalar::Int(0)) {
            val = val.neg();
            // (`-"-12x"` is "+12x", whose number is 12 or -12, by what the
            // operator's last result left in its variable)
            if matches!(val, Scalar::Str(_)) {
                return Err(PerlError::Unsupported(
                    "ToDMS of a negative value that isn't a number".into(),
                ));
            }
            r = match r.to_bytes().as_ref() {
                b"N" => Scalar::from("S"),
                b"E" => Scalar::from("W"),
                _ => Scalar::Undef,
            };
        }
        if !(dpc.is_true() && is(&dpc, "2")) {
            string_use(env, &r, "$ref", "concatenation (.) or string")?;
            r = Scalar::Str([b" ", r.to_bytes().as_ref()].concat());
        } else if !r.is_defined() {
            return Err(PerlError::Unsupported(
                "ToDMS in XMP format with an unknown reference direction".into(),
            ));
        }
        reference = r;
    } else {
        if dpc.is_true() && is(&dpc, "3") {
            numeric_use(env, &val, "$val", "numeric lt (<)")?;
            neg = val.num_lt(&Scalar::Int(0));
            dpc = Scalar::Int(0);
        }
        numeric_use(env, &val, "$val", "abs")?;
        val = val.abs();
        reference = Scalar::from("");
    }
    let ref_bytes = reference.to_bytes().into_owned();
    let mut fmt = Vec::new();
    let mut fmts: Vec<Vec<u8>> = Vec::new();
    let num = if dpc.is_true() {
        if is(&dpc, "1") {
            let option = env.reader.option("CoordFormat");
            if option.is_true() {
                // a user's format can draw Perl warnings (missing or
                // redundant sprintf arguments, non-numeric conversions)
                // that this port doesn't reproduce
                return Err(PerlError::Unsupported(
                    "ToDMS with the CoordFormat option".into(),
                ));
            }
            fmt = [br#"%d deg %d' %.2f""#.as_slice(), &ref_bytes].concat();
        } else {
            // use XMP format with 8 decimal minutes
            fmt = [b"%d,%.8f".as_slice(), &ref_bytes].concat();
        }
        // count (and capture) the format specifiers (max 3)
        for m in regex::find_all(br"(%(%|[^%]*?[diouxXDOUeEfFgGcs]))", "", &fmt)? {
            let spec = group(&fmt, &m, 1).to_bytes().into_owned();
            if spec == b"%%" {
                continue;
            }
            fmts.push(spec);
            if fmts.len() >= 3 {
                break;
            }
        }
        fmts.len()
    } else {
        3
    };
    // coordinates (D) or (D,M) or (D,M,S)
    let mut c = vec![val.clone()];
    if num > 1 {
        c[0] = c[0].int();
        c.push(val.sub(&c[0]).mul(&Scalar::Int(60)));
        if num > 2 {
            c[1] = c[1].int();
            c.push(
                val.sub(&c[0])
                    .sub(&c[1].div(&Scalar::Int(60))?)
                    .mul(&Scalar::Int(3600)),
            );
        }
        // handle round-off errors to ensure minutes and seconds are
        // less than 60 (eg. convert "72 59 60.00" to "73 0 0.00")
        let last = c.len() - 1;
        c[last] = if dpc.is_true() {
            Scalar::Str(sprintf(&fmts[fmts.len() - 1], &[c[last].clone()])?)
        } else {
            Scalar::Str(c[last].to_bytes().into_owned())
        };
        if at_least(&c[last], 60) {
            c[last] = c[last].sub(&Scalar::Int(60));
            c[last - 1] = c[last - 1].add(&Scalar::Int(1));
            if at_least(&c[last - 1], 60) && num > 2 {
                c[last - 1] = c[last - 1].sub(&Scalar::Int(60));
                c[last - 2] = c[last - 2].add(&Scalar::Int(1));
            }
        }
    }
    if dpc.is_true() {
        let mut rtn = sprintf(&fmt, &c)?;
        if is(&dpc, "2") {
            // trim trailing zeros in XMP
            let pattern = [br"(\d)0+".as_slice(), &ref_bytes, b"$"].concat();
            rtn = crate::expr::port::substitute(&pattern, "", false, &rtn, &mut |s, m| {
                Ok([group(s, m, 1).to_bytes().as_ref(), &ref_bytes].concat())
            })?
            .0;
        }
        Ok(Scalar::Str(rtn))
    } else {
        if neg {
            for v in c.iter_mut() {
                *v = v.mul(&Scalar::Int(-1));
            }
        }
        let joined = perl::join(&Scalar::from(" "), &c);
        Ok(Scalar::Str(
            [joined.to_bytes().as_ref(), &ref_bytes].concat(),
        ))
    }
}

fn to_dms_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    to_dms(env, &arg(0), &arg(1), &arg(2))
}

/// GPS.pm `ToDegrees`: decimal degrees from degrees, minutes and seconds
/// written in any form; negative for a south or west reference when
/// `do_sign` is true. `coord` (`lat` or `lon`) picks one half of a combined
/// position.
pub fn to_degrees(
    env: &mut EvalEnv,
    val: &Scalar,
    do_sign: &Scalar,
    coord: &Scalar,
) -> Result<Scalar, PerlError> {
    let mut val = val.clone();
    string_use(env, &val, "$val", "pattern match (m//)")?;
    if regex::find_at(br"\b(inf|undef)\b", "", &val.to_bytes(), 0)?.is_some() {
        return Ok(Scalar::from("")); // ignore invalid values
    }
    // use only lat or lon part of combined GPSCoordinates inputs
    if coord.is_true() && (is(coord, "lat") || is(coord, "lon")) {
        string_use(env, &val, "$val", "pattern match (m//)")?;
        let text = val.to_bytes().into_owned();
        let pair = br"^(.*(?:N(?:orth)?|S(?:outh)?)),\s*(.*(?:E(?:ast)?|W(?:est)?))$";
        if let Some(m) = regex::find_at(pair, "i", &text, 0)? {
            val = group(&text, &m, if is(coord, "lat") { 1 } else { 2 });
        }
    }
    // extract decimal or floating point values out of any other garbage
    string_use(env, &val, "$val", "pattern match (m//)")?;
    let text = val.to_bytes().into_owned();
    let numbers = regex::find_all(
        br"((?:[+-]?)(?=\d|\.\d)\d*(?:\.\d*)?(?:[Ee][+-]\d+)?)",
        "",
        &text,
    )?;
    let n = |i: usize| {
        numbers
            .get(i)
            .map(|m| group(&text, m, 1))
            .unwrap_or_default()
    };
    let (d, m, s) = (n(0), n(1), n(2));
    if !d.is_defined() {
        return Ok(Scalar::from(""));
    }
    let or0 = |v: Scalar| if v.is_true() { v } else { Scalar::Int(0) };
    let mut deg = d.add(
        &or0(m)
            .add(&or0(s).div(&Scalar::Int(60))?)
            .div(&Scalar::Int(60))?,
    );
    // make negative if S or W coordinate
    let negative = if do_sign.is_true() {
        regex::find_at(br"[^A-Z](S(outh)?|W(est)?)\s*$", "i", &text, 0)?.is_some()
    } else {
        deg.num_lt(&Scalar::Int(0))
    };
    if negative {
        deg = deg.neg();
    }
    Ok(deg)
}

fn to_degrees_helper(env: &mut EvalEnv, args: &[Scalar]) -> Result<Scalar, PerlError> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    to_degrees(env, &arg(0), &arg(1), &arg(2))
}

/// The GPS.pm subs table code calls.
pub(crate) static HELPERS: &[Helper] = &[
    Helper {
        name: "Image::ExifTool::GPS::ConvertTimeStamp",
        port: convert_time_stamp_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::GPS::PrintTimeStamp",
        port: print_time_stamp_helper,
        takes_reader: false,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::GPS::ToDMS",
        port: to_dms_helper,
        takes_reader: true,
        one_value: true,
    },
    Helper {
        name: "Image::ExifTool::GPS::ToDegrees",
        port: to_degrees_helper,
        takes_reader: false,
        one_value: true,
    },
];
