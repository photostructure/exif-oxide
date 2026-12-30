//! Perl builtins on scalars (pp.c, pp_hot.c, pp_sort.c), byte-string
//! semantics: no `use locale`, no `use utf8`, no `unicode_strings`, so case
//! mapping and `isSPACE` are ASCII-only.

use super::scalar::{is_space, Num, PerlError, Scalar};

/// `defined $x`
pub fn defined(x: &Scalar) -> Scalar {
    Scalar::from_bool(x.is_defined())
}

/// `length $x`: bytes of the string value; undef for undef.
pub fn length(x: &Scalar) -> Scalar {
    match x {
        Scalar::Undef => Scalar::Undef,
        _ => Scalar::Int(x.to_bytes().len() as i64),
    }
}

/// `substr($s, $pos)` or `substr($s, $pos, $len)` (`translate_substr_offsets`
/// in pp.c): negative positions count from the end, a negative length
/// leaves that many bytes off the end, and a start past the end gives
/// undef.
pub fn substr(s: &Scalar, pos: &Scalar, len: Option<&Scalar>) -> Scalar {
    let bytes = s.to_bytes();
    let curlen = bytes.len() as i128;
    let mut pos1 = substr_offset(pos);
    if pos1 < 0 && curlen > 0 {
        pos1 += curlen;
    }
    if pos1 > curlen {
        return Scalar::Undef;
    }
    let mut pos2 = match len {
        Some(len) => {
            let len = substr_offset(len);
            if len < 0 {
                curlen + len
            } else if pos1 < 0 {
                pos1 + len
            } else {
                (pos1 + len).min(curlen)
            }
        }
        None => curlen,
    };
    if pos2 < 0 {
        if pos1 < 0 {
            return Scalar::Undef;
        }
        pos2 = 0;
    } else if pos1 < 0 {
        pos1 = 0;
    }
    let pos2 = pos2.max(pos1).min(curlen);
    Scalar::Str(bytes[pos1 as usize..pos2 as usize].to_vec())
}

/// A `substr` offset or length as pp_substr reads it: `SvIV`, kept
/// unsigned when the value is a UV (`SvIOK_UV`), so 2**64-1 is a huge
/// positive offset, not -1.
fn substr_offset(x: &Scalar) -> i128 {
    match x.num() {
        Num::UV(u) => u as i128,
        _ => x.to_iv() as i128,
    }
}

/// `index($str, $substr)` / `index($str, $substr, $pos)`: the position is
/// clamped to the string; -1 when not found.
pub fn index(s: &Scalar, sub: &Scalar, pos: Option<&Scalar>) -> Scalar {
    let big = s.to_bytes();
    let little = sub.to_bytes();
    let offset = pos.map_or(0, |p| p.to_iv()).clamp(0, big.len() as i64) as usize;
    let found = if little.is_empty() {
        Some(offset)
    } else {
        big[offset..]
            .windows(little.len())
            .position(|w| w == &little[..])
            .map(|p| p + offset)
    };
    Scalar::Int(found.map_or(-1, |p| p as i64))
}

/// `join($sep, @list)`
pub fn join(sep: &Scalar, items: &[Scalar]) -> Scalar {
    let sep = sep.to_bytes();
    let mut out = Vec::new();
    for (k, item) in items.iter().enumerate() {
        if k > 0 {
            out.extend_from_slice(&sep);
        }
        out.extend_from_slice(&item.to_bytes());
    }
    Scalar::Str(out)
}

/// `uc $x` (ASCII letters only)
pub fn uc(x: &Scalar) -> Scalar {
    Scalar::Str(x.to_bytes().to_ascii_uppercase())
}

/// `lc $x` (ASCII letters only)
pub fn lc(x: &Scalar) -> Scalar {
    Scalar::Str(x.to_bytes().to_ascii_lowercase())
}

/// `ucfirst $x`
pub fn ucfirst(x: &Scalar) -> Scalar {
    let mut s = x.to_bytes().into_owned();
    if let Some(first) = s.first_mut() {
        first.make_ascii_uppercase();
    }
    Scalar::Str(s)
}

/// `ord $x`: the first byte, or 0 for an empty string.
pub fn ord(x: &Scalar) -> Scalar {
    Scalar::Int(x.to_bytes().first().map_or(0, |&b| b as i64))
}

