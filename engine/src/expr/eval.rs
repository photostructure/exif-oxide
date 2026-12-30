//! Evaluates a parsed single expression the way Perl's `eval STRING` does at
//! an ExifTool eval site.
//!
//! Values are [`Scalar`]s and the arithmetic is `crate::perl`'s. This module
//! adds what Perl does around each operation:
//!
//! - context: scalar or list, decided by the operator and the builtin's
//!   prototype, as in Perl;
//! - the warnings ExifTool sees (`exiftool` sets `$^W = 1`, and table code
//!   is compiled without `use warnings`, so global warnings apply): `Use of
//!   uninitialized value` with Perl's variable names, `Missing argument` and
//!   `Redundant argument in sprintf`, `substr outside of string`;
//! - the dies of `strict refs` and of the arithmetic builtins.
//!
//! Where Perl's behaviour depends on state this model doesn't keep, the
//! evaluator returns [`PerlError::Unsupported`] instead of guessing:
//! numifying a string that isn't a number where the warning could be printed
//! (see [`warn_non_numeric`]), `$1` before a match in the same evaluation,
//! and naming an undefined operand that is neither a variable nor a plain
//! expression.

use super::binding::{array_var, hash_var, perl_warn, reader_names, scalar_var, warn_non_numeric};
use super::parse::{BinOp, Expr, LogOp, Part, Regex, UnOp};
use super::registry;
use super::EvalSite;
use super::{Context, EvalEnv};
use crate::perl::{self, looks_like_number, Match, PerlError, Scalar};
use crate::regex;

/// Subs that read ExifTool's package state rather than take the reader
/// (`GetByteOrder` reads the byte order the processing subs set); the reader
/// answers them.
const READER_STATE_SUBS: &[&str] = &["Image::ExifTool::GetByteOrder"];

/// Evaluate `expr` at `site` in scalar context.
pub fn eval_scalar(site: EvalSite, expr: &Expr, env: &mut EvalEnv) -> Result<Scalar, PerlError> {
    let mut ev = Evaluator {
        site,
        env,
        last_match: None,
        alone: true,
    };
    ev.scalar(expr)
}

fn unsupported(what: impl Into<String>) -> PerlError {
    PerlError::Unsupported(what.into())
}

/// How Perl's `find_uninit_var` names an undefined operand in `Use of
/// uninitialized value` warnings.
enum UninitName {
    /// `$val`, `$val[0]`, `$val{"2"}`, `within @val`
    Named(String),
    /// No name (a member of `$self`, a sub's return value, `undef`).
    Unnamed,
}

struct Evaluator<'e, 'a> {
    site: EvalSite,
    env: &'e mut EvalEnv<'a>,
    /// The subject and positions of the last successful match, for `$1`.
    last_match: Option<(Vec<u8>, Match)>,
    /// Whether the operand being checked is the only one of its operator
    /// that involves a variable (see [`Evaluator::uninit_name`]).
    alone: bool,
}

impl<'e, 'a> Evaluator<'e, 'a> {
    // ----- variables ------------------------------------------------------

    fn is_reader(&self, name: &str) -> bool {
        reader_names(self.site).contains(&name)
    }

    fn undeclared(&self, spelled: String) -> PerlError {
        unsupported(format!(
            "variable {spelled} at {:?} (not among the eval site's variables)",
            self.site
        ))
    }

    fn read_scalar_var(&mut self, name: &str) -> Result<Scalar, PerlError> {
        if name.bytes().all(|b| b.is_ascii_digit()) {
            return self.capture(name);
        }
        if self.is_reader(name) {
            return Err(unsupported("the ExifTool object used as a value"));
        }
        match scalar_var(&mut self.env.vars, name) {
            Some(v) => Ok(v.clone()),
            None => Err(self.undeclared(format!("${name}"))),
        }
    }

    fn array(&mut self, name: &str) -> Result<Vec<Scalar>, PerlError> {
        // HandleTag's RawConv shares FoundTag's variables, but only FoundTag
        // declares `@val`
        if name == "val" && self.site == EvalSite::HandleTagRawConv {
            return Err(self.undeclared("@val".into()));
        }
        match array_var(&mut self.env.vars, name) {
            Some(v) => Ok(v.clone()),
            None => Err(self.undeclared(format!("@{name}"))),
        }
    }

    fn capture(&self, digits: &str) -> Result<Scalar, PerlError> {
        let n: usize = digits
            .parse()
            .map_err(|_| unsupported("capture variable"))?;
        let Some((subject, m)) = &self.last_match else {
            return Err(unsupported(format!(
                "${n} before a successful match in the same evaluation"
            )));
        };
        if n == 0 {
            return Err(unsupported("$0"));
        }
        Ok(match m.groups.get(n - 1) {
            Some(Some((a, b))) => Scalar::Str(subject[*a..*b].to_vec()),
            _ => Scalar::Undef,
        })
    }

    /// Perl's array index: negative counts from the end.
    fn element(items: &[Scalar], index: i64) -> Scalar {
        let len = items.len() as i64;
        let i = if index < 0 { index + len } else { index };
        if i < 0 || i >= len {
            Scalar::Undef
        } else {
            items[i as usize].clone()
        }
    }

    fn index_value(&mut self, index: &Expr) -> Result<i64, PerlError> {
        let v = self.scalar(index)?;
        self.numeric_operand(index, &v, "array element")?;
        Ok(v.to_iv())
    }

    fn hash_key(&mut self, key: &Expr) -> Result<Vec<u8>, PerlError> {
        let v = self.scalar(key)?;
        if !v.is_defined() {
            self.uninit(key, "hash element")?;
        }
        Ok(v.to_bytes().into_owned())
    }

    /// The path of `$$name{k1}{k2}` on the ExifTool object, evaluating the
    /// keys.
    fn member_path(&mut self, keys: &[Expr]) -> Result<Vec<Vec<u8>>, PerlError> {
        keys.iter().map(|k| self.hash_key(k)).collect()
    }

