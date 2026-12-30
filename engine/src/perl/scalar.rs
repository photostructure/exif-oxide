//! The Perl scalar and its string, number and boolean conversions.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use super::sprintf::format_nv;

/// A Perl hash: byte-string keys to scalars.
///
/// Perl iterates a hash in an unspecified order; ExifTool sorts keys
/// wherever order reaches output (`sort keys`, `OrderedKeys`). A `BTreeMap`
/// iterates in byte order, which is what `sort keys %h` gives.
pub type PerlHash = BTreeMap<Vec<u8>, Scalar>;

/// A Perl scalar value.
///
/// Integers are split the way Perl splits them: [`Scalar::Int`] holds every
/// value that fits an IV (`i64`), and [`Scalar::UInt`] only values above
/// `i64::MAX` (Perl's UVs). [`Scalar::from_uv`] keeps that invariant.
///
/// References share their referent the way Perl references do: cloning a
/// `Scalar` that holds a reference clones the pointer, so a change made
/// through one copy is seen through every copy. A reference's numeric value
/// is its address and its string form is `HASH(0x...)`, as in Perl, so
/// ExifTool's `==`/`eq` comparisons of tag-information hashes work.
#[derive(Clone, Debug, Default)]
pub enum Scalar {
    #[default]
    Undef,
    /// An integer (Perl IV).
    Int(i64),
    /// An unsigned integer above `i64::MAX` (Perl UV).
    UInt(u64),
    /// A double (Perl NV).
    Float(f64),
    /// A byte string (Perl PV without the UTF-8 flag).
    Str(Vec<u8>),
    /// `\$x`; ExifTool's binary values are scalar references.
    ScalarRef(Rc<RefCell<Scalar>>),
    /// `[...]`
    ArrayRef(Rc<RefCell<Vec<Scalar>>>),
    /// `{...}`
    HashRef(Rc<RefCell<PerlHash>>),
    /// `\&Sub` or `sub {...}`, named by the fully qualified sub name or, for
    /// an anonymous sub, by its source location. Callers resolve the name to
    /// a Rust port; this module never calls it.
    CodeRef(Rc<str>),
}

/// The numeric view of a scalar that Perl's integer-preserving operators
/// use (`SvIV_please_nomg` in pp.c/pp_hot.c): an IV or UV when the value is
/// an integer Perl can hold exactly, otherwise an NV.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    IV(i64),
    UV(u64),
    NV(f64),
}

/// Why a Perl operation stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PerlError {
    /// Perl died with this message. The text is Perl's, without the
    /// trailing `" at FILE line N.\n"`, which is what ExifTool's
    /// `CleanWarning` keeps when it turns a die into a warning.
    Die(String),
    /// The operation needs a Perl feature this port does not implement
    /// (character strings, `%v` formats, an unported pack letter). The
    /// engine answers the whole request through real ExifTool instead.
    Unsupported(String),
}

impl fmt::Display for PerlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PerlError::Die(msg) => write!(f, "{msg}"),
            PerlError::Unsupported(what) => write!(f, "unsupported Perl feature: {what}"),
        }
    }
}

impl std::error::Error for PerlError {}

/// 2**53: integral doubles below this convert to integers exactly
/// (`NV_PRESERVES_UV_BITS` is 53 for IEEE doubles).
pub(crate) const NV_PRESERVES_UV_LIMIT: f64 = 9007199254740992.0;
/// `(NV)IV_MAX + 0.5`, which rounds to 2**63.
const IV_MAX_P1: f64 = 9223372036854775808.0;
/// `UV_MAX_P1`, 2**64.
pub(crate) const UV_MAX_P1: f64 = 18446744073709551616.0;

impl Scalar {
    /// `!!1`: Perl's true value, which prints as `1`.
    pub fn yes() -> Scalar {
        Scalar::Str(b"1".to_vec())
    }

    /// `!!0`: Perl's false value, which prints as the empty string and
    /// numifies to 0.
    pub fn no() -> Scalar {
        Scalar::Str(Vec::new())
    }

    pub fn from_bool(b: bool) -> Scalar {
        if b {
            Scalar::yes()
        } else {
            Scalar::no()
        }
    }