/// `chr $n` for 0..=255. Larger or negative codes make a character string
/// in Perl, which this byte-string port does not model.
pub fn chr(n: &Scalar) -> Result<Scalar, PerlError> {
    if n.is_infnan() {
        let what = super::sprintf::format_percent_g(n.to_nv());
        return Err(PerlError::Die(format!("Cannot chr {what}")));
    }
    let code = n.to_iv();
    if !(0..=255).contains(&code) {
        return Err(PerlError::Unsupported(format!(
            "chr({code}) makes a character string"
        )));
    }
    Ok(Scalar::Str(vec![code as u8]))
}

/// `hex $x` (`grok_hex`): an optional `0x`/`x` prefix, hex digits with
/// single underscores between them, stopping at the first other byte; an
/// integer, or a double once the value passes `u64::MAX`.
pub fn hex(x: &Scalar) -> Scalar {
    let s = x.to_bytes();
    let mut i = 0;
    if s.len() >= 2 && s[0] == b'0' && (s[1] == b'x' || s[1] == b'X') {
        i = 2;
    } else if !s.is_empty() && (s[0] == b'x' || s[0] == b'X') {
        i = 1;
    }
    let mut value: u64 = 0;
    let mut nv: Option<f64> = None;
    while i < s.len() {
        let digit = match s[i] {
            c @ b'0'..=b'9' => c - b'0',
            c @ b'a'..=b'f' => c - b'a' + 10,
            c @ b'A'..=b'F' => c - b'A' + 10,
            b'_' if i + 1 < s.len() && s[i + 1].is_ascii_hexdigit() => {
                i += 1;
                continue;
            }
            _ => break,
        };
        match nv {
            Some(f) => nv = Some(f * 16.0 + digit as f64),
            None => {
                if value > u64::MAX >> 4 {
                    nv = Some(value as f64 * 16.0 + digit as f64);
                } else {
                    value = (value << 4) | digit as u64;
                }
            }
        }
        i += 1;
    }
    match nv {
        Some(f) => Scalar::Float(f),
        None => Scalar::from_uv(value),
    }
}

/// `int $x`
pub fn int(x: &Scalar) -> Scalar {
    x.int()
}

/// `abs $x`
pub fn abs(x: &Scalar) -> Scalar {
    x.abs()
}

/// `exp $x`
pub fn exp(x: &Scalar) -> Scalar {
    Scalar::Float(x.to_nv().exp())
}

/// `log $x`; dies for zero and negative arguments, as Perl does.
pub fn log(x: &Scalar) -> Result<Scalar, PerlError> {
    let f = x.to_nv();
    if f <= 0.0 {
        return Err(PerlError::Die(format!(
            "Can't take log of {}",
            super::sprintf::format_percent_g(f)
        )));
    }
    Ok(Scalar::Float(f.ln()))
}

/// `sqrt $x`; dies for negative arguments.
pub fn sqrt(x: &Scalar) -> Result<Scalar, PerlError> {
    let f = x.to_nv();
    if f < 0.0 {
        return Err(PerlError::Die(format!(
            "Can't take sqrt of {}",
            super::sprintf::format_percent_g(f)
        )));
    }
    Ok(Scalar::Float(f.sqrt()))
}

/// `sin $x`
pub fn sin(x: &Scalar) -> Scalar {
    Scalar::Float(x.to_nv().sin())
}

/// `cos $x`
pub fn cos(x: &Scalar) -> Scalar {
    Scalar::Float(x.to_nv().cos())
}

/// `atan2($y, $x)`
pub fn atan2(y: &Scalar, x: &Scalar) -> Scalar {
    Scalar::Float(y.to_nv().atan2(x.to_nv()))
}

/// `reverse @list` in list context.
pub fn reverse_list(items: &[Scalar]) -> Vec<Scalar> {
    items.iter().rev().cloned().collect()
}

/// `reverse @list` in scalar context: the concatenation, reversed bytewise.
pub fn reverse_scalar(items: &[Scalar]) -> Scalar {
    let mut s: Vec<u8> = items
        .iter()
        .flat_map(|x| x.to_bytes().into_owned())
        .collect();
    s.reverse();
    Scalar::Str(s)
}

/// `sort @list` with no block: string order (`cmp`), stable.
pub fn sort_str(items: &[Scalar]) -> Vec<Scalar> {
    let mut v = items.to_vec();
    v.sort_by(|a, b| a.str_cmp(b));
    v
}

/// One regex match, in byte offsets: the whole match and each capture
/// group (`None` for a group that did not take part).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    pub groups: Vec<Option<(usize, usize)>>,
}

