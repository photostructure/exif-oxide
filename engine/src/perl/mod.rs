//! Perl scalar values and the Perl builtins ExifTool's read path uses.
//!
//! ExifTool's values are Perl scalars: byte strings that turn into numbers on
//! numeric use, numbers that print with `%.15g`, `undef`, and references.
//! Every ported sub (T3), every expression the evaluator runs (T4) and the
//! JSON writer (`crate::json`) work on [`Scalar`], so this module reproduces
//! the Perl 5 rules that decide what those values print as:
//!
//! - [`Scalar`] and its conversions (`scalar.rs`): numification of strings
//!   (leading number, `0 but true`, `inf`/`nan`, no hex), stringification of
//!   numbers (`%.15g`, exact integers, `0` for negative zero), truthiness,
//!   and which numeric results are integers (IV/UV) and which are doubles
//!   (NV).
//! - Operators (`ops.rs`): `+ - * / % **`, unary minus, `int`, `abs`, the
//!   bit operators, shifts, numeric and string comparisons, `.` and `x`.
//! - [`sprintf`] (`sprintf.rs`), [`pack`]/[`unpack`] (`pack.rs`), and the
//!   other builtins (`builtins.rs`): `substr`, `length`, `index`, `join`,
//!   `split`, `uc`, `lc`, `ord`, `chr`, `hex`, the math functions, `reverse`
//!   and `sort`.
//!
//! The ground truth is the Perl that runs ExifTool (5.40 on the development
//! machines); `engine/tests/perl_differential.rs` runs a table of inputs
//! through both Perl and these functions and compares the results byte for
//! byte, including whether each numeric result is an integer or a double.
//!
//! Strings are byte strings: ExifTool's read path keeps values as bytes and
//! never sets Perl's UTF-8 flag on them, so `length`, `substr`, `uc` and the
//! JSON escaping all count and change bytes. Code that would create a
//! character string (`chr` above 255, `sprintf("%c")` above 255, the `U`
//! pack letter) returns [`PerlError::Unsupported`].
//!
//! Not modeled: Perl's per-scalar numeric caches (a string that has been
//! used as a number keeps its string but gains a cached integer or double,
//! which can change how a later unary minus or bit operator treats it), tied
//! or magic values, `use integer`, `use locale`, and warnings (ExifTool's
//! modules run without `use warnings`, so its expressions raise none).

mod builtins;
mod ops;
mod pack;
mod scalar;
mod sprintf;

pub use builtins::{
    abs, atan2, chr, cos, defined, exp, hex, index, int, join, lc, length, log, ord, reverse_list,
    reverse_scalar, sin, sort_str, split, split_awk, sqrt, substr, uc, ucfirst, LiteralMatcher,
    Match, Matcher,
};
pub(crate) use ops::looks_like_number;
pub use pack::{pack, unpack, unpack_scalar};
pub(crate) use scalar::is_space;
pub use scalar::{Num, PerlError, PerlHash, Scalar};
pub use sprintf::{format_nv, sprintf};