    /// An unsigned integer: [`Scalar::Int`] when it fits an IV, else
    /// [`Scalar::UInt`].
    pub fn from_uv(u: u64) -> Scalar {
        if u <= i64::MAX as u64 {
            Scalar::Int(u as i64)
        } else {
            Scalar::UInt(u)
        }
    }

    pub fn from_num(n: Num) -> Scalar {
        match n {
            Num::IV(i) => Scalar::Int(i),
            Num::UV(u) => Scalar::from_uv(u),
            Num::NV(f) => Scalar::Float(f),
        }
    }

    pub fn new_scalar_ref(value: Scalar) -> Scalar {
        Scalar::ScalarRef(Rc::new(RefCell::new(value)))
    }

    pub fn new_array(items: Vec<Scalar>) -> Scalar {
        Scalar::ArrayRef(Rc::new(RefCell::new(items)))
    }

    pub fn new_hash(hash: PerlHash) -> Scalar {
        Scalar::HashRef(Rc::new(RefCell::new(hash)))
    }

    /// `defined $x`
    pub fn is_defined(&self) -> bool {
        !matches!(self, Scalar::Undef)
    }

    /// `ref $x`: `SCALAR`, `ARRAY`, `HASH` or `CODE`, or `None` (Perl's
    /// empty string) for a non-reference.
    pub fn ref_type(&self) -> Option<&'static str> {
        match self {
            Scalar::ScalarRef(_) => Some("SCALAR"),
            Scalar::ArrayRef(_) => Some("ARRAY"),
            Scalar::HashRef(_) => Some("HASH"),
            Scalar::CodeRef(_) => Some("CODE"),
            _ => None,
        }
    }

    /// Perl's boolean test (`SvTRUE`): false for undef, `""`, `"0"` and
    /// numeric zero; true for everything else, including `"0.0"`, `"00"`,
    /// `" 0"` and NaN.
    pub fn is_true(&self) -> bool {
        match self {
            Scalar::Undef => false,
            Scalar::Int(i) => *i != 0,
            Scalar::UInt(_) => true,
            Scalar::Float(f) => *f != 0.0,
            Scalar::Str(s) => !(s.is_empty() || s.as_slice() == b"0"),
            Scalar::ScalarRef(_)
            | Scalar::ArrayRef(_)
            | Scalar::HashRef(_)
            | Scalar::CodeRef(_) => true,
        }
    }

    /// The string value (`SvPV`): integers in decimal, doubles with
    /// [`format_nv`] (`%.15g`, `Inf`, `NaN`, `0` for both zeros), undef as
    /// the empty string, references as `HASH(0x...)`.
    pub fn to_bytes(&self) -> Cow<'_, [u8]> {
        match self {
            Scalar::Undef => Cow::Borrowed(b""),
            Scalar::Str(s) => Cow::Borrowed(s),
            Scalar::Int(i) => Cow::Owned(i.to_string().into_bytes()),
            Scalar::UInt(u) => Cow::Owned(u.to_string().into_bytes()),
            Scalar::Float(f) => Cow::Owned(format_nv(*f).into_bytes()),
            _ => {
                let kind = self.ref_type().expect("reference");
                Cow::Owned(format!("{kind}(0x{:x})", self.address()).into_bytes())
            }
        }
    }

    /// The numeric value as a double (`SvNV`).
    pub fn to_nv(&self) -> f64 {
        match self {
            Scalar::Undef => 0.0,
            Scalar::Int(i) => *i as f64,
            Scalar::UInt(u) => *u as f64,
            Scalar::Float(f) => *f,
            Scalar::Str(s) => grok(s).nv,
            _ => self.address() as f64,
        }
    }

    /// The numeric value as an integer (`SvIV`): doubles truncate toward
    /// zero and saturate at `i64::MIN`; doubles at or above 2**63 go through
    /// `U_V`, so 1e20 gives -1 (`u64::MAX` reinterpreted), NaN 0.
    pub fn to_iv(&self) -> i64 {
        match self {
            Scalar::Undef => 0,
            Scalar::Int(i) => *i,
            Scalar::UInt(u) => *u as i64,
            Scalar::Float(f) => nv_to_iv(*f),
            Scalar::Str(s) => {
                let g = grok(s);
                match g.int_part {
                    Some(Num::IV(i)) => i,
                    Some(Num::UV(u)) => u as i64,
                    _ => nv_to_iv(g.nv),
                }
            }
            _ => self.address() as i64,
        }
    }

    /// The numeric value as an unsigned integer (`SvUV`): negative values
    /// wrap (two's complement), doubles truncate first, so -2.9 gives
    /// `u64::MAX - 1`.
    pub fn to_uv(&self) -> u64 {
        match self {
            Scalar::Undef => 0,
            Scalar::Int(i) => *i as u64,
            Scalar::UInt(u) => *u,
            Scalar::Float(f) => nv_to_uv(*f),
            Scalar::Str(s) => {
                let g = grok(s);
                match g.int_part {
                    Some(Num::IV(i)) => i as u64,
                    Some(Num::UV(u)) => u,
                    _ => nv_to_uv(g.nv),
                }
            }
            _ => self.address() as u64,
        }
    }

    /// The operand an integer-preserving operator (`+ - * / % ** == <=>`,
    /// `abs`, unary minus) sees, from `SvIV_please_nomg`:
    ///
    /// - integers stay integers;
    /// - doubles that are integral and below 2**53 in magnitude become IVs
    ///   (so `-0.0 + 0` is the integer 0);
    /// - strings that are a plain integer (`" 12 "`, `"-0"`, `"0 but
    ///   true"`) become IVs or UVs; strings with an exponent (`"1e3"`,
    ///   `"1e16"`) become IVs or UVs when their value is integral and fits
    ///   64 bits; strings with a decimal point and no exponent (`"12.0"`),
    ///   strings with trailing garbage (`"12abc"`) and `""` stay NVs;
    /// - undef is the NV 0.
    pub fn num(&self) -> Num {
        match self {
            Scalar::Undef => Num::NV(0.0),
            Scalar::Int(i) => Num::IV(*i),
            Scalar::UInt(u) => Num::UV(*u),
            Scalar::Float(f) => nv_operand(*f),
            Scalar::Str(s) => {
                let g = grok(s);
                match (g.int, g.kind) {
                    (Some(n), _) => n,
                    (None, GrokKind::Exponent) => exponent_operand(g.nv),
                    (None, _) => Num::NV(g.nv),
                }
            }
            _ => Num::UV(self.address() as u64),
        }
    }

    /// Whether Perl's pack and printf treat the value as an infinity or NaN
    /// (`isinfnansv`): a double that is one, or a string spelled as one.
    /// `"1e400"` is not, though it numifies to infinity.
    pub(crate) fn is_infnan(&self) -> bool {
        match self {
            Scalar::Float(f) => !f.is_finite(),
            Scalar::Str(s) => grok(s).infnan,
            _ => false,
        }
    }

    /// True for a value Perl treats as a number in the string-or-number
    /// decision of the bit operators (`SvNIOKp`): integers, doubles and
    /// references. Strings and undef take the string branch.
    pub(crate) fn is_numeric_value(&self) -> bool {
        !matches!(self, Scalar::Str(_) | Scalar::Undef)
    }

    fn address(&self) -> usize {
        match self {
            Scalar::ScalarRef(r) => Rc::as_ptr(r) as *const u8 as usize,
            Scalar::ArrayRef(r) => Rc::as_ptr(r) as *const u8 as usize,
            Scalar::HashRef(r) => Rc::as_ptr(r) as *const u8 as usize,
            Scalar::CodeRef(r) => Rc::as_ptr(r) as *const u8 as usize,
            _ => unreachable!("address of a non-reference"),
        }
    }
}

