//! What the hand ports share: the checks Perl makes when it uses a value
//! (its warnings), regex captures, `s///` and `tr///` on a variable, and
//! calls to subs that take the ExifTool object. These are not ExifTool subs,
//! so they live here rather than in a per-Perl-file module.

use super::binding::{array_var, scalar_var, warn_non_numeric};
use super::{perl_warn, Context, EvalEnv};
use crate::perl::{looks_like_number, Match, PerlError, Scalar};
use crate::regex;

/// Argument `i` of a sub (`$_[i]`), undef when the caller passed fewer.
pub(crate) fn arg(args: &[Scalar], i: usize) -> Scalar {
    args.get(i).cloned().unwrap_or_default()
}

/// Perl's `Use of uninitialized value` warning for an undef operand of `op`
/// (as Perl names the operator: `numeric lt (<)`, `addition (+)`); `name`
/// is the variable Perl names (`$val`, `$val[0]`), or empty where Perl names
/// none.
pub(crate) fn warn_uninit(env: &mut EvalEnv, name: &str, op: &str) -> Result<(), PerlError> {
    if name.is_empty() {
        perl_warn(env, &format!("Use of uninitialized value in {op}"))
    } else {
        perl_warn(env, &format!("Use of uninitialized value {name} in {op}"))
    }
}

/// A numeric use of `v` by `op`: undef warns (see [`warn_uninit`]), and so
/// does a string that isn't a number (see [`warn_non_numeric`]).
pub(crate) fn numeric_use(
    env: &mut EvalEnv,
    v: &Scalar,
    name: &str,
    op: &str,
) -> Result<(), PerlError> {
    match v {
        Scalar::Undef => warn_uninit(env, name, op),
        Scalar::Str(s) if !looks_like_number(s) => warn_non_numeric(env, s, op),
        _ => Ok(()),
    }
}

/// A string use of `v` by `op`: undef warns (see [`warn_uninit`]).
pub(crate) fn string_use(
    env: &mut EvalEnv,
    v: &Scalar,
    name: &str,
    op: &str,
) -> Result<(), PerlError> {
    if v.is_defined() {
        return Ok(());
    }
    warn_uninit(env, name, op)
}

/// Capture group `n` (1-based) of `m` in `subject`, as Perl's `$n`: undef
/// when the group took no part in the match.
pub(crate) fn group(subject: &[u8], m: &Match, n: usize) -> Scalar {
    match m.groups.get(n - 1).copied().flatten() {
        Some((a, b)) => Scalar::Str(subject[a..b].to_vec()),
        None => Scalar::Undef,
    }
}

/// Builds one `s///` replacement from the subject and the match.
pub(crate) type Replacement<'a> = dyn FnMut(&[u8], &Match) -> Result<Vec<u8>, PerlError> + 'a;

/// `$subject =~ s/pattern/replacement/flags`, with or without `g`:
/// [`regex::replace_all`] for `g`, else the first match only. Returns the
/// new string and the number of substitutions.
pub(crate) fn substitute(
    pattern: &[u8],
    flags: &str,
    global: bool,
    subject: &[u8],
    replace: &mut Replacement,
) -> Result<(Vec<u8>, usize), PerlError> {
    if global {
        return regex::replace_all(pattern, flags, subject, replace);
    }
    let Some(m) = regex::find_at(pattern, flags, subject, 0)? else {
        return Ok((subject.to_vec(), 0));
    };
    let mut out = subject[..m.start].to_vec();
    out.extend_from_slice(&replace(subject, &m)?);
    out.extend_from_slice(&subject[m.end..]);
    Ok((out, 1))
}

/// `$var =~ s/pattern/replacement/` with a replacement that interpolates no
/// variables, on a variable named `name` for the uninitialized warning.
/// Without a match the value is left as it was (an integer stays one); with
/// one it becomes the new string. Returns the number of substitutions.
pub(crate) fn subst_literal(
    env: &mut EvalEnv,
    var: &mut Scalar,
    name: &str,
    pattern: &[u8],
    flags: &str,
    global: bool,
    replacement: &[u8],
) -> Result<usize, PerlError> {
    if !var.is_defined() {
        warn_uninit(env, name, "substitution (s///)")?;
    }
    let (out, count) = substitute(pattern, flags, global, &var.to_bytes(), &mut |_, _| {
        Ok(replacement.to_vec())
    })?;
    if count > 0 {
        if !var.is_defined() {
            // (Perl warns again when it substitutes)
            warn_uninit(env, name, "substitution (s///)")?;
        }
        *var = Scalar::Str(out);
    }
    Ok(count)
}

/// `$var =~ tr/from/to/` with one character on each side: an undef variable
/// warns and stays undef; anything else becomes a string.
pub(crate) fn tr_one(
    env: &mut EvalEnv,
    var: &mut Scalar,
    name: &str,
    from: u8,
    to: u8,
) -> Result<(), PerlError> {
    if !var.is_defined() {
        return warn_uninit(env, name, "transliteration (tr///)");
    }
    let out = var
        .to_bytes()
        .iter()
        .map(|&b| if b == from { to } else { b })
        .collect();
    *var = Scalar::Str(out);
    Ok(())
}

/// A call to a sub that takes the ExifTool object first, in scalar context,
/// through the reader (T3's ports).
pub(crate) fn reader_call(
    env: &mut EvalEnv,
    sub: &str,
    args: &[Scalar],
) -> Result<Scalar, PerlError> {
    Ok(env
        .reader
        .call(sub, args, Context::Scalar)?
        .pop()
        .unwrap_or_default())
}

/// `@grps = $self->GetGroup($$val{0})` in a Composite tag's RawConv: the
/// groups of the tag that supplies the Composite's first value.
pub(crate) fn grps_from_val0(env: &mut EvalEnv) -> Result<(), PerlError> {
    let val = scalar_var(&mut env.vars, "val")
        .expect("a RawConv site has $val")
        .clone();
    let key = match &val {
        Scalar::HashRef(h) => h.borrow().get(b"0".as_slice()).cloned().unwrap_or_default(),
        other => {
            return Err(PerlError::Unsupported(format!(
                "$$val{{0}} of a non-hash $val {other:?}"
            )))
        }
    };
    let grps = env
        .reader
        .call("Image::ExifTool::GetGroup", &[key], Context::List)?;
    *array_var(&mut env.vars, "grps").expect("a RawConv site has @grps") = grps;
    Ok(())
}
