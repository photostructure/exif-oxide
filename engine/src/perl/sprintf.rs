//! Perl's `sprintf` (`sv_vcatpvfn_flags` in sv.c) and number formatting.
//!
//! Floating-point conversions use Rust's exact decimal formatting, which
//! rounds the exact binary value half to even, as glibc's `printf` does.

use super::scalar::{PerlError, Scalar};

/// How Perl prints a double (`sv_2pv_flags`): `0` for both zeros, `Inf`,
/// `-Inf`, `NaN`, and otherwise `%.15g`.
pub fn format_nv(f: f64) -> String {
    if f == 0.0 {
        return "0".to_string();
    }
    if let Some(s) = infnan(f) {
        return s.to_string();
    }
    let mut out = String::new();
    if f < 0.0 {
        out.push('-');
    }
    out.push_str(&format_g(f.abs(), 15, false, false));
    out
}

/// `sprintf("%g", $f)`, as Perl's own messages print numbers (`NVgf`).
pub(crate) fn format_percent_g(f: f64) -> String {
    let mut out = Vec::new();
    format_float(&mut out, b'g', f, &Spec::default());
    String::from_utf8(out).expect("ASCII number")
}

fn infnan(f: f64) -> Option<&'static str> {
    if f.is_nan() {
        Some("NaN")
    } else if f == f64::INFINITY {
        Some("Inf")
    } else if f == f64::NEG_INFINITY {
        Some("-Inf")
    } else {
        None
    }
}

/// `%.{prec}e` of a finite, non-negative value, C style: at least two
/// exponent digits.
fn format_e(x: f64, prec: usize, upper: bool, alt: bool) -> String {
    let rust = format!("{:.*e}", prec, x);
    let (mantissa, exp) = rust.split_once('e').expect("Rust exponent format");
    let exp: i32 = exp.parse().expect("exponent");
    let mut out = mantissa.to_string();
    if alt && prec == 0 {
        out.push('.');
    }
    out.push(if upper { 'E' } else { 'e' });
    out.push(if exp < 0 { '-' } else { '+' });
    out.push_str(&format!("{:02}", exp.unsigned_abs()));
    out
}

/// `%.{prec}f` of a finite, non-negative value.
fn format_f(x: f64, prec: usize, alt: bool) -> String {
    let mut out = format!("{:.*}", prec, x);
    if alt && prec == 0 {
        out.push('.');
    }
    out
}

/// `%.{prec}g` of a finite, non-negative value (C99 7.21.6.1).
fn format_g(x: f64, prec: usize, upper: bool, alt: bool) -> String {
    let p = if prec == 0 { 1 } else { prec };
    let exp = if x == 0.0 {
        0
    } else {
        let e = format!("{:.*e}", p - 1, x);
        e.split_once('e')
            .expect("Rust exponent format")
            .1
            .parse::<i64>()
            .expect("exponent")
    };
    let mut out = if (p as i64) > exp && exp >= -4 {
        format_f(x, (p as i64 - 1 - exp) as usize, alt)
    } else {
        format_e(x, p - 1, upper, alt)
    };
    if !alt {
        let (body, suffix) = match out.find(['e', 'E']) {
            Some(i) => (out[..i].to_string(), out[i..].to_string()),
            None => (out.clone(), String::new()),
        };
        if body.contains('.') {
            let trimmed = body.trim_end_matches('0').trim_end_matches('.');
            out = format!("{trimmed}{suffix}");
        }
    }
    out
}