impl From<i64> for Scalar {
    fn from(i: i64) -> Scalar {
        Scalar::Int(i)
    }
}

impl From<f64> for Scalar {
    fn from(f: f64) -> Scalar {
        Scalar::Float(f)
    }
}

impl From<&str> for Scalar {
    fn from(s: &str) -> Scalar {
        Scalar::Str(s.as_bytes().to_vec())
    }
}

impl From<&[u8]> for Scalar {
    fn from(s: &[u8]) -> Scalar {
        Scalar::Str(s.to_vec())
    }
}

impl From<Vec<u8>> for Scalar {
    fn from(s: Vec<u8>) -> Scalar {
        Scalar::Str(s)
    }
}

/// `I_V`/`U_V` as `sv_2iv_flags` applies them to an NV.
pub(crate) fn nv_to_iv(f: f64) -> i64 {
    if f < IV_MAX_P1 {
        // `as` truncates toward zero and saturates at i64::MIN, like I_V.
        f as i64
    } else {
        nv_to_uv_high(f) as i64
    }
}

pub(crate) fn nv_to_uv(f: f64) -> u64 {
    if f < IV_MAX_P1 {
        (f as i64) as u64
    } else {
        nv_to_uv_high(f)
    }
}

/// `U_V` for a value that is not below 2**63 (or is NaN).
fn nv_to_uv_high(f: f64) -> u64 {
    if f < UV_MAX_P1 {
        f as u64
    } else if f > 0.0 {
        u64::MAX
    } else {
        0 // NaN
    }
}

