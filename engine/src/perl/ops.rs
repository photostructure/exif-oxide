//! Perl's operators on scalars (pp.c, pp_hot.c), built with
//! `PERL_PRESERVE_IVUV` and 64-bit IVs as every current perl is: integer
//! operands give exact integer results while those fit an IV or UV, and
//! doubles otherwise.

use std::cmp::Ordering;

use super::scalar::{grok, GrokKind, Num, PerlError, Scalar, UV_MAX_P1};

/// An exact integer result: an IV or UV when it fits one, else `None`.
fn int_result(v: i128) -> Option<Scalar> {
    if v >= i64::MIN as i128 && v <= u64::MAX as i128 {
        Some(if v <= i64::MAX as i128 {
            Scalar::Int(v as i64)
        } else {
            Scalar::UInt(v as u64)
        })
    } else {
        None
    }
}

/// The result of integer `+` or `-` (pp_add, pp_subtract): an IV or UV when
/// it fits; a negative result whose magnitude still fits a UV is that
/// magnitude converted to a double and negated (`SETn( -(NV)result )`);
/// `None` when the magnitude overflows and Perl redoes the sum in doubles.
fn add_result(v: i128) -> Option<Scalar> {
    int_result(v).or_else(|| {
        (v < 0 && v.unsigned_abs() <= u64::MAX as u128)
            .then(|| Scalar::Float(-(v.unsigned_abs() as f64)))
    })
}

fn as_i128(n: Num) -> Option<i128> {
    match n {
        Num::IV(i) => Some(i as i128),
        Num::UV(u) => Some(u as i128),
        Num::NV(_) => None,
    }
}

/// The operands of `+ - * / **` as those ops see them: pp_add and the
/// others probe the right operand for an integer value first
/// (`SvIV_please_nomg`) and the left one only when the right is an integer.
/// Probing a string that is an integer gives it an integer slot, and its
/// double is then taken from that integer: `"-0"` numifies to -0.0 on its
/// own but to +0.0 once probed.
struct Operands {
    ints: Option<(i128, i128)>,
    left_nv: f64,
    right_nv: f64,
}

fn operands(left: &Scalar, right: &Scalar) -> Operands {
    let r = right.num();
    let l = as_i128(r).map(|_| left.num());
    Operands {
        ints: as_i128(r).zip(l.and_then(as_i128)).map(|(b, a)| (a, b)),
        left_nv: match l {
            Some(n) => nv_after_probe(left, n),
            None => left.to_nv(),
        },
        right_nv: nv_after_probe(right, r),
    }
}

/// `SvNV` of a scalar after `SvIV_please_nomg` returned `probed` for it.
fn nv_after_probe(x: &Scalar, probed: Num) -> f64 {
    match (x, probed) {
        (Scalar::Str(s), Num::IV(i)) if grok(s).kind == GrokKind::Integer => i as f64,
        (Scalar::Str(s), Num::UV(u)) if grok(s).kind == GrokKind::Integer => u as f64,
        _ => x.to_nv(),
    }
}

impl Scalar {
    /// `$a + $b` (pp_add)
    pub fn add(&self, other: &Scalar) -> Scalar {
        let ops = operands(self, other);
        if let Some((a, b)) = ops.ints {
            if let Some(r) = add_result(a + b) {
                return r;
            }
        }
        Scalar::Float(ops.left_nv + ops.right_nv)
    }

    /// `$a - $b` (pp_subtract)
    pub fn sub(&self, other: &Scalar) -> Scalar {
        let ops = operands(self, other);
        if let Some((a, b)) = ops.ints {
            if let Some(r) = add_result(a - b) {
                return r;
            }
        }
        Scalar::Float(ops.left_nv - ops.right_nv)
    }

    /// `$a * $b` (pp_multiply)
    pub fn mul(&self, other: &Scalar) -> Scalar {
        let ops = operands(self, other);
        if let Some((a, b)) = ops.ints {
            if let Some(r) = a.checked_mul(b).and_then(int_result) {
                return r;
            }
        }
        Scalar::Float(ops.left_nv * ops.right_nv)
    }