#[derive(Clone, Copy, Default)]
struct Spec {
    minus: bool,
    plus: bool,
    space: bool,
    zero: bool,
    alt: bool,
    width: usize,
    precision: Option<usize>,
    size: Size,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Size {
    #[default]
    Default,
    Char,
    Short,
}

/// `sprintf($format, @args)`.
///
/// Supports the flags `-+ 0#`, widths and precisions (literal, `*` and
/// `*N$`), explicit argument indexes (`%2$s`), the size modifiers `hh h l
/// ll q L j z t V` (`hh` and `h` truncate integers to 8 and 16 bits, the
/// rest change nothing on 64-bit perl; `h hh j z t` before `e f g` make
/// the directive invalid), and the conversions `% c s d i D u
/// U o O x X b B e E f F g G`. An unknown conversion is copied to the output
/// unchanged and consumes no argument, as Perl does. A missing argument is
/// undef. The vector flag, `%n`, `%a` and `%c` above 255 return
/// [`PerlError::Unsupported`]; `%c` of an infinity or NaN dies, as in Perl.
pub fn sprintf(format: &[u8], args: &[Scalar]) -> Result<Vec<u8>, PerlError> {
    let mut out = Vec::new();
    let mut next_arg = 0usize;
    let undef = Scalar::Undef;
    let mut i = 0;
    while i < format.len() {
        let c = format[i];
        if c != b'%' {
            out.push(c);
            i += 1;
            continue;
        }
        let start = i;
        // an invalid directive gives back the arguments its `*` took
        // (`svix = osvix` in sv_vcatpvfn_flags)
        let args_before = next_arg;
        i += 1;
        let mut explicit: Option<usize> = None;
        if let Some((n, after)) = parse_number(format, i) {
            if after < format.len() && format[after] == b'$' && n > 0 {
                explicit = Some(n);
                i = after + 1;
            }
        }
        let mut spec = Spec::default();
        while i < format.len() {
            match format[i] {
                b'-' => spec.minus = true,
                b'+' => spec.plus = true,
                b' ' => spec.space = true,
                b'0' => spec.zero = true,
                b'#' => spec.alt = true,
                _ => break,
            }
            i += 1;
        }
        if i < format.len()
            && (format[i] == b'v' || (format[i] == b'*' && is_vector_star(format, i)))
        {
            return Err(PerlError::Unsupported("sprintf vector flag".into()));
        }
        let get_arg = |index: Option<usize>, next_arg: &mut usize| -> Scalar {
            let k = match index {
                Some(n) => n - 1,
                None => {
                    let k = *next_arg;
                    *next_arg += 1;
                    k
                }
            };
            args.get(k).unwrap_or(&undef).clone()
        };
        if i < format.len() && format[i] == b'*' {
            i += 1;
            let mut index = None;
            if let Some((n, after)) = parse_number(format, i) {
                if after < format.len() && format[after] == b'$' {
                    index = Some(n);
                    i = after + 1;
                }
            }
            let w = get_arg(index, &mut next_arg).to_iv();
            if w < 0 {
                spec.minus = true;
            }
            spec.width = w.unsigned_abs() as usize;
        } else if let Some((n, after)) = parse_number(format, i) {
            spec.width = n;
            i = after;
        }
        if i < format.len() && format[i] == b'.' {
            i += 1;
            if i < format.len() && format[i] == b'*' {
                i += 1;
                let mut index = None;
                if let Some((n, after)) = parse_number(format, i) {
                    if after < format.len() && format[after] == b'$' {
                        index = Some(n);
                        i = after + 1;
                    }
                }
                let p = get_arg(index, &mut next_arg).to_iv();
                spec.precision = if p >= 0 { Some(p as usize) } else { None };
            } else {
                let (n, after) = parse_number(format, i).unwrap_or((0, i));
                spec.precision = Some(n);
                i = after;
            }
        }
        // size modifiers; Perl has no double for `h hh j z t`, so a float
        // conversion after one is invalid and copied verbatim
        let mut float_size_ok = true;
        if i < format.len() {
            if matches!(format[i], b'h' | b'j' | b'z' | b't') {
                float_size_ok = false;
            }
            match format[i] {
                b'h' => {
                    if i + 1 < format.len() && format[i + 1] == b'h' {
                        spec.size = Size::Char;
                        i += 2;
                    } else {
                        spec.size = Size::Short;
                        i += 1;
                    }
                }
                b'l' => {
                    i += 1;
                    if i < format.len() && format[i] == b'l' {
                        i += 1;
                    }
                }
                b'q' | b'L' | b'j' | b'z' | b't' | b'V' => i += 1,
                _ => {}
            }
        }
        if i >= format.len() {
            out.extend_from_slice(&format[start..]);
            break;
        }
        let conv = format[i];
        i += 1;
        match conv {
            b'%' => {
                pad(&mut out, b"%", &spec, b"");
            }
            b'c' => {
                let arg = get_arg(explicit, &mut next_arg);
                if arg.is_infnan() {
                    let what = format_percent_g(arg.to_nv());
                    return Err(PerlError::Die(format!("Cannot printf {what} with 'c'")));
                }
                let code = arg.to_iv();
                if !(0..=255).contains(&code) {
                    return Err(PerlError::Unsupported(format!("sprintf %c of {code}")));
                }
                pad(&mut out, &[code as u8], &spec, b"");
            }
            b's' => {
                let arg = get_arg(explicit, &mut next_arg);
                let s = arg.to_bytes();
                let s = match spec.precision {
                    Some(p) if p < s.len() => &s[..p],
                    _ => &s[..],
                };
                pad(&mut out, s, &spec, b"");
            }
            b'd' | b'i' | b'D' | b'u' | b'U' | b'o' | b'O' | b'x' | b'X' | b'b' | b'B' => {
                let arg = get_arg(explicit, &mut next_arg);
                format_integer(&mut out, conv, &arg, &spec);
            }
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' if !float_size_ok => {
                out.extend_from_slice(&format[start..i]);
                next_arg = args_before;
            }
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' => {
                let arg = get_arg(explicit, &mut next_arg);
                format_float(&mut out, conv, arg.to_nv(), &spec);
            }
            b'a' | b'A' | b'n' => {
                return Err(PerlError::Unsupported(format!("sprintf %{}", conv as char)));
            }
            _ => {
                out.extend_from_slice(&format[start..i]);
                next_arg = args_before;
            }
        }
    }
    Ok(out)
}