/// An NV operand of an integer-preserving operator: integral values below
/// 2**53 in magnitude act as IVs.
pub(crate) fn nv_operand(f: f64) -> Num {
    if f.is_finite() && f == f.trunc() && f.abs() < NV_PRESERVES_UV_LIMIT {
        Num::IV(f as i64)
    } else {
        Num::NV(f)
    }
}

/// The operand a string with an exponent (`"1e16"`) gives: an exact IV or
/// UV whenever its double is integral and within the 64-bit range
/// (`S_sv_2iuv_non_preserve` in sv.c), unlike a double operand, which only
/// counts as an integer below 2**53.
fn exponent_operand(f: f64) -> Num {
    if f.is_finite() && f == f.trunc() && (-IV_MAX_P1..UV_MAX_P1).contains(&f) {
        if f < IV_MAX_P1 {
            Num::IV(f as i64)
        } else {
            Num::UV(f as u64)
        }
    } else {
        Num::NV(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrokKind {
    /// Optional whitespace, sign, digits, optional whitespace, nothing
    /// else (or exactly `"0 but true"`).
    Integer,
    /// A complete number with a decimal point and no exponent.
    Decimal,
    /// A complete number with an exponent, or a complete infinity or NaN.
    Exponent,
    /// Not entirely a number: the value is that of the leading numeric
    /// prefix, or 0.
    NotNumber,
}

pub(crate) struct Grokked {
    pub(crate) nv: f64,
    /// Spelled as an infinity or NaN (`IS_NUMBER_INFINITY`/`IS_NUMBER_NAN`);
    /// `"1e400"` is infinite but not spelled so.
    pub(crate) infnan: bool,
    /// The exact integer value of a [`GrokKind::Integer`] string that fits
    /// an IV or UV.
    pub(crate) int: Option<Num>,
    /// The integer before the decimal point of an [`GrokKind::Integer`] or
    /// [`GrokKind::Decimal`] string, when it fits an IV or UV. `SvIV` takes
    /// it from `grok_number` instead of truncating the double, so
    /// `"9007199254740993.0"` gives 9007199254740993.
    pub(crate) int_part: Option<Num>,
    pub(crate) kind: GrokKind,
}

/// Perl's `isSPACE` on a byte (ASCII whitespace including vertical tab).
pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Numify a byte string the way `grok_number` and `Atof` do (numeric.c).
/// Hex (`0x1A`), octal and underscores are not numbers here; `"inf"`,
/// `"infinity"` and `"nan"` (any case, with trailing text) are.
pub(crate) fn grok(s: &[u8]) -> Grokked {
    if s == b"0 but true" {
        return Grokked {
            nv: 0.0,
            infnan: false,
            int: Some(Num::IV(0)),
            int_part: Some(Num::IV(0)),
            kind: GrokKind::Integer,
        };
    }
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let num_start = i;
    let negative = i < s.len() && s[i] == b'-';
    if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
        i += 1;
    }
    if let Some((value, consumed)) = grok_infnan(&s[i..]) {
        let nv = if negative { -value } else { value };
        let rest_is_space = s[i + consumed..].iter().all(|&b| is_space(b));
        let kind = if rest_is_space {
            GrokKind::Exponent
        } else {
            GrokKind::NotNumber
        };
        return Grokked {
            nv,
            infnan: true,
            int: None,
            int_part: None,
            kind,
        };
    }
    let int_start = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut has_radix = false;
    let mut frac_digits = 0;
    if i < s.len() && s[i] == b'.' {
        let mut j = i + 1;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        frac_digits = j - i - 1;
        if int_digits > 0 || frac_digits > 0 {
            has_radix = true;
            i = j;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return Grokked {
            nv: 0.0,
            infnan: false,
            int: None,
            int_part: None,
            kind: GrokKind::NotNumber,
        };
    }
    let mut has_exponent = false;
    if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        let mut j = i + 1;
        if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            has_exponent = true;
            i = j;
        }
    }
    let number_end = i;
    let text = std::str::from_utf8(&s[num_start..number_end]).expect("ASCII number text");
    let nv: f64 = text.parse().expect("numeric prefix parses as f64");
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    if i < s.len() {
        return Grokked {
            nv,
            infnan: false,
            int: None,
            int_part: None,
            kind: GrokKind::NotNumber,
        };
    }
    if has_exponent {
        return Grokked {
            nv,
            infnan: false,
            int: None,
            int_part: None,
            kind: GrokKind::Exponent,
        };
    }
    let digits = std::str::from_utf8(&s[int_start..int_start + int_digits]).expect("ASCII digits");
    let magnitude = if digits.is_empty() {
        Ok(0)
    } else {
        digits.parse::<u64>()
    };
    let int_part = match magnitude {
        Ok(magnitude) if !negative => Some(if magnitude <= i64::MAX as u64 {
            Num::IV(magnitude as i64)
        } else {
            Num::UV(magnitude)
        }),
        Ok(magnitude) if magnitude <= 1u64 << 63 => {
            Some(Num::IV((magnitude as i64).wrapping_neg()))
        }
        _ => None,
    };
    if has_radix {
        return Grokked {
            nv,
            infnan: false,
            int: None,
            int_part,
            kind: GrokKind::Decimal,
        };
    }
    let int = int_part;
    Grokked {
        nv,
        infnan: false,
        int,
        int_part,
        kind: if int.is_some() {
            GrokKind::Integer
        } else {
            // Integers beyond the UV range numify as doubles
            // (IS_NUMBER_GREATER_THAN_UV_MAX).
            GrokKind::Decimal
        },
    }
}

/// The NaN `grok_infnan` returns: perl 5.40 on x86-64 Linux sets its sign
/// bit, which `pack("d", "nan")` shows.
const PERL_NAN: f64 = f64::from_bits(0xfff8_0000_0000_0000);

/// `grok_infnan` (numeric.c) for the spellings it accepts: `inf`,
/// `infinity`, `nan` with any suffix (`nanq`, `nan(123)`), `qnan`, `snan`,
/// and the Windows forms `1.#INF`, `1.#IND`, `1.#QNAN`, `1.#SNAN`. Returns
/// the value and the number of bytes that belong to the spelling.
fn grok_infnan(s: &[u8]) -> Option<(f64, usize)> {
    let lower: Vec<u8> = s.iter().take(8).map(|b| b.to_ascii_lowercase()).collect();
    let starts = |p: &[u8]| lower.starts_with(p);
    if starts(b"infinity") {
        Some((f64::INFINITY, 8))
    } else if starts(b"inf") {
        Some((f64::INFINITY, 3))
    } else if starts(b"nan") || starts(b"qnan") || starts(b"snan") {
        Some((PERL_NAN, s.len()))
    } else if starts(b"1.#inf") {
        Some((f64::INFINITY, 6))
    } else if starts(b"1.#ind") || starts(b"1.#qnan") || starts(b"1.#snan") {
        Some((PERL_NAN, s.len()))
    } else {
        None
    }
}
