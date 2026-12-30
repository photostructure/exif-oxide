//! Perl's `pack` and `unpack` (pp_pack.c) for the template letters ExifTool
//! uses: `a A Z b B h H c C s S l L q Q j J n N v V f d F x X`, the `<`,
//! `>` and `!` modifiers, counts and `*`, and `( )` groups; `u` only in
//! `unpack`. Whitespace in a template is ignored. Other letters (`U`, `w`,
//! `@`, `/`, `p`, ...) return [`PerlError::Unsupported`].
//!
//! Native byte order and sizes are the host's, as in the perl that runs
//! ExifTool on the same machine: `s S` are 16-bit, `l L i I` 32-bit, `q Q j
//! J` 64-bit, and `s! S!`/`l! L!`/`i! I!` are C's `short`/`long`/`int`
//! (`long` is 64-bit on the Unix targets this crate builds for).

use super::scalar::{PerlError, Scalar};

#[derive(Clone, Copy, PartialEq)]
enum Endian {
    Native,
    Little,
    Big,
}

#[derive(Clone, Copy, PartialEq)]
enum Count {
    One,
    N(usize),
    Star,
}

enum Item {
    Letter {
        letter: u8,
        bang: bool,
        endian: Endian,
        count: Count,
    },
    Group {
        items: Vec<Item>,
        count: Count,
    },
}

fn unsupported(what: String) -> PerlError {
    PerlError::Unsupported(what)
}

fn parse_template(t: &[u8]) -> Result<Vec<Item>, PerlError> {
    let mut pos = 0;
    let items = parse_items(t, &mut pos, false)?;
    Ok(items)
}

fn parse_items(t: &[u8], pos: &mut usize, in_group: bool) -> Result<Vec<Item>, PerlError> {
    let mut items = Vec::new();
    while *pos < t.len() {
        let c = t[*pos];
        *pos += 1;
        match c {
            b' ' | b'\t' | b'\n' | b'\r' | 0x0c => continue,
            b'#' => {
                while *pos < t.len() && t[*pos] != b'\n' {
                    *pos += 1;
                }
            }
            b'(' => {
                let inner = parse_items(t, pos, true)?;
                let count = parse_count(t, pos)?;
                items.push(Item::Group {
                    items: inner,
                    count,
                });
            }
            b')' if in_group => return Ok(items),
            b'a' | b'A' | b'Z' | b'b' | b'B' | b'h' | b'H' | b'c' | b'C' | b's' | b'S' | b'l'
            | b'L' | b'q' | b'Q' | b'j' | b'J' | b'i' | b'I' | b'n' | b'N' | b'v' | b'V' | b'f'
            | b'd' | b'F' | b'x' | b'X' | b'u' => {
                let mut bang = false;
                let mut endian = Endian::Native;
                while *pos < t.len() && matches!(t[*pos], b'!' | b'<' | b'>') {
                    match t[*pos] {
                        b'!' => bang = true,
                        b'<' => endian = Endian::Little,
                        _ => endian = Endian::Big,
                    }
                    *pos += 1;
                }
                let count = parse_count(t, pos)?;
                items.push(Item::Letter {
                    letter: c,
                    bang,
                    endian,
                    count,
                });
            }
            _ => return Err(unsupported(format!("pack template letter '{}'", c as char))),
        }
    }
    if in_group {
        return Err(PerlError::Die(
            "No group ending character ')' found in template".into(),
        ));
    }
    Ok(items)
}

fn parse_count(t: &[u8], pos: &mut usize) -> Result<Count, PerlError> {
    if *pos < t.len() && t[*pos] == b'*' {
        *pos += 1;
        return Ok(Count::Star);
    }
    if *pos < t.len() && t[*pos] == b'[' {
        return Err(unsupported("pack count in brackets".into()));
    }
    let start = *pos;
    while *pos < t.len() && t[*pos].is_ascii_digit() {
        *pos += 1;
    }
    if *pos == start {
        return Ok(Count::One);
    }
    let n = std::str::from_utf8(&t[start..*pos])
        .expect("digits")
        .parse::<usize>()
        .map_err(|_| PerlError::Die("pack/unpack repeat count overflow".into()))?;
    Ok(Count::N(n))
}