    /// Read `$$name{...}`: a member of the ExifTool object, or an element of
    /// a hash a site variable refers to. Intermediate levels autovivify, as
    /// Perl's rvalue multi-level element fetch does.
    fn read_member(&mut self, name: &str, keys: &[Expr]) -> Result<Scalar, PerlError> {
        let path = self.member_path(keys)?;
        if self.is_reader(name) {
            let (first, rest) = path.split_first().expect("a member has a key");
            let mut current = match self.env.reader.member(first) {
                Some(v) => v,
                None if rest.is_empty() => return Ok(Scalar::Undef),
                None => {
                    // `$$self{A}{B}` autovivifies `$$self{A}`
                    let h = Scalar::new_hash(Default::default());
                    self.env.reader.set_member(first, h.clone());
                    h
                }
            };
            for (i, key) in rest.iter().enumerate() {
                let last = i + 1 == rest.len();
                let next = match &current {
                    Scalar::HashRef(h) => {
                        let found = h.borrow().get(key).cloned();
                        match found {
                            Some(v) if last || v.is_defined() => v,
                            None if last => Scalar::Undef,
                            _ => {
                                let inner = Scalar::new_hash(Default::default());
                                h.borrow_mut().insert(key.clone(), inner.clone());
                                inner
                            }
                        }
                    }
                    Scalar::Undef => {
                        return Err(unsupported(
                            "autovivifying a hash inside an undefined member",
                        ))
                    }
                    other => return Err(not_a_hash_ref(other)),
                };
                current = next;
            }
            return Ok(current);
        }
        let mut current = self.read_scalar_var(name)?;
        for key in &path {
            let next = match &current {
                Scalar::HashRef(h) => h.borrow().get(key).cloned().unwrap_or_default(),
                Scalar::Undef => {
                    return Err(unsupported(
                        "autovivifying a hash through an undefined variable",
                    ))
                }
                other => return Err(not_a_hash_ref(other)),
            };
            current = next;
        }
        Ok(current)
    }

    // ----- warnings ---------------------------------------------------------

    /// How Perl names an undefined operand. An element that exists is a
    /// real scalar, which `find_uninit_var` identifies and names. An element
    /// that doesn't exist reads as the shared `PL_sv_undef`, which it names
    /// only when no other operand of the operator involves a variable
    /// (`$val[5] + 1` names `$val[5]`; `$val[5] * ($val[6] ? 1 : 2)` names
    /// nothing).
    fn uninit_name(&mut self, e: &Expr) -> Result<UninitName, PerlError> {
        Ok(match e {
            Expr::Scalar(name) => UninitName::Named(format!("${name}")),
            Expr::Elem(name, index) => {
                let len = self.array(name)?.len() as i64;
                let i = match index.as_ref() {
                    Expr::Num(n) => Some(n.to_iv()),
                    Expr::Unary(UnOp::Neg, inner) if matches!(inner.as_ref(), Expr::Num(_)) => {
                        let Expr::Num(n) = inner.as_ref() else {
                            unreachable!()
                        };
                        Some(-n.to_iv())
                    }
                    Expr::Scalar(var) => Some(self.read_scalar_var(var)?.to_iv()),
                    _ => None,
                };
                match i {
                    Some(i) if (-len..len).contains(&i) || self.alone => {
                        UninitName::Named(format!("${name}[{i}]"))
                    }
                    Some(_) => UninitName::Unnamed,
                    None if self.alone => UninitName::Named(format!("within @{name}")),
                    None => return Err(unsupported(
                        "naming an undefined element with a computed index beside another variable",
                    )),
                }
            }
            Expr::HashElem(name, key) => {
                let key_text = match key.as_ref() {
                    Expr::Str(k) => k.clone(),
                    Expr::Num(n) => n.to_bytes().into_owned(),
                    _ => {
                        return Err(unsupported(
                            "naming an undefined hash element with a computed key",
                        ))
                    }
                };
                let exists = match hash_var(&self.env.vars, name) {
                    Some(Scalar::HashRef(h)) => h.borrow().contains_key(&key_text),
                    _ => false,
                };
                if exists || self.alone {
                    UninitName::Named(format!(
                        "${name}{{\"{}\"}}",
                        String::from_utf8_lossy(&key_text)
                    ))
                } else {
                    UninitName::Unnamed
                }
            }
            // `length` of undef is undef, and Perl names it after its operand
            Expr::Call { name, args } if name == "length" && args.len() == 1 => {
                match self.uninit_name(&args[0])? {
                    UninitName::Named(inner) => UninitName::Named(format!("length({inner})")),
                    UninitName::Unnamed => {
                        return Err(unsupported("naming length() of an unnamed undefined value"))
                    }
                }
            }
            // a sub's return value, unlike a builtin's, has no name
            Expr::Call { name, .. } if name.contains("::") || !is_builtin(name) => {
                UninitName::Unnamed
            }
            Expr::Member(..) | Expr::Deref(_) | Expr::Method { .. } | Expr::Undef => {
                UninitName::Unnamed
            }
            Expr::Logical(LogOp::Or, _, right) => return self.uninit_name(right),
            Expr::List(items) if items.len() == 1 => return self.uninit_name(&items[0]),
            _ => {
                return Err(unsupported(
                    "naming an undefined value that comes from a compound expression",
                ))
            }
        })
    }

    /// Run `f` for one operand of an operator whose other operands are
    /// `others` (see [`Evaluator::uninit_name`]).
    fn beside<T>(&mut self, others: &[&Expr], f: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.alone;
        self.alone = others.iter().all(|o| is_constant(o));
        let r = f(self);
        self.alone = outer;
        r
    }

    /// Warn `Use of uninitialized value [NAME] in OP` for an undefined
    /// operand.
    fn uninit(&mut self, e: &Expr, op: &str) -> Result<(), PerlError> {
        let msg = match self.uninit_name(e)? {
            UninitName::Named(n) => format!("Use of uninitialized value {n} in {op}"),
            UninitName::Unnamed => format!("Use of uninitialized value in {op}"),
        };
        perl_warn(self.env, &msg)
    }

    /// The checks Perl makes when it numifies an operand.
    fn numeric_operand(&mut self, e: &Expr, v: &Scalar, op: &str) -> Result<(), PerlError> {
        match v {
            Scalar::Undef => self.uninit(e, op),
            Scalar::Str(s) if !looks_like_number(s) => warn_non_numeric(self.env, s, op),
            _ => Ok(()),
        }
    }