    /// `$a / $b` (pp_divide). Always a double, except that an exact
    /// quotient of integers is an integer when an operand exceeds 2**53
    /// (`PERL_TRY_UV_DIVIDE`), so it keeps every digit.
    pub fn div(&self, other: &Scalar) -> Result<Scalar, PerlError> {
        let ops = operands(self, other);
        if let Some((a, b)) = ops.ints {
            let (left, right) = (a.unsigned_abs(), b.unsigned_abs());
            if right == 0 {
                return Err(division_by_zero());
            }
            let limit = 1u128 << 53;
            if left >= right && (left > limit || right > limit) {
                let result = left / right;
                if result * right == left {
                    let negative = (a < 0) != (b < 0);
                    let signed = if negative {
                        -(result as i128)
                    } else {
                        result as i128
                    };
                    return Ok(int_result(signed).unwrap_or(Scalar::Float(signed as f64)));
                }
            }
        }
        if ops.right_nv == 0.0 {
            return Err(division_by_zero());
        }
        Ok(Scalar::Float(ops.left_nv / ops.right_nv))
    }

    /// `$a % $b` (pp_modulo): integer modulus with the sign of the right
    /// operand; doubles are truncated to integers first unless one is out
    /// of the UV range.
    pub fn modulo(&self, other: &Scalar) -> Result<Scalar, PerlError> {
        let mut use_double = false;
        let mut dright_valid = false;
        let right_neg;
        let mut right = 0u64;
        let mut dright = 0.0f64;
        match other.num() {
            Num::NV(f) => {
                right_neg = f < 0.0;
                dright = if right_neg { -f } else { f };
                if dright < UV_MAX_P1 {
                    right = dright as u64;
                    dright_valid = true;
                } else {
                    use_double = true;
                }
            }
            n => {
                let v = as_i128(n).expect("integer operand");
                right_neg = v < 0;
                right = v.unsigned_abs() as u64;
            }
        }
        let left_neg;
        let mut left = 0u64;
        let mut dleft = 0.0f64;
        match (use_double, self.num()) {
            (false, n @ (Num::IV(_) | Num::UV(_))) => {
                let v = as_i128(n).expect("integer operand");
                left_neg = v < 0;
                left = v.unsigned_abs() as u64;
            }
            _ => {
                let f = self.to_nv();
                left_neg = f < 0.0;
                dleft = if left_neg { -f } else { f };
                if !use_double {
                    if dleft < UV_MAX_P1 {
                        left = dleft as u64;
                    } else {
                        dleft = (dleft + 0.5).floor();
                        use_double = true;
                        dright = if dright_valid {
                            (dright + 0.5).floor()
                        } else {
                            right as f64
                        };
                    }
                }
            }
        }
        if use_double {
            if dright == 0.0 {
                return Err(modulus_zero());
            }
            let mut dans = dleft % dright;
            if left_neg != right_neg && dans != 0.0 {
                dans = dright - dans;
            }
            if right_neg {
                dans = -dans;
            }
            return Ok(Scalar::Float(dans));
        }
        if right == 0 {
            return Err(modulus_zero());
        }
        let mut ans = left % right;
        if left_neg != right_neg && ans != 0 {
            ans = right - ans;
        }
        Ok(if !right_neg {
            Scalar::from_uv(ans)
        } else if ans <= 1u64 << 63 {
            Scalar::Int((ans as i64).wrapping_neg())
        } else {
            Scalar::Float(-(ans as f64))
        })
    }

    /// `$a ** $b` (pp_pow): an integer when an integer base raised to a
    /// non-negative integer power provably fits 64 bits (`power *
    /// bits(base) <= 64`) and the base is not a power of two; a double
    /// otherwise.
    pub fn pow(&self, other: &Scalar) -> Scalar {
        let ops = operands(self, other);
        if let Some((base, power)) = ops.ints {
            if power >= 0 {
                let power = power as u64;
                let base_neg = base < 0;
                let baseuv = base.unsigned_abs() as u64;
                if baseuv & baseuv.wrapping_sub(1) == 0 {
                    // A power of two (or 0 or 1): repeated squaring in NV
                    // is exact.
                    let mut result = 1.0f64;
                    let mut b = if base_neg {
                        -(baseuv as f64)
                    } else {
                        baseuv as f64
                    };
                    let mut p = power;
                    while p != 0 {
                        if p & 1 != 0 {
                            result *= b;
                        }
                        p >>= 1;
                        if p == 0 {
                            break;
                        }
                        b *= b;
                    }
                    return Scalar::Float(result);
                }
                let highbit = 64 - baseuv.leading_zeros() as u64;
                if power.wrapping_mul(highbit) <= 64 {
                    let mut result: u64 = 1;
                    let mut b = baseuv;
                    let odd_power = power & 1 != 0;
                    if odd_power {
                        result = result.wrapping_mul(b);
                    }
                    let mut p = power;
                    loop {
                        p >>= 1;
                        if p == 0 {
                            break;
                        }
                        b = b.wrapping_mul(b);
                        if p & 1 != 0 {
                            result = result.wrapping_mul(b);
                        }
                    }
                    return if !base_neg || !odd_power {
                        Scalar::from_uv(result)
                    } else if result <= i64::MAX as u64 {
                        Scalar::Int(-(result as i64))
                    } else if result == 1u64 << 63 {
                        Scalar::Int(i64::MIN)
                    } else {
                        Scalar::Float(-(result as f64))
                    };
                }
            }
        }
        Scalar::Float(ops.left_nv.powf(ops.right_nv))
    }