fn is_vector_star(format: &[u8], i: usize) -> bool {
    // `%*vd`: a custom join string for the vector flag
    let mut j = i + 1;
    while j < format.len() && format[j].is_ascii_digit() {
        j += 1;
    }
    if j < format.len() && format[j] == b'$' {
        j += 1;
    }
    j < format.len() && format[j] == b'v'
}

fn parse_number(s: &[u8], i: usize) -> Option<(usize, usize)> {
    let mut j = i;
    while j < s.len() && s[j].is_ascii_digit() {
        j += 1;
    }
    if j == i {
        return None;
    }
    let n = std::str::from_utf8(&s[i..j])
        .expect("digits")
        .parse::<usize>()
        .unwrap_or(usize::MAX);
    Some((n, j))
}

/// Pad `body` (preceded by `prefix`, such as a sign or `0x`) to the width.
fn pad(out: &mut Vec<u8>, body: &[u8], spec: &Spec, prefix: &[u8]) {
    let len = prefix.len() + body.len();
    let fill = spec.width.saturating_sub(len);
    if spec.minus {
        out.extend_from_slice(prefix);
        out.extend_from_slice(body);
        out.extend(std::iter::repeat_n(b' ', fill));
    } else if spec.zero {
        out.extend_from_slice(prefix);
        out.extend(std::iter::repeat_n(b'0', fill));
        out.extend_from_slice(body);
    } else {
        out.extend(std::iter::repeat_n(b' ', fill));
        out.extend_from_slice(prefix);
        out.extend_from_slice(body);
    }
}

fn format_integer(out: &mut Vec<u8>, conv: u8, arg: &Scalar, spec: &Spec) {
    if arg.is_infnan() {
        // Perl prints an infinite or NaN integer argument as a float does.
        format_float(out, b'g', arg.to_nv(), spec);
        return;
    }
    let signed = matches!(conv, b'd' | b'i' | b'D');
    let (negative, magnitude): (bool, u64) = if signed {
        let iv = arg.to_iv();
        let iv = match spec.size {
            Size::Char => iv as i8 as i64,
            Size::Short => iv as i16 as i64,
            Size::Default => iv,
        };
        (iv < 0, iv.unsigned_abs())
    } else {
        let uv = arg.to_uv();
        let uv = match spec.size {
            Size::Char => uv as u8 as u64,
            Size::Short => uv as u16 as u64,
            Size::Default => uv,
        };
        (false, uv)
    };
    let digits = match conv {
        b'o' | b'O' => format!("{magnitude:o}"),
        b'x' => format!("{magnitude:x}"),
        b'X' => format!("{magnitude:X}"),
        b'b' | b'B' => format!("{magnitude:b}"),
        _ => magnitude.to_string(),
    };
    let mut body = if spec.precision == Some(0) && magnitude == 0 {
        String::new()
    } else {
        digits
    };
    if let Some(p) = spec.precision {
        if body.len() < p {
            body = format!("{}{}", "0".repeat(p - body.len()), body);
        }
    }
    let mut prefix = String::new();
    if negative {
        prefix.push('-');
    } else if signed && spec.plus {
        prefix.push('+');
    } else if signed && spec.space {
        prefix.push(' ');
    }
    if spec.alt {
        match conv {
            // `#` makes the first octal digit a 0, even for a zero value
            // with precision 0
            b'o' | b'O' if !body.starts_with('0') => body.insert(0, '0'),
            b'x' if magnitude != 0 => prefix.push_str("0x"),
            b'X' if magnitude != 0 => prefix.push_str("0X"),
            b'b' if magnitude != 0 => prefix.push_str("0b"),
            b'B' if magnitude != 0 => prefix.push_str("0B"),
            _ => {}
        }
    }
    let spec = Spec {
        zero: spec.zero && spec.precision.is_none(),
        ..*spec
    };
    pad(out, body.as_bytes(), &spec, prefix.as_bytes());
}

fn format_float(out: &mut Vec<u8>, conv: u8, f: f64, spec: &Spec) {
    if let Some(s) = infnan(f) {
        // S_infnan_2pv: `+` (also for the space flag) only before a
        // positive infinity, never before NaN; the `0` flag pads to the
        // left of the sign.
        let mut body = String::new();
        if f == f64::INFINITY && (spec.plus || spec.space) {
            body.push('+');
        }
        body.push_str(s);
        pad(out, body.as_bytes(), spec, b"");
        return;
    }
    let mut prefix = String::new();
    if f.is_sign_negative() {
        prefix.push('-');
    } else if spec.plus {
        prefix.push('+');
    } else if spec.space {
        prefix.push(' ');
    }
    let p = spec.precision.unwrap_or(6);
    let x = f.abs();
    let body = match conv {
        b'e' => format_e(x, p, false, spec.alt),
        b'E' => format_e(x, p, true, spec.alt),
        b'f' | b'F' => format_f(x, p, spec.alt),
        b'g' => format_g(x, p, false, spec.alt),
        _ => format_g(x, p, true, spec.alt),
    };
    pad(out, body.as_bytes(), spec, prefix.as_bytes());
}