/// Size in bytes of a numeric letter, with whether it is signed and
/// whether it is a float.
fn numeric_size(letter: u8, bang: bool) -> Option<(usize, bool, bool)> {
    Some(match letter {
        b'c' => (1, true, false),
        b'C' => (1, false, false),
        b's' => (2, true, false),
        b'S' => (2, false, false),
        b'l' if bang => (std::mem::size_of::<std::ffi::c_long>(), true, false),
        b'L' if bang => (std::mem::size_of::<std::ffi::c_ulong>(), false, false),
        b'l' | b'i' => (4, true, false),
        b'L' | b'I' => (4, false, false),
        b'q' | b'j' => (8, true, false),
        b'Q' | b'J' => (8, false, false),
        // n N v V are unsigned; with `!` they are signed
        b'n' => (2, bang, false),
        b'v' => (2, bang, false),
        b'N' => (4, bang, false),
        b'V' => (4, bang, false),
        b'f' => (4, true, true),
        b'd' | b'F' => (8, true, true),
        _ => return None,
    })
}

fn byte_order(letter: u8, endian: Endian) -> Endian {
    match letter {
        b'n' | b'N' => Endian::Big,
        b'v' | b'V' => Endian::Little,
        _ => match endian {
            Endian::Native if cfg!(target_endian = "big") => Endian::Big,
            Endian::Native => Endian::Little,
            e => e,
        },
    }
}

/// `unpack($template, $data)` in list context.
pub fn unpack(template: &[u8], data: &[u8]) -> Result<Vec<Scalar>, PerlError> {
    let items = parse_template(template)?;
    let mut pos = 0;
    let mut out = Vec::new();
    unpack_items(&items, data, &mut pos, &mut out, false)?;
    Ok(out)
}

/// `unpack($template, $data)` in scalar context: the first value the
/// template produces, or undef.
///
/// Perl stops after the first value and runs each group once
/// (`unpack_only_one` in pp_pack.c), so later template items can't die.
pub fn unpack_scalar(template: &[u8], data: &[u8]) -> Result<Scalar, PerlError> {
    let items = parse_template(template)?;
    let mut pos = 0;
    let mut out = Vec::new();
    unpack_items(&items, data, &mut pos, &mut out, true)?;
    Ok(out.into_iter().next().unwrap_or(Scalar::Undef))
}

fn unpack_items(
    items: &[Item],
    data: &[u8],
    pos: &mut usize,
    out: &mut Vec<Scalar>,
    only_one: bool,
) -> Result<(), PerlError> {
    for item in items {
        if only_one && !out.is_empty() {
            return Ok(());
        }
        match item {
            Item::Group { items, count } => {
                let repeat = match count {
                    Count::N(0) => 0,
                    _ if only_one => 1,
                    Count::Star => usize::MAX,
                    Count::One => 1,
                    Count::N(n) => *n,
                };
                for _ in 0..repeat {
                    if *count == Count::Star && *pos >= data.len() {
                        break;
                    }
                    let before = *pos;
                    unpack_items(items, data, pos, out, only_one)?;
                    if *count == Count::Star && *pos == before {
                        break;
                    }
                }
            }
            Item::Letter {
                letter,
                bang,
                endian,
                count,
            } => unpack_letter(*letter, *bang, *endian, *count, data, pos, out)?,
        }
    }
    Ok(())
}