    /// `-$x` (pp_negate). Strings that start with a letter or underscore
    /// get a `-` prefix (`-"abc"` is `"-abc"`), a leading `+` becomes `-`,
    /// and a leading `-` not followed by a number becomes `+`.
    pub fn neg(&self) -> Scalar {
        if let Scalar::Str(s) = self {
            if let Some(&first) = s.first() {
                if first.is_ascii_alphabetic() || first == b'_' {
                    let mut r = Vec::with_capacity(s.len() + 1);
                    r.push(b'-');
                    r.extend_from_slice(s);
                    return Scalar::Str(r);
                }
                if first == b'+' || (first == b'-' && !looks_like_number(s)) {
                    let mut r = s.clone();
                    r[0] = if first == b'-' { b'+' } else { b'-' };
                    return Scalar::Str(r);
                }
            }
            return match self.num() {
                Num::NV(f) => Scalar::Float(-f),
                n => negate_int(n),
            };
        }
        match self {
            Scalar::Int(_) | Scalar::UInt(_) => negate_int(self.num()),
            _ => Scalar::Float(-self.to_nv()),
        }
    }

    /// `int($x)` (pp_int)
    pub fn int(&self) -> Scalar {
        match self.num() {
            Num::IV(i) => Scalar::Int(i),
            Num::UV(u) => Scalar::from_uv(u),
            Num::NV(f) => {
                if f.is_nan() {
                    Scalar::Float(f)
                } else if f >= 0.0 {
                    if f < UV_MAX_P1 - 0.5 {
                        Scalar::from_uv(f as u64)
                    } else {
                        Scalar::Float(f.floor())
                    }
                } else if f > i64::MIN as f64 - 0.5 {
                    Scalar::Int(f as i64)
                } else {
                    Scalar::Float(f.ceil())
                }
            }
        }
    }

    /// `abs($x)` (pp_abs)
    pub fn abs(&self) -> Scalar {
        if !self.is_defined() {
            return Scalar::Int(0);
        }
        match self.num() {
            Num::IV(i) if i >= 0 => Scalar::Int(i),
            Num::IV(i) => Scalar::from_uv(i.unsigned_abs()),
            Num::UV(u) => Scalar::UInt(u),
            Num::NV(f) => Scalar::Float(f.abs()),
        }
    }

    /// `$a & $b`: string AND when both are strings, else on UVs.
    pub fn bit_and(&self, other: &Scalar) -> Scalar {
        if self.is_numeric_value() || other.is_numeric_value() {
            return Scalar::from_uv(self.to_uv() & other.to_uv());
        }
        let (a, b) = (self.to_bytes(), other.to_bytes());
        Scalar::Str(a.iter().zip(b.iter()).map(|(x, y)| x & y).collect())
    }

    /// `$a | $b`
    pub fn bit_or(&self, other: &Scalar) -> Scalar {
        if self.is_numeric_value() || other.is_numeric_value() {
            return Scalar::from_uv(self.to_uv() | other.to_uv());
        }
        Scalar::Str(string_bitop_long(
            &self.to_bytes(),
            &other.to_bytes(),
            |x, y| x | y,
        ))
    }

    /// `$a ^ $b`
    pub fn bit_xor(&self, other: &Scalar) -> Scalar {
        if self.is_numeric_value() || other.is_numeric_value() {
            return Scalar::from_uv(self.to_uv() ^ other.to_uv());
        }
        Scalar::Str(string_bitop_long(
            &self.to_bytes(),
            &other.to_bytes(),
            |x, y| x ^ y,
        ))
    }