    fn string_operand(&mut self, e: &Expr, v: &Scalar, op: &str) -> Result<(), PerlError> {
        if !v.is_defined() {
            self.uninit(e, op)?;
        }
        Ok(())
    }

    // ----- scalar context -------------------------------------------------

    fn scalar(&mut self, e: &Expr) -> Result<Scalar, PerlError> {
        match e {
            Expr::Num(n) => Ok(n.clone()),
            Expr::Str(s) => Ok(Scalar::Str(s.clone())),
            Expr::Undef => Ok(Scalar::Undef),
            Expr::Interp(parts) => self.interpolate(parts),
            Expr::Scalar(name) => self.read_scalar_var(name),
            Expr::Array(name) => Ok(Scalar::Int(self.array(name)?.len() as i64)),
            Expr::Hash(_) => Err(unsupported("a hash in scalar context")),
            Expr::Elem(name, index) => {
                let items = self.array(name)?;
                let i = self.index_value(index)?;
                Ok(Self::element(&items, i))
            }
            Expr::HashElem(name, key) => {
                let Some(hash) = hash_var(&self.env.vars, name) else {
                    return Err(self.undeclared(format!("%{name}")));
                };
                let key = self.hash_key(key)?;
                match hash {
                    Scalar::HashRef(h) => Ok(h.borrow().get(&key).cloned().unwrap_or_default()),
                    other => panic!("%{name} at {:?} is not a hash: {other:?}", self.site),
                }
            }
            Expr::Deref(name) => {
                let r = self.read_scalar_var(name)?;
                match r {
                    Scalar::ScalarRef(inner) => Ok(inner.borrow().clone()),
                    Scalar::Undef => Err(PerlError::Die(
                        "Can't use an undefined value as a SCALAR reference".into(),
                    )),
                    other => Err(not_a_ref(&other, "SCALAR")),
                }
            }
            Expr::Member(name, keys) => self.read_member(name, keys),
            Expr::Unary(op, operand) => self.unary(*op, operand),
            Expr::Not(operand) => Ok(Scalar::from_bool(!self.scalar(operand)?.is_true())),
            Expr::Binary(op, l, r) => self.binary(*op, l, r),
            Expr::Logical(op, l, r) => {
                let left = self.scalar(l)?;
                let take_left = match op {
                    LogOp::And => !left.is_true(),
                    LogOp::Or => left.is_true(),
                };
                if take_left {
                    Ok(left)
                } else {
                    self.scalar(r)
                }
            }
            Expr::Cond(c, t, f) => {
                if self.scalar(c)?.is_true() {
                    self.scalar(t)
                } else {
                    self.scalar(f)
                }
            }
            Expr::Assign(op, target, value) => self.assign(*op, target, value),
            Expr::Match {
                target,
                regex,
                negate,
            } => {
                let matched = self.do_match(target, regex)?;
                Ok(Scalar::from_bool(matched != *negate))
            }
            Expr::Call { name, args } => self.call(name, args, false).map(last_or_undef),
            Expr::Method {
                invocant,
                name,
                args,
            } => self.method(invocant, name, args),
            Expr::List(items) => {
                // the comma operator: earlier items in void context
                let Some((last, init)) = items.split_last() else {
                    return Ok(Scalar::Undef);
                };
                for item in init {
                    if matches!(
                        item,
                        Expr::Num(_)
                            | Expr::Str(_)
                            | Expr::Interp(_)
                            | Expr::Scalar(_)
                            | Expr::Elem(..)
                            | Expr::Array(_)
                    ) {
                        return Err(unsupported(
                            "a constant or variable in void context (Perl warns when it compiles the eval)",
                        ));
                    }
                    self.scalar(item)?;
                }
                self.scalar(last)
            }
        }
    }

    fn interpolate(&mut self, parts: &[Part]) -> Result<Scalar, PerlError> {
        let alone = parts.len() == 1;
        let op = if alone {
            "string"
        } else {
            "concatenation (.) or string"
        };
        let mut out = Vec::new();
        for part in parts {
            match part {
                Part::Lit(b) => out.extend_from_slice(b),
                Part::Scalar(e) => {
                    let v = self.scalar(e)?;
                    let others: Vec<&Expr> = parts
                        .iter()
                        .filter_map(|p| match p {
                            Part::Scalar(x) | Part::Array(x) if !std::ptr::eq(x, e) => Some(x),
                            _ => None,
                        })
                        .collect();
                    self.beside(&others, |s| s.string_operand(e, &v, op))?;
                    no_address(&v)?;
                    out.extend_from_slice(&v.to_bytes());
                }
                Part::Array(e) => {
                    let Expr::Array(name) = e else {
                        unreachable!("array part")
                    };
                    let items = self.array(name)?;
                    for (i, item) in items.iter().enumerate() {
                        if !item.is_defined() {
                            perl_warn(
                                self.env,
                                &format!(
                                    "Use of uninitialized value ${name}[{i}] in join or string"
                                ),
                            )?;
                        }
                    }
                    out.extend_from_slice(&perl::join(&Scalar::from(" "), &items).to_bytes());
                }
            }
        }
        Ok(Scalar::Str(out))
    }

    fn unary(&mut self, op: UnOp, operand: &Expr) -> Result<Scalar, PerlError> {
        match op {
            UnOp::Not => Ok(Scalar::from_bool(!self.scalar(operand)?.is_true())),
            UnOp::Ref => match operand {
                Expr::Scalar(_) => Ok(Scalar::new_scalar_ref(self.scalar(operand)?)),
                _ => Err(unsupported("a reference to anything but a scalar variable")),
            },
            UnOp::Neg => {
                let v = self.scalar(operand)?;
                match &v {
                    Scalar::Str(s)
                        if s.first()
                            .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_')
                            || s.first() == Some(&b'+')
                            || (s.first() == Some(&b'-') && !looks_like_number(s)) =>
                    {
                        // string negation: no numification, no warning
                    }
                    _ => self.numeric_operand(operand, &v, "negation (-)")?,
                }
                Ok(v.neg())
            }
            UnOp::Complement => {
                let v = self.scalar(operand)?;
                if !v.is_defined() {
                    self.uninit(operand, "1's complement (~)")?;
                }
                Ok(v.bit_not())
            }
        }
    }