fn unpack_letter(
    letter: u8,
    bang: bool,
    endian: Endian,
    count: Count,
    data: &[u8],
    pos: &mut usize,
    out: &mut Vec<Scalar>,
) -> Result<(), PerlError> {
    let remaining = data.len() - *pos;
    match letter {
        b'a' | b'A' | b'Z' => {
            let len = match count {
                Count::One => 1.min(remaining),
                Count::N(n) => n.min(remaining),
                Count::Star => remaining,
            };
            let field = &data[*pos..*pos + len];
            let value = match letter {
                b'a' => field.to_vec(),
                b'A' => {
                    let end = field
                        .iter()
                        .rposition(|&b| !(b == 0 || super::scalar::is_space(b)))
                        .map_or(0, |i| i + 1);
                    field[..end].to_vec()
                }
                _ => {
                    let nul = field.iter().position(|&b| b == 0);
                    if count == Count::Star {
                        // Z* consumes through the NUL
                        let end = nul.unwrap_or(len);
                        *pos += (end + 1).min(remaining);
                        out.push(Scalar::Str(field[..end].to_vec()));
                        return Ok(());
                    }
                    field[..nul.unwrap_or(len)].to_vec()
                }
            };
            *pos += len;
            out.push(Scalar::Str(value));
        }
        b'h' | b'H' | b'b' | b'B' => {
            let per_byte = if matches!(letter, b'h' | b'H') { 2 } else { 8 };
            let available = remaining * per_byte;
            let n = match count {
                Count::One => 1.min(available),
                Count::N(n) => n.min(available),
                Count::Star => available,
            };
            let mut s = Vec::with_capacity(n);
            for k in 0..n {
                let byte = data[*pos + k / per_byte];
                let ch = match letter {
                    b'H' => hex_digit(if k % 2 == 0 { byte >> 4 } else { byte & 0xf }),
                    b'h' => hex_digit(if k % 2 == 0 { byte & 0xf } else { byte >> 4 }),
                    b'B' => b'0' + ((byte >> (7 - k % 8)) & 1),
                    _ => b'0' + ((byte >> (k % 8)) & 1),
                };
                s.push(ch);
            }
            *pos += n.div_ceil(per_byte);
            out.push(Scalar::Str(s));
        }
        b'x' => {
            let n = match count {
                Count::One => 1,
                Count::N(n) => n,
                Count::Star => remaining,
            };
            if n > remaining {
                return Err(PerlError::Die("'x' outside of string in unpack".into()));
            }
            *pos += n;
        }
        b'X' => {
            let n = match count {
                Count::One => 1,
                Count::N(n) => n,
                Count::Star => 0,
            };
            if n > *pos {
                return Err(PerlError::Die("'X' outside of string in unpack".into()));
            }
            *pos -= n;
        }
        b'u' => {
            // uuencoded lines: a length byte, then 4 characters for 3 bytes
            // (the count is ignored)
            let is_uuchar = |b: u8| (b' '..b'a').contains(&b);
            let six_bits = |b: u8| usize::from(b.wrapping_sub(b' ') & 0x3f);
            let mut value = Vec::new();
            // (Perl's value is undef until a buffer of at least 1 byte is
            // reserved for it or a byte is added)
            let reserved = remaining * 3 / 4;
            while *pos < data.len() && data[*pos] != b' ' && is_uuchar(data[*pos]) {
                let mut len = six_bits(data[*pos]);
                *pos += 1;
                // (missing characters count as zeros)
                while len > 0 {
                    let mut hunk = 0;
                    for _ in 0..4 {
                        hunk <<= 6;
                        if data.get(*pos).is_some_and(|&b| is_uuchar(b)) {
                            hunk |= six_bits(data[*pos]);
                            *pos += 1;
                        }
                    }
                    let bytes = [(hunk >> 16) as u8, (hunk >> 8) as u8, hunk as u8];
                    value.extend(&bytes[..len.min(3)]);
                    len = len.saturating_sub(3);
                }
                if data.get(*pos) == Some(&b'\n') {
                    *pos += 1;
                } else if data.get(*pos + 1) == Some(&b'\n') {
                    *pos += 2; // possible checksum byte
                }
            }
            out.push(if reserved == 0 && value.is_empty() {
                Scalar::Undef
            } else {
                Scalar::Str(value)
            });
        }
        _ => {
            let (size, signed, float) = numeric_size(letter, bang).expect("numeric letter");
            let fit = remaining / size;
            let n = match count {
                Count::One => 1.min(fit),
                Count::N(n) => n.min(fit),
                Count::Star => fit,
            };
            let order = byte_order(letter, endian);
            for _ in 0..n {
                let mut bytes = [0u8; 8];
                bytes[..size].copy_from_slice(&data[*pos..*pos + size]);
                *pos += size;
                if order == Endian::Big {
                    bytes[..size].reverse();
                }
                // `bytes` now holds the value little-endian
                let raw = u64::from_le_bytes(bytes);
                let value = if float {
                    if size == 4 {
                        Scalar::Float(f32::from_bits(raw as u32) as f64)
                    } else {
                        Scalar::Float(f64::from_bits(raw))
                    }
                } else if signed {
                    let shift = 64 - 8 * size as u32;
                    Scalar::Int(((raw << shift) as i64) >> shift)
                } else {
                    Scalar::from_uv(raw)
                };
                out.push(value);
            }
        }
    }
    Ok(())
}

fn hex_digit(n: u8) -> u8 {
    b"0123456789abcdef"[n as usize]
}

/// `pack($template, @args)`. Missing arguments are undef (0 or `""`).
pub fn pack(template: &[u8], args: &[Scalar]) -> Result<Vec<u8>, PerlError> {
    let items = parse_template(template)?;
    let mut out = Vec::new();
    let mut next = 0;
    pack_items(&items, args, &mut next, &mut out)?;
    Ok(out)
}