    /// `~$x`
    pub fn bit_not(&self) -> Scalar {
        if self.is_numeric_value() {
            return Scalar::from_uv(!self.to_uv());
        }
        Scalar::Str(self.to_bytes().iter().map(|b| !b).collect())
    }

    /// `$a << $b` (pp_left_shift): on UVs; a negative count shifts right,
    /// a count of 64 or more gives 0.
    pub fn shift_left(&self, other: &Scalar) -> Scalar {
        Scalar::from_uv(uv_shift(self.to_uv(), shift_count(other), true))
    }

    /// `$a >> $b` (pp_right_shift)
    pub fn shift_right(&self, other: &Scalar) -> Scalar {
        Scalar::from_uv(uv_shift(self.to_uv(), shift_count(other), false))
    }

    /// `$a <=> $b`: `None` (Perl's undef) when either side is NaN.
    pub fn num_cmp(&self, other: &Scalar) -> Option<Ordering> {
        let ops = operands(self, other);
        if let Some((a, b)) = ops.ints {
            return Some(a.cmp(&b));
        }
        ops.left_nv.partial_cmp(&ops.right_nv)
    }

    /// `$a == $b`
    pub fn num_eq(&self, other: &Scalar) -> bool {
        self.num_cmp(other) == Some(Ordering::Equal)
    }

    /// `$a < $b`
    pub fn num_lt(&self, other: &Scalar) -> bool {
        self.num_cmp(other) == Some(Ordering::Less)
    }

    /// `$a > $b`
    pub fn num_gt(&self, other: &Scalar) -> bool {
        self.num_cmp(other) == Some(Ordering::Greater)
    }

    /// `$a cmp $b`: byte order, a prefix sorts first.
    pub fn str_cmp(&self, other: &Scalar) -> Ordering {
        self.to_bytes().cmp(&other.to_bytes())
    }

    /// `$a eq $b`
    pub fn str_eq(&self, other: &Scalar) -> bool {
        self.to_bytes() == other.to_bytes()
    }

    /// `$a . $b`
    pub fn concat(&self, other: &Scalar) -> Scalar {
        let mut r = self.to_bytes().into_owned();
        r.extend_from_slice(&other.to_bytes());
        Scalar::Str(r)
    }

    /// `$a x $b` in scalar context: a negative count gives `""`.
    pub fn repeat(&self, count: &Scalar) -> Scalar {
        let n = count.to_iv().max(0) as usize;
        Scalar::Str(self.to_bytes().repeat(n))
    }
}

fn division_by_zero() -> PerlError {
    PerlError::Die("Illegal division by zero".to_string())
}

fn modulus_zero() -> PerlError {
    PerlError::Die("Illegal modulus zero".to_string())
}

fn negate_int(n: Num) -> Scalar {
    match n {
        Num::IV(i64::MIN) => Scalar::UInt(1u64 << 63),
        Num::IV(i) => Scalar::Int(-i),
        Num::UV(u) if u == 1u64 << 63 => Scalar::Int(i64::MIN),
        Num::UV(u) => Scalar::Float(-(u as f64)),
        Num::NV(f) => Scalar::Float(-f),
    }
}

/// `looks_like_number` on a string: a complete number, possibly with
/// surrounding whitespace (or `"0 but true"`).
pub(crate) fn looks_like_number(s: &[u8]) -> bool {
    super::scalar::grok(s).kind != GrokKind::NotNumber
}

/// `|` and `^` on strings: the result is as long as the longer operand,
/// whose extra bytes are copied.
fn string_bitop_long(a: &[u8], b: &[u8], op: fn(u8, u8) -> u8) -> Vec<u8> {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut r = long.to_vec();
    for (i, &y) in short.iter().enumerate() {
        r[i] = op(r[i], y);
    }
    r
}

/// The shift count: `SvIV`, except that a count of 2**63 or more (a UV,
/// or a double that converts to one) shifts everything out.
fn shift_count(count: &Scalar) -> i64 {
    if count.to_nv() >= 9223372036854775808.0 {
        i64::MAX
    } else {
        count.to_iv()
    }
}

/// `S_uv_shift` (pp.c)
fn uv_shift(uv: u64, shift: i64, left: bool) -> u64 {
    let (shift, left) = if shift < 0 {
        (shift.unsigned_abs(), !left)
    } else {
        (shift as u64, left)
    };
    if shift >= 64 {
        0
    } else if left {
        uv << shift
    } else {
        uv >> shift
    }
}