    fn binary(&mut self, op: BinOp, l: &Expr, r: &Expr) -> Result<Scalar, PerlError> {
        let left = self.scalar(l)?;
        let right = self.scalar(r)?;
        self.apply_binary(op, l, &left, r, &right)
    }

    fn apply_binary(
        &mut self,
        op: BinOp,
        l: &Expr,
        left: &Scalar,
        r: &Expr,
        right: &Scalar,
    ) -> Result<Scalar, PerlError> {
        use BinOp::*;
        let name = binop_name(op);
        match op {
            Add | Sub | Mul | Div | Mod | Pow | NumEq | NumNe | NumLt | NumGt | NumLe | NumGe
            | NumCmp | ShiftLeft | ShiftRight => {
                // pp_add and the others numify the right operand first
                self.beside(&[l], |s| s.numeric_operand(r, right, name))?;
                self.beside(&[r], |s| s.numeric_operand(l, left, name))?;
            }
            BitAnd | BitOr | BitXor => {
                if left.is_numeric_value() || right.is_numeric_value() {
                    self.beside(&[r], |s| s.numeric_operand(l, left, name))?;
                    self.beside(&[l], |s| s.numeric_operand(r, right, name))?;
                } else if !left.is_defined() || !right.is_defined() {
                    return Err(unsupported("string bit operator on an undefined value"));
                }
            }
            Concat | StrEq | StrNe | StrLt | StrGt | StrLe | StrGe | StrCmp => {
                self.beside(&[r], |s| s.string_operand(l, left, name))?;
                self.beside(&[l], |s| s.string_operand(r, right, name))?;
            }
            Repeat => {
                self.beside(&[l], |s| s.numeric_operand(r, right, name))?;
                if right.to_iv() < 0 {
                    return Err(unsupported("a negative repeat count (Perl warns)"));
                }
                // the left operand is stringified even for a count of 0;
                // pp_repeat reads it through a copy, so Perl names it only
                // when the count is a constant
                if is_constant(r) {
                    self.string_operand(l, left, name)?;
                } else if !left.is_defined() {
                    perl_warn(self.env, "Use of uninitialized value in repeat (x)")?;
                }
            }
        }
        Ok(match op {
            Add => left.add(right),
            Sub => left.sub(right),
            Mul => left.mul(right),
            Div => left.div(right)?,
            Mod => left.modulo(right)?,
            Pow => left.pow(right),
            Concat => {
                no_address(left)?;
                no_address(right)?;
                left.concat(right)
            }
            Repeat => left.repeat(right),
            NumEq => Scalar::from_bool(left.num_eq(right)),
            NumNe => {
                // NaN != anything is true
                Scalar::from_bool(left.num_cmp(right) != Some(std::cmp::Ordering::Equal))
            }
            NumLt => Scalar::from_bool(left.num_lt(right)),
            NumGt => Scalar::from_bool(left.num_gt(right)),
            NumLe => Scalar::from_bool(matches!(
                left.num_cmp(right),
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            )),
            NumGe => Scalar::from_bool(matches!(
                left.num_cmp(right),
                Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
            )),
            NumCmp => match left.num_cmp(right) {
                Some(o) => Scalar::Int(o as i64),
                None => Scalar::Undef,
            },
            StrEq => Scalar::from_bool(left.str_eq(right)),
            StrNe => Scalar::from_bool(!left.str_eq(right)),
            StrLt => Scalar::from_bool(left.str_cmp(right).is_lt()),
            StrGt => Scalar::from_bool(left.str_cmp(right).is_gt()),
            StrLe => Scalar::from_bool(left.str_cmp(right).is_le()),
            StrGe => Scalar::from_bool(left.str_cmp(right).is_ge()),
            StrCmp => Scalar::Int(left.str_cmp(right) as i64),
            BitAnd => left.bit_and(right),
            BitOr => left.bit_or(right),
            BitXor => left.bit_xor(right),
            ShiftLeft => left.shift_left(right),
            ShiftRight => left.shift_right(right),
        })
    }

    // ----- assignment -----------------------------------------------------