fn pack_items(
    items: &[Item],
    args: &[Scalar],
    next: &mut usize,
    out: &mut Vec<u8>,
) -> Result<(), PerlError> {
    for item in items {
        match item {
            Item::Group { items, count } => match count {
                Count::Star => {
                    while *next < args.len() {
                        pack_items(items, args, next, out)?;
                    }
                }
                _ => {
                    let n = if let Count::N(n) = count { *n } else { 1 };
                    for _ in 0..n {
                        pack_items(items, args, next, out)?;
                    }
                }
            },
            Item::Letter {
                letter,
                bang,
                endian,
                count,
            } => pack_letter(*letter, *bang, *endian, *count, args, next, out)?,
        }
    }
    Ok(())
}

fn take(args: &[Scalar], next: &mut usize) -> Scalar {
    let v = args.get(*next).cloned().unwrap_or(Scalar::Undef);
    *next += 1;
    v
}

fn pack_letter(
    letter: u8,
    bang: bool,
    endian: Endian,
    count: Count,
    args: &[Scalar],
    next: &mut usize,
    out: &mut Vec<u8>,
) -> Result<(), PerlError> {
    match letter {
        b'u' => return Err(unsupported("pack template letter 'u'".into())),
        b'a' | b'A' | b'Z' => {
            let s = take(args, next).to_bytes().into_owned();
            match count {
                Count::Star => {
                    out.extend_from_slice(&s);
                    if letter == b'Z' {
                        out.push(0);
                    }
                }
                _ => {
                    let n = if let Count::N(n) = count { n } else { 1 };
                    let keep = if letter == b'Z' {
                        n.saturating_sub(1).min(s.len())
                    } else {
                        n.min(s.len())
                    };
                    out.extend_from_slice(&s[..keep]);
                    let fill = if letter == b'A' { b' ' } else { 0 };
                    out.extend(std::iter::repeat_n(fill, n - keep));
                }
            }
        }
        b'h' | b'H' | b'b' | b'B' => {
            let s = take(args, next).to_bytes().into_owned();
            let n = match count {
                Count::One => 1,
                Count::N(n) => n,
                Count::Star => s.len(),
            };
            let per_byte = if matches!(letter, b'h' | b'H') { 2 } else { 8 };
            let mut bytes = vec![0u8; n.div_ceil(per_byte)];
            for k in 0..n.min(s.len()) {
                let ch = s[k];
                match letter {
                    b'H' | b'h' => {
                        let nybble = if ch.is_ascii_alphabetic() {
                            ((ch & 15) + 9) & 15
                        } else {
                            ch & 15
                        };
                        let high = (k % 2 == 0) == (letter == b'H');
                        bytes[k / 2] |= if high { nybble << 4 } else { nybble };
                    }
                    _ => {
                        if ch & 1 != 0 {
                            let bit = if letter == b'B' { 7 - k % 8 } else { k % 8 };
                            bytes[k / 8] |= 1 << bit;
                        }
                    }
                }
            }
            out.extend_from_slice(&bytes);
        }
        b'x' => {
            let n = match count {
                Count::One => 1,
                Count::N(n) => n,
                Count::Star => 0,
            };
            out.extend(std::iter::repeat_n(0u8, n));
        }
        b'X' => {
            let n = match count {
                Count::One => 1,
                Count::N(n) => n,
                Count::Star => 0,
            };
            if n > out.len() {
                return Err(PerlError::Die("'X' outside of string in pack".into()));
            }
            out.truncate(out.len() - n);
        }
        _ => {
            let (size, _signed, float) = numeric_size(letter, bang).expect("numeric letter");
            let n = match count {
                Count::One => 1,
                Count::N(n) => n,
                Count::Star => args.len().saturating_sub(*next),
            };
            let order = byte_order(letter, endian);
            for _ in 0..n {
                let arg = take(args, next);
                let mut bytes: Vec<u8> = if float {
                    let f = arg.to_nv();
                    if size == 4 {
                        (f as f32).to_le_bytes().to_vec()
                    } else {
                        f.to_le_bytes().to_vec()
                    }
                } else {
                    if arg.is_infnan() {
                        let what = super::sprintf::format_percent_g(arg.to_nv());
                        return Err(PerlError::Die(format!(
                            "Cannot pack {what} with '{}'",
                            letter as char
                        )));
                    }
                    arg.to_uv().to_le_bytes()[..size].to_vec()
                };
                if order == Endian::Big {
                    bytes.reverse();
                }
                out.extend_from_slice(&bytes);
            }
        }
    }
    Ok(())
}