/// A compiled pattern, as `split` needs it: [`LiteralMatcher`] for a fixed
/// byte string, and the regex engine's pattern (`crate::regex::split`).
pub trait Matcher {
    /// The leftmost match that starts at or after `pos` and ends at or after
    /// `min_end`, trying other alternatives at a start position before
    /// moving on (Perl's `minend` argument to `regexec`). `split` passes
    /// `min_end = pos + 1`, so a pattern can't match empty where the last
    /// field ended.
    /// Errors are the regex engine's (`crate::regex`).
    fn find_at(
        &self,
        haystack: &[u8],
        pos: usize,
        min_end: usize,
    ) -> Result<Option<Match>, PerlError>;
}

/// A pattern that is a fixed byte string, such as `split /,/` or `split
/// /\0/`. The empty string is `split //`.
pub struct LiteralMatcher(pub Vec<u8>);

impl Matcher for LiteralMatcher {
    fn find_at(
        &self,
        haystack: &[u8],
        pos: usize,
        min_end: usize,
    ) -> Result<Option<Match>, PerlError> {
        let needle = &self.0;
        let first = pos.max(min_end.saturating_sub(needle.len()));
        if first + needle.len() > haystack.len() {
            return Ok(None);
        }
        Ok((first..=haystack.len() - needle.len())
            .find(|&p| &haystack[p..p + needle.len()] == needle.as_slice())
            .map(|p| Match {
                start: p,
                end: p + needle.len(),
                groups: Vec::new(),
            }))
    }
}

/// `split /PATTERN/, $s, $limit` (pp_split): capture groups add fields
/// (undef for a group that didn't match); a limit of 0 drops trailing
/// empty fields, a negative limit keeps them, a positive limit caps the
/// field count. An empty string gives no fields. `split ' '` is
/// [`split_awk`], not this; Perl's `split /^/` (treated as `/^/m`) is up to
/// the matcher.
pub fn split(pattern: &dyn Matcher, s: &Scalar, limit: i64) -> Result<Vec<Scalar>, PerlError> {
    let bytes = s.to_bytes();
    let strend = bytes.len();
    let mut fields = Vec::new();
    let mut start = 0;
    let mut remaining = if limit > 0 { limit } else { i64::MAX };
    loop {
        if start >= strend {
            break;
        }
        remaining -= 1;
        if remaining == 0 {
            break;
        }
        let Some(m) = pattern.find_at(&bytes, start, start + 1)? else {
            break;
        };
        fields.push(Scalar::Str(bytes[start..m.start].to_vec()));
        for g in &m.groups {
            fields.push(match g {
                Some((a, b)) => Scalar::Str(bytes[*a..*b].to_vec()),
                None => Scalar::Undef,
            });
        }
        start = m.end;
    }
    Ok(finish_split(&bytes, start, fields, limit))
}

/// `split ' ', $s, $limit`: skip leading whitespace, then split on runs of
/// whitespace (`isSPACE`: space, `\t \n \r \f`, vertical tab).
pub fn split_awk(s: &Scalar, limit: i64) -> Vec<Scalar> {
    let bytes = s.to_bytes();
    let strend = bytes.len();
    let mut start = 0;
    while start < strend && is_space(bytes[start]) {
        start += 1;
    }
    let mut fields = Vec::new();
    let mut remaining = if limit > 0 { limit } else { i64::MAX };
    loop {
        remaining -= 1;
        if remaining == 0 {
            break;
        }
        let mut m = start;
        while m < strend && !is_space(bytes[m]) {
            m += 1;
        }
        if m >= strend {
            break;
        }
        fields.push(Scalar::Str(bytes[start..m].to_vec()));
        start = m + 1;
        while start < strend && is_space(bytes[start]) {
            start += 1;
        }
    }
    finish_split(&bytes, start, fields, limit)
}

/// The end of pp_split: keep the field after the last delimiter, or drop
/// trailing empty fields when there is no limit.
fn finish_split(bytes: &[u8], start: usize, mut fields: Vec<Scalar>, limit: i64) -> Vec<Scalar> {
    if start < bytes.len() || (!fields.is_empty() && limit != 0) {
        fields.push(Scalar::Str(bytes[start..].to_vec()));
    } else if limit == 0 {
        while fields
            .last()
            .is_some_and(|f| !f.is_defined() || f.to_bytes().is_empty())
        {
            fields.pop();
        }
    }
    fields
}