    fn assign(
        &mut self,
        op: Option<BinOp>,
        target: &Expr,
        value: &Expr,
    ) -> Result<Scalar, PerlError> {
        // Perl evaluates the right side of a scalar assignment first
        let rhs = self.scalar(value)?;
        let target = self.resolve_lvalue(target)?;
        let new = match op {
            None => rhs,
            Some(op) => {
                let old = self.read_lvalue(&target)?;
                let target_expr = target.expr();
                // `+= -= .=` don't warn about an undefined target (perlop);
                // `|= ^=` don't either, but their result then depends on
                // whether the right side is a string, which isn't modeled
                if !old.is_defined() && matches!(op, BinOp::BitOr | BinOp::BitXor) {
                    return Err(unsupported("|= or ^= on an undefined target"));
                }
                if !old.is_defined() && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Concat) {
                    let defined_old = match op {
                        BinOp::Concat => Scalar::from(""),
                        _ => Scalar::Int(0),
                    };
                    self.apply_binary(op, &Expr::Undef, &defined_old, value, &rhs)?
                } else {
                    self.apply_binary(op, &target_expr, &old, value, &rhs)?
                }
            }
        };
        self.write_lvalue(&target, new.clone())?;
        Ok(new)
    }

    fn resolve_lvalue(&mut self, target: &Expr) -> Result<Lvalue, PerlError> {
        match target {
            Expr::Scalar(name) => {
                if self.is_reader(name) {
                    return Err(unsupported("assignment to the ExifTool object variable"));
                }
                if scalar_var(&mut self.env.vars, name).is_none() {
                    return Err(self.undeclared(format!("${name}")));
                }
                Ok(Lvalue::Var(name.clone()))
            }
            Expr::Member(name, keys) if self.is_reader(name) => {
                Ok(Lvalue::Member(name.clone(), self.member_path(keys)?))
            }
            Expr::List(items) if items.len() == 1 => self.resolve_lvalue(&items[0]),
            Expr::Cond(c, t, f) => {
                if self.scalar(c)?.is_true() {
                    self.resolve_lvalue(t)
                } else {
                    self.resolve_lvalue(f)
                }
            }
            _ => Err(unsupported("assignment to this kind of target")),
        }
    }

    fn read_lvalue(&mut self, lv: &Lvalue) -> Result<Scalar, PerlError> {
        Ok(match lv {
            Lvalue::Var(name) => scalar_var(&mut self.env.vars, name)
                .expect("checked when resolved")
                .clone(),
            Lvalue::Member(_, path) => {
                if path.len() > 1 {
                    return Err(unsupported("compound assignment to a nested member"));
                }
                self.env.reader.member(&path[0]).unwrap_or_default()
            }
        })
    }

    fn write_lvalue(&mut self, lv: &Lvalue, value: Scalar) -> Result<(), PerlError> {
        match lv {
            Lvalue::Var(name) => {
                *scalar_var(&mut self.env.vars, name).expect("checked when resolved") = value;
            }
            Lvalue::Member(_, path) => {
                if path.len() > 1 {
                    return Err(unsupported("assignment to a nested member"));
                }
                self.env.reader.set_member(&path[0], value);
            }
        }
        Ok(())
    }

    // ----- regexes ----------------------------------------------------------

    fn do_match(&mut self, target: &Expr, regex: &Regex) -> Result<bool, PerlError> {
        if matches!(target, Expr::Scalar(n) if n == "_") {
            return Err(unsupported("a match against $_"));
        }
        let subject = self.scalar(target)?;
        if !subject.is_defined() {
            self.uninit(target, "pattern match (m//)")?;
        }
        let bytes = subject.to_bytes().into_owned();
        match regex::find_at(&regex.pattern, &regex.flags, &bytes, 0)? {
            Some(m) => {
                self.last_match = Some((bytes, m));
                Ok(true)
            }
            None => Ok(false),
        }
    }

    // ----- list context ---------------------------------------------------

    fn list(&mut self, e: &Expr) -> Result<Vec<Scalar>, PerlError> {
        match e {
            Expr::List(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.extend(self.list(item)?);
                }
                Ok(out)
            }
            Expr::Array(name) => self.array(name),
            Expr::Call { name, args } => self.call(name, args, true),
            Expr::Cond(c, t, f) => {
                if self.scalar(c)?.is_true() {
                    self.list(t)
                } else {
                    self.list(f)
                }
            }
            Expr::Match {
                regex,
                negate: false,
                target,
            } => {
                if !self.do_match(target, regex)? {
                    return Ok(Vec::new());
                }
                let (subject, m) = self.last_match.as_ref().expect("just matched");
                if m.groups.is_empty() {
                    return Ok(vec![Scalar::Int(1)]);
                }
                Ok(m.groups
                    .iter()
                    .map(|g| match g {
                        Some((a, b)) => Scalar::Str(subject[*a..*b].to_vec()),
                        None => Scalar::Undef,
                    })
                    .collect())
            }
            // the left operand is always a scalar, and only the right one is
            // in list context
            Expr::Logical(op, l, r) => {
                let left = self.scalar(l)?;
                if left.is_true() == (*op == LogOp::Or) {
                    Ok(vec![left])
                } else {
                    self.list(r)
                }
            }
            Expr::Hash(_) | Expr::Method { .. } => {
                Err(unsupported("this expression in list context"))
            }
            Expr::Binary(BinOp::Repeat, l, _) if matches!(l.as_ref(), Expr::List(_)) => {
                Err(unsupported("list repetition"))
            }
            other => Ok(vec![self.scalar(other)?]),
        }
    }

    /// Arguments of a call to a sub, in list context. The ExifTool object
    /// may only be the first argument (the convention of ExifTool's subs);
    /// it is left out of the list and reported as `true`.
    fn sub_args(&mut self, args: &[Expr]) -> Result<(bool, Vec<Scalar>), PerlError> {
        let mut out = Vec::new();
        let mut reader_first = false;
        for (i, a) in args.iter().enumerate() {
            match a {
                Expr::Scalar(name) if self.is_reader(name) => {
                    if i != 0 {
                        return Err(unsupported("the ExifTool object as a later argument"));
                    }
                    reader_first = true;
                }
                _ => out.extend(self.list(a)?),
            }
        }
        Ok((reader_first, out))
    }

    fn method(&mut self, invocant: &str, name: &str, args: &[Expr]) -> Result<Scalar, PerlError> {
        if !self.is_reader(invocant) {
            return Err(unsupported(format!("method call on ${invocant}")));
        }
        let (reader_arg, args) = self.sub_args(args)?;
        if reader_arg {
            return Err(unsupported("the ExifTool object as a method argument"));
        }
        if name == "Options" {
            // Options with one argument reads an option (ExifTool.pm Options)
            if let [option] = args.as_slice() {
                return Ok(self
                    .env
                    .reader
                    .option(&String::from_utf8_lossy(&option.to_bytes())));
            }
            return Err(unsupported("Options with other than one argument"));
        }
        self.call_sub(&format!("Image::ExifTool::{name}"), true, args, false)
            .map(last_or_undef)
    }

    /// Call the sub `full`: a ported helper, or else the reader's port.
    fn call_sub(
        &mut self,
        full: &str,
        reader_first: bool,
        args: Vec<Scalar>,
        want_list: bool,
    ) -> Result<Vec<Scalar>, PerlError> {
        if let Some(helper) = registry::helper(full) {
            if helper.takes_reader != reader_first {
                return Err(unsupported(format!(
                    "{full} called with{} the ExifTool object first",
                    if reader_first { "" } else { "out" }
                )));
            }
            if want_list && !helper.one_value {
                return Err(unsupported(format!("{full} in list context")));
            }
            return (helper.port)(self.env, &args).map(|v| vec![v]);
        }
        let context = if want_list {
            Context::List
        } else {
            Context::Scalar
        };
        if reader_first || READER_STATE_SUBS.contains(&full) {
            return self.env.reader.call(full, &args, context);
        }
        Err(unsupported(format!("sub {full} is not ported")))
    }

    /// A builtin or a sub. Returns the list the call gives in the requested
    /// context (one value in scalar context).
    fn call(
        &mut self,
        name: &str,
        args: &[Expr],
        want_list: bool,
    ) -> Result<Vec<Scalar>, PerlError> {
        if name.contains("::") {
            let (reader_first, args) = self.sub_args(args)?;
            return self.call_sub(name, reader_first, args, want_list);
        }
        let one = |v: Scalar| Ok(vec![v]);
        match name {
            "defined" => {
                let [a] = args else {
                    return Err(unsupported("defined arity"));
                };
                let v = self.scalar(a)?;
                one(Scalar::from_bool(v.is_defined()))
            }
            "exp" | "log" | "sqrt" | "abs" | "int" | "sin" | "cos" => {
                let [a] = args else {
                    return Err(unsupported(format!("{name} arity")));
                };
                let v = self.scalar(a)?;
                self.numeric_operand(a, &v, name)?;
                one(match name {
                    "exp" => perl::exp(&v),
                    "log" => perl::log(&v)?,
                    "sqrt" => perl::sqrt(&v)?,
                    "abs" => perl::abs(&v),
                    "int" => perl::int(&v),
                    "sin" => perl::sin(&v),
                    _ => perl::cos(&v),
                })
            }
            "atan2" => {
                let [y, x] = args else {
                    return Err(unsupported("atan2 arity"));
                };
                let (yv, xv) = (self.scalar(y)?, self.scalar(x)?);
                self.beside(&[x], |s| s.numeric_operand(y, &yv, "atan2"))?;
                self.beside(&[y], |s| s.numeric_operand(x, &xv, "atan2"))?;
                one(perl::atan2(&yv, &xv))
            }
            "length" => {
                let [a] = args else {
                    return Err(unsupported("length arity"));
                };
                let v = self.scalar(a)?;
                one(perl::length(&v))
            }
            "lc" | "uc" | "ucfirst" | "ord" => {
                let [a] = args else {
                    return Err(unsupported(format!("{name} arity")));
                };
                let v = self.scalar(a)?;
                self.string_operand(a, &v, name)?;
                one(match name {
                    "lc" => perl::lc(&v),
                    "uc" => perl::uc(&v),
                    "ucfirst" => perl::ucfirst(&v),
                    _ => perl::ord(&v),
                })
            }
            "chr" => {
                let [a] = args else {
                    return Err(unsupported("chr arity"));
                };
                let v = self.scalar(a)?;
                self.numeric_operand(a, &v, "chr")?;
                one(perl::chr(&v)?)
            }
            "hex" => {
                let [a] = args else {
                    return Err(unsupported("hex arity"));
                };
                let v = self.scalar(a)?;
                self.string_operand(a, &v, "hex")?;
                let b = v.to_bytes();
                let digits = b
                    .strip_prefix(b"0x")
                    .or_else(|| b.strip_prefix(b"0X"))
                    .or_else(|| b.strip_prefix(b"x"))
                    .unwrap_or(&b);
                if !digits.iter().all(|c| c.is_ascii_hexdigit()) {
                    return Err(unsupported(
                        "hex of a string with non-hex digits (Perl warns)",
                    ));
                }
                one(perl::hex(&v))
            }
            "ref" => {
                let [a] = args else {
                    return Err(unsupported("ref arity"));
                };
                let v = self.scalar(a)?;
                one(Scalar::from(v.ref_type().unwrap_or("")))
            }
            "substr" => {
                if !(2..=3).contains(&args.len()) {
                    return Err(unsupported("substr arity"));
                }
                let s = self.scalar(&args[0])?;
                let pos = self.scalar(&args[1])?;
                let len = match args.get(2) {
                    Some(e) => Some(self.scalar(e)?),
                    None => None,
                };
                let all: Vec<&Expr> = args.iter().collect();
                let others = |i: usize| -> Vec<&Expr> {
                    all.iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i)
                        .map(|(_, e)| *e)
                        .collect()
                };
                self.beside(&others(0), |st| st.string_operand(&args[0], &s, "substr"))?;
                self.beside(&others(1), |st| {
                    st.numeric_operand(&args[1], &pos, "substr")
                })?;
                if let (Some(e), Some(l)) = (args.get(2), &len) {
                    self.beside(&others(2), |st| st.numeric_operand(e, l, "substr"))?;
                }
                let r = perl::substr(&s, &pos, len.as_ref());
                if !r.is_defined() {
                    perl_warn(self.env, "substr outside of string")?;
                }
                one(r)
            }
            "index" => {
                if !(2..=3).contains(&args.len()) {
                    return Err(unsupported("index arity"));
                }
                let s = self.scalar(&args[0])?;
                let sub = self.scalar(&args[1])?;
                if !s.is_defined() || !sub.is_defined() {
                    return Err(unsupported("index of an undefined value"));
                }
                let pos = match args.get(2) {
                    Some(e) => {
                        let p = self.scalar(e)?;
                        if !p.is_defined() {
                            return Err(unsupported("index at an undefined position"));
                        }
                        self.numeric_operand(e, &p, "index")?;
                        Some(p)
                    }
                    None => None,
                };
                one(perl::index(&s, &sub, pos.as_ref()))
            }
            "join" => {
                let Some((sep_e, rest)) = args.split_first() else {
                    return Err(unsupported("join arity"));
                };
                let sep = self.scalar(sep_e)?;
                let mut items = Vec::new();
                for a in rest {
                    items.extend(self.list(a)?);
                }
                if !sep.is_defined() && items.len() > 1 {
                    let others: Vec<&Expr> = rest.iter().collect();
                    self.beside(&others, |s| s.uninit(sep_e, "join or string"))?;
                }
                for (a, item) in rest.iter().zip(items.iter()) {
                    // names are exact only when each argument is one value
                    if !item.is_defined() {
                        if rest.len() != items.len() {
                            return Err(unsupported(
                                "naming an undefined element of a list passed to join",
                            ));
                        }
                        let others: Vec<&Expr> = std::iter::once(sep_e)
                            .chain(rest.iter().filter(|o| !std::ptr::eq(*o, a)))
                            .collect();
                        self.beside(&others, |s| s.uninit(a, "join or string"))?;
                    }
                }
                if rest.len() != items.len() && items.iter().any(|v| !v.is_defined()) {
                    return Err(unsupported(
                        "naming an undefined element of a list passed to join",
                    ));
                }
                one(perl::join(&sep, &items))
            }
            "sprintf" => {
                let Some((fmt_e, rest)) = args.split_first() else {
                    return Err(unsupported("sprintf arity"));
                };
                let fmt = self.scalar(fmt_e)?;
                let others: Vec<&Expr> = rest.iter().collect();
                self.beside(&others, |s| s.string_operand(fmt_e, &fmt, "sprintf"))?;
                let mut values = Vec::new();
                let mut sources = Vec::new();
                for a in rest {
                    let vs = self.list(a)?;
                    let single = vs.len() == 1;
                    for v in vs {
                        sources.push(if single { Some(a) } else { None });
                        values.push(v);
                    }
                }
                let all_args: Vec<&Expr> = args.iter().collect();
                self.sprintf_checks(&fmt.to_bytes(), &values, &sources, &all_args)?;
                // sv_vcatpvfn_flags handles a format of exactly "%.0f" with one
                // argument on a fast path that reads the argument's value
                // once more, so an undefined argument warns twice
                if fmt.to_bytes().as_ref() == b"%.0f"
                    && values.len() == 1
                    && !values[0].is_defined()
                {
                    let Some(e) = sources[0] else {
                        unreachable!("one value from one argument")
                    };
                    self.uninit(e, "sprintf")?;
                }
                one(Scalar::Str(perl::sprintf(&fmt.to_bytes(), &values)?))
            }
            "unpack" => {
                let [t, d] = args else {
                    return Err(unsupported("unpack arity"));
                };
                let tmpl = self.scalar(t)?;
                let data = self.scalar(d)?;
                self.beside(&[d], |s| s.string_operand(t, &tmpl, "unpack"))?;
                self.beside(&[t], |s| s.string_operand(d, &data, "unpack"))?;
                if want_list {
                    perl::unpack(&tmpl.to_bytes(), &data.to_bytes())
                } else {
                    one(perl::unpack_scalar(&tmpl.to_bytes(), &data.to_bytes())?)
                }
            }
            "pack" => {
                let Some((t, rest)) = args.split_first() else {
                    return Err(unsupported("pack arity"));
                };
                let tmpl = self.scalar(t)?;
                self.string_operand(t, &tmpl, "pack")?;
                let mut values = Vec::new();
                for a in rest {
                    values.extend(self.list(a)?);
                }
                if values.iter().any(|v| {
                    !v.is_defined() || matches!(v, Scalar::Str(s) if !looks_like_number(s))
                }) {
                    return Err(unsupported("pack of an undefined or non-numeric value"));
                }
                one(Scalar::Str(perl::pack(&tmpl.to_bytes(), &values)?))
            }
            "split" => self.split(args, want_list),
            "reverse" => {
                if !want_list {
                    return Err(unsupported("reverse in scalar context"));
                }
                let mut items = Vec::new();
                for a in args {
                    items.extend(self.list(a)?);
                }
                Ok(perl::reverse_list(&items))
            }
            _ => {
                let full = format!("{}::{name}", self.site.package());
                let (reader_first, args) = self.sub_args(args)?;
                self.call_sub(&full, reader_first, args, want_list)
            }
        }
    }

    fn split(&mut self, args: &[Expr], want_list: bool) -> Result<Vec<Scalar>, PerlError> {
        if !(1..=3).contains(&args.len()) {
            return Err(unsupported("split arity"));
        }
        let subject_e = args.get(1).ok_or_else(|| unsupported("split of $_"))?;
        let subject = self.scalar(subject_e)?;
        if !subject.is_defined() {
            return Err(unsupported("split of an undefined value"));
        }
        let limit = match args.get(2) {
            Some(e) => {
                let v = self.scalar(e)?;
                if !v.is_defined() {
                    return Err(unsupported("split with an undefined limit"));
                }
                self.numeric_operand(e, &v, "split")?;
                v.to_iv()
            }
            None => 0,
        };
        let fields = match &args[0] {
            Expr::Str(s) if s == b" " => perl::split_awk(&subject, limit),
            Expr::Match {
                target,
                regex,
                negate: false,
            } if matches!(target.as_ref(), Expr::Scalar(n) if n == "_") => {
                regex::split(&regex.pattern, &regex.flags, &subject, limit)?
            }
            // a string other than " " is a pattern
            Expr::Str(s) => regex::split(s, "", &subject, limit)?,
            _ => return Err(unsupported("split pattern")),
        };
        if want_list {
            Ok(fields)
        } else {
            Ok(vec![Scalar::Int(fields.len() as i64)])
        }
    }

    /// The warnings Perl's sprintf gives about its arguments: undefined
    /// arguments (`in sprintf`), and `Missing argument`/`Redundant argument
    /// in sprintf`.
    fn sprintf_checks(
        &mut self,
        fmt: &[u8],
        values: &[Scalar],
        sources: &[Option<&Expr>],
        all_args: &[&Expr],
    ) -> Result<(), PerlError> {
        let mut next = 0usize;
        let mut i = 0;
        while i < fmt.len() {
            if fmt[i] != b'%' {
                i += 1;
                continue;
            }
            i += 1;
            if fmt.get(i) == Some(&b'%') {
                i += 1;
                continue;
            }
            // %N$ explicit index
            let digits_start = i;
            while fmt.get(i).is_some_and(|c| c.is_ascii_digit()) {
                i += 1;
            }
            if fmt.get(i) == Some(&b'$') && i > digits_start {
                return Err(unsupported("sprintf explicit argument index"));
            }
            i = digits_start;
            while fmt.get(i).is_some_and(|c| b"-+ 0#".contains(c)) {
                i += 1;
            }
            let mut consumed: Vec<bool> = Vec::new(); // true: numeric use
            if fmt.get(i) == Some(&b'*') {
                consumed.push(true);
                i += 1;
            } else {
                while fmt.get(i).is_some_and(|c| c.is_ascii_digit()) {
                    i += 1;
                }
            }
            if fmt.get(i) == Some(&b'.') {
                i += 1;
                if fmt.get(i) == Some(&b'*') {
                    consumed.push(true);
                    i += 1;
                } else {
                    while fmt.get(i).is_some_and(|c| c.is_ascii_digit()) {
                        i += 1;
                    }
                }
            }
            while fmt.get(i).is_some_and(|c| b"hlqLVjzt".contains(c)) {
                i += 1;
            }
            let Some(&conv) = fmt.get(i) else {
                return Err(unsupported("sprintf format ends inside a directive"));
            };
            i += 1;
            match conv {
                b's' => consumed.push(false),
                b'c' | b'd' | b'i' | b'D' | b'u' | b'U' | b'o' | b'O' | b'x' | b'X' | b'b'
                | b'B' | b'e' | b'E' | b'f' | b'F' | b'g' | b'G' => consumed.push(true),
                _ => return Err(unsupported("sprintf directive Perl calls invalid")),
            }
            for numeric in consumed {
                let Some(v) = values.get(next) else {
                    perl_warn(self.env, "Missing argument in sprintf")?;
                    next += 1;
                    continue;
                };
                let source = sources[next];
                next += 1;
                match (v, source) {
                    (Scalar::Undef, Some(e)) => {
                        let others: Vec<&Expr> = all_args
                            .iter()
                            .filter(|o| !std::ptr::eq(**o, e))
                            .copied()
                            .collect();
                        self.beside(&others, |s| s.uninit(e, "sprintf"))?
                    }
                    (Scalar::Undef, None) => {
                        return Err(unsupported(
                            "naming an undefined element of a list passed to sprintf",
                        ))
                    }
                    (Scalar::Str(s), _) if numeric && !looks_like_number(s) => {
                        warn_non_numeric(self.env, s, "sprintf")?
                    }
                    _ => {}
                }
            }
        }
        if next < values.len() {
            perl_warn(self.env, "Redundant argument in sprintf")?;
        }
        Ok(())
    }
}

/// The builtins [`Evaluator::call`] implements.
fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "defined"
            | "exp"
            | "log"
            | "sqrt"
            | "abs"
            | "int"
            | "sin"
            | "cos"
            | "atan2"
            | "length"
            | "lc"
            | "uc"
            | "ucfirst"
            | "ord"
            | "chr"
            | "hex"
            | "ref"
            | "substr"
            | "index"
            | "join"
            | "sprintf"
            | "unpack"
            | "pack"
            | "split"
            | "reverse"
    )
}

/// A reference in a text is its address, which differs from run to run.
fn no_address(v: &Scalar) -> Result<(), PerlError> {
    match v.ref_type() {
        Some(kind) => Err(unsupported(format!("the address of a {kind} in a text"))),
        None => Ok(()),
    }
}

/// Whether `e` involves no variable, so it can't be the undefined operand
/// Perl's warning names.
fn is_constant(e: &Expr) -> bool {
    match e {
        Expr::Num(_) | Expr::Str(_) => true,
        Expr::Interp(parts) => parts.iter().all(|p| matches!(p, Part::Lit(_))),
        Expr::Unary(_, x) | Expr::Not(x) => is_constant(x),
        Expr::Binary(_, l, r) | Expr::Logical(_, l, r) => is_constant(l) && is_constant(r),
        Expr::Cond(c, t, f) => is_constant(c) && is_constant(t) && is_constant(f),
        Expr::List(items) => items.iter().all(is_constant),
        _ => false,
    }
}

/// A resolved assignment target.
enum Lvalue {
    /// A site scalar variable, by name (`val` for `$val`).
    Var(String),
    /// A member of the ExifTool object.
    Member(String, Vec<Vec<u8>>),
}

impl Lvalue {
    /// An expression naming the target, for warnings.
    fn expr(&self) -> Expr {
        match self {
            Lvalue::Var(name) => Expr::Scalar(name.clone()),
            Lvalue::Member(name, _) => Expr::Member(name.clone(), Vec::new()),
        }
    }
}

fn last_or_undef(mut v: Vec<Scalar>) -> Scalar {
    v.pop().unwrap_or_default()
}

fn not_a_hash_ref(v: &Scalar) -> PerlError {
    not_a_ref(v, "HASH")
}

/// `strict refs` refuses a string used as a reference.
fn not_a_ref(v: &Scalar, kind: &str) -> PerlError {
    if v.ref_type().is_some() {
        return PerlError::Die(format!("Not a {kind} reference"));
    }
    // Perl shows the first 32 bytes, then `...` after the quote
    let bytes = v.to_bytes();
    if !bytes.is_ascii() {
        return PerlError::Unsupported(format!(
            "strict-refs die quoting non-ASCII bytes as a {kind} ref"
        ));
    }
    let shown = String::from_utf8_lossy(&bytes[..bytes.len().min(32)]).into_owned();
    let more = if bytes.len() > 32 { "..." } else { "" };
    PerlError::Die(format!(
        "Can't use string (\"{shown}\"{more}) as a {kind} ref while \"strict refs\" in use"
    ))
}

/// The operator name Perl's warnings use (`OP_DESC`).
fn binop_name(op: BinOp) -> &'static str {
    use BinOp::*;
    match op {
        Add => "addition (+)",
        Sub => "subtraction (-)",
        Mul => "multiplication (*)",
        Div => "division (/)",
        Mod => "modulus (%)",
        Pow => "exponentiation (**)",
        Concat => "concatenation (.) or string",
        Repeat => "repeat (x)",
        NumEq => "numeric eq (==)",
        NumNe => "numeric ne (!=)",
        NumLt => "numeric lt (<)",
        NumGt => "numeric gt (>)",
        NumLe => "numeric le (<=)",
        NumGe => "numeric ge (>=)",
        NumCmp => "numeric comparison (<=>)",
        StrEq => "string eq",
        StrNe => "string ne",
        StrLt => "string lt",
        StrGt => "string gt",
        StrLe => "string le",
        StrGe => "string ge",
        StrCmp => "string comparison (cmp)",
        BitAnd => "bitwise and (&)",
        BitOr => "bitwise or (|)",
        BitXor => "bitwise xor (^)",
        ShiftLeft => "left bitshift (<<)",
        ShiftRight => "right bitshift (>>)",
    }
}
