//! A parser for the single Perl expressions in ExifTool's tables.
//!
//! It accepts one expression (no statements, `my`, blocks or statement
//! modifiers) built from the operators and terms below, with Perl's
//! precedence (perlop, "Operator Precedence and Associativity"). Anything
//! else is a parse error, and the caller treats the text as unported. These
//! are the forms frozen for the milestone-1 expression experiment.
//!
//! Terms: numbers (decimal, `0x` hex, exponents, `_` separators),
//! single- and double-quoted strings (double-quoted with `\` escapes and
//! interpolation of `$name`, `${name}`, `$name[...]`, `$name{...}` and
//! `@name`), `undef`, scalar, array and hash variables, `$name[i]`,
//! `$name{k}`, `$$name` (scalar dereference), `$$name{k}{...}` and
//! `$name->{k}` (members of the ExifTool object), parenthesized lists,
//! calls `name(...)`, named unary operators (`defined`, `exp`, `int`, ...),
//! list operators (`sprintf`, `join`, `unpack`, ...), method calls
//! `$self->Name(...)`, and `m//`-style matches.
//!
//! Operators: `or and not , = += -= *= /= .= ?: || && | ^ & == != <=> eq ne
//! cmp < > <= >= lt gt le ge << >> + - . * / % x =~ !~ ! ~ \ unary - **`.

use crate::perl::Scalar;

/// A parsed expression.
#[derive(Clone, Debug)]
pub enum Expr {
    /// A numeric literal, already converted the way Perl's tokenizer does.
    Num(Scalar),
    /// A string literal with no interpolation.
    Str(Vec<u8>),
    /// A double-quoted string with interpolated variables.
    Interp(Vec<Part>),
    Undef,
    /// `$name`
    Scalar(String),
    /// `@name`
    Array(String),
    /// `%name`
    Hash(String),
    /// `$name[index]`
    Elem(String, Box<Expr>),
    /// `$name{key}`
    HashElem(String, Box<Expr>),
    /// `$$name`: dereference of a scalar reference.
    Deref(String),
    /// `$$self{A}{B}`, `$self->{A}`: a member of the ExifTool object, by the
    /// variable naming it and the keys.
    Member(String, Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// `&& || and or`: the operand values, not booleans.
    Logical(LogOp, Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `target = value`, or `target OP= value`.
    Assign(Option<BinOp>, Box<Expr>, Box<Expr>),
    /// `target =~ /re/` (negated for `!~`).
    Match {
        target: Box<Expr>,
        regex: Regex,
        negate: bool,
    },
    /// `name(args)` or `name args`: a builtin or a sub, unresolved.
    Call {
        name: String,
        args: Vec<Expr>,
    },
    /// `$self->name(args)`
    Method {
        invocant: String,
        name: String,
        args: Vec<Expr>,
    },
    /// `(a, b, ...)`
    List(Vec<Expr>),
}

/// A piece of a double-quoted string.
#[derive(Clone, Debug)]
pub enum Part {
    Lit(Vec<u8>),
    /// An interpolated scalar expression.
    Scalar(Expr),
    /// An interpolated array, joined with `$"` (a space).
    Array(Expr),
}

/// A regex literal: the pattern text as written (not interpolated; a
/// pattern that would interpolate a variable is rejected) and its
/// modifiers.
#[derive(Clone, Debug)]
pub struct Regex {
    pub pattern: Vec<u8>,
    pub flags: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    /// `-`
    Neg,
    /// `!`
    Not,
    /// `~`
    Complement,
    /// `\`
    Ref,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Concat,
    Repeat,
    NumEq,
    NumNe,
    NumLt,
    NumGt,
    NumLe,
    NumGe,
    NumCmp,
    StrEq,
    StrNe,
    StrLt,
    StrGt,
    StrLe,
    StrGe,
    StrCmp,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogOp {
    And,
    Or,
}

/// Why a text is not a single expression this parser accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError(pub String);

/// Builtins that parse as named unary operators: one optional operand,
/// binding tighter than comparison operators.
const NAMED_UNARY: &[&str] = &[
    "defined", "exp", "log", "sqrt", "abs", "int", "length", "lc", "uc", "ucfirst", "lcfirst",
    "hex", "oct", "ord", "chr", "ref", "sin", "cos", "undef",
];

/// Builtins that parse as list operators: without parentheses they take
/// every comma-separated term to their right.
const LIST_OPERATORS: &[&str] = &[
    "sprintf", "join", "unpack", "pack", "split", "substr", "index", "atan2", "reverse", "sort",
];

/// Parse `text` as one Perl expression. Trailing whitespace, comments and
/// one trailing `;` are allowed, as in a string eval.
pub fn parse(text: &[u8]) -> Result<Expr, ParseError> {
    let mut p = Parser { s: text, i: 0 };
    p.skip_space();
    if p.at_end() {
        return Err(ParseError("empty expression".into()));
    }
    let e = p.parse_low_or()?;
    p.skip_space();
    if p.peek() == Some(b';') {
        p.i += 1;
        p.skip_space();
    }
    if !p.at_end() {
        return Err(p.error("more than one expression"));
    }
    Ok(e)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

impl<'a> Parser<'a> {
    fn error(&self, what: &str) -> ParseError {
        let rest = String::from_utf8_lossy(&self.s[self.i.min(self.s.len())..]);
        let rest: String = rest.chars().take(30).collect();
        ParseError(format!("{what} at offset {} ({rest:?})", self.i))
    }

    fn at_end(&self) -> bool {
        self.i >= self.s.len()
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn peek_at(&self, k: usize) -> Option<u8> {
        self.s.get(self.i + k).copied()
    }

    fn skip_space(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.i += 1;
            } else if b == b'#' {
                while let Some(b) = self.peek() {
                    self.i += 1;
                    if b == b'\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    /// After skipping space, does the input continue with `op` (and, for a
    /// word operator, not with more identifier characters)?
    fn looking_at(&mut self, op: &str) -> bool {
        self.skip_space();
        let op = op.as_bytes();
        if !self.s[self.i..].starts_with(op) {
            return false;
        }
        if is_ident(op[op.len() - 1]) {
            return !self.s.get(self.i + op.len()).copied().is_some_and(is_ident);
        }
        true
    }

    /// Consume `op` if it is next and not the start of a longer operator in
    /// `longer`.
    fn eat_op(&mut self, op: &str, longer: &[&str]) -> bool {
        if !self.looking_at(op) {
            return false;
        }
        if longer
            .iter()
            .any(|l| self.s[self.i..].starts_with(l.as_bytes()))
        {
            return false;
        }
        self.i += op.len();
        true
    }

    fn expect(&mut self, op: &str) -> Result<(), ParseError> {
        if self.eat_op(op, &[]) {
            Ok(())
        } else {
            Err(self.error(&format!("expected {op:?}")))
        }
    }

    // or, xor
    fn parse_low_or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_low_and()?;
        loop {
            if self.eat_op("or", &[]) {
                let right = self.parse_low_and()?;
                left = Expr::Logical(LogOp::Or, Box::new(left), Box::new(right));
            } else if self.looking_at("xor") {
                return Err(self.error("xor"));
            } else {
                return Ok(left);
            }
        }
    }

    fn parse_low_and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_low_not()?;
        while self.eat_op("and", &[]) {
            let right = self.parse_low_not()?;
            left = Expr::Logical(LogOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_low_not(&mut self) -> Result<Expr, ParseError> {
        if self.eat_op("not", &[]) {
            let operand = self.parse_low_not()?;
            return Ok(Expr::Not(Box::new(operand)));
        }
        self.parse_comma()
    }

    /// The comma operator: a list, unless there is a single item.
    fn parse_comma(&mut self) -> Result<Expr, ParseError> {
        let first = self.parse_assign()?;
        if !self.comma_next() {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat_comma() {
            if self.list_ends() {
                break;
            }
            items.push(self.parse_assign()?);
        }
        Ok(Expr::List(items))
    }

    fn comma_next(&mut self) -> bool {
        self.looking_at(",") || self.looking_at("=>")
    }

    fn eat_comma(&mut self) -> bool {
        self.eat_op(",", &[]) || self.eat_op("=>", &[])
    }

    /// End of a list: a closing bracket, `;`, the end, or a low-precedence
    /// word operator.
    fn list_ends(&mut self) -> bool {
        self.skip_space();
        matches!(self.peek(), None | Some(b')' | b']' | b'}' | b';' | b':'))
            || self.looking_at("or")
            || self.looking_at("and")
    }

    fn parse_assign(&mut self) -> Result<Expr, ParseError> {
        let target = self.parse_cond()?;
        const OPS: &[(&str, Option<BinOp>)] = &[
            ("**=", Some(BinOp::Pow)),
            ("+=", Some(BinOp::Add)),
            ("-=", Some(BinOp::Sub)),
            ("*=", Some(BinOp::Mul)),
            ("/=", Some(BinOp::Div)),
            (".=", Some(BinOp::Concat)),
            ("|=", Some(BinOp::BitOr)),
            ("&=", Some(BinOp::BitAnd)),
        ];
        for (text, op) in OPS {
            if self.eat_op(text, &[]) {
                let value = self.parse_assign()?;
                return Ok(Expr::Assign(*op, Box::new(target), Box::new(value)));
            }
        }
        if self.eat_op("=", &["==", "=~", "=>"]) {
            let value = self.parse_assign()?;
            return Ok(Expr::Assign(None, Box::new(target), Box::new(value)));
        }
        if ["||=", "&&=", "//=", "x=", "%=", "^=", "<<=", ">>="]
            .iter()
            .any(|op| self.looking_at(op))
        {
            return Err(self.error("assignment operator"));
        }
        Ok(target)
    }

    fn parse_cond(&mut self) -> Result<Expr, ParseError> {
        let cond = self.parse_oror()?;
        if !self.eat_op("?", &[]) {
            return Ok(cond);
        }
        let then = self.parse_assign()?;
        self.expect(":")?;
        let otherwise = self.parse_cond()?;
        Ok(Expr::Cond(
            Box::new(cond),
            Box::new(then),
            Box::new(otherwise),
        ))
    }

    fn parse_oror(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_andand()?;
        loop {
            if self.eat_op("||", &["||="]) {
                let right = self.parse_andand()?;
                left = Expr::Logical(LogOp::Or, Box::new(left), Box::new(right));
            } else if self.looking_at("//") {
                return Err(self.error("defined-or"));
            } else {
                return Ok(left);
            }
        }
    }

    fn parse_andand(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_bitor()?;
        while self.eat_op("&&", &["&&="]) {
            let right = self.parse_bitor()?;
            left = Expr::Logical(LogOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_bitand()?;
        loop {
            let op = if self.eat_op("|", &["||", "|="]) {
                BinOp::BitOr
            } else if self.eat_op("^", &["^="]) {
                BinOp::BitXor
            } else {
                return Ok(left);
            };
            let right = self.parse_bitand()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn parse_bitand(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_equality()?;
        while self.eat_op("&", &["&&", "&="]) {
            let right = self.parse_equality()?;
            left = Expr::Binary(BinOp::BitAnd, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, ParseError> {
        let left = self.parse_relational()?;
        let op = if self.eat_op("==", &[]) {
            BinOp::NumEq
        } else if self.eat_op("!=", &[]) {
            BinOp::NumNe
        } else if self.eat_op("<=>", &[]) {
            BinOp::NumCmp
        } else if self.eat_op("eq", &[]) {
            BinOp::StrEq
        } else if self.eat_op("ne", &[]) {
            BinOp::StrNe
        } else if self.eat_op("cmp", &[]) {
            BinOp::StrCmp
        } else {
            return Ok(left);
        };
        let right = self.parse_relational()?;
        Ok(Expr::Binary(op, Box::new(left), Box::new(right)))
    }

    fn parse_relational(&mut self) -> Result<Expr, ParseError> {
        let left = self.parse_shift()?;
        let op = if self.eat_op("<=", &["<=>"]) {
            BinOp::NumLe
        } else if self.eat_op(">=", &[]) {
            BinOp::NumGe
        } else if self.eat_op("<", &["<<", "<=", "<=>"]) {
            BinOp::NumLt
        } else if self.eat_op(">", &[">>", ">="]) {
            BinOp::NumGt
        } else if self.eat_op("lt", &[]) {
            BinOp::StrLt
        } else if self.eat_op("gt", &[]) {
            BinOp::StrGt
        } else if self.eat_op("le", &[]) {
            BinOp::StrLe
        } else if self.eat_op("ge", &[]) {
            BinOp::StrGe
        } else {
            return Ok(left);
        };
        let right = self.parse_shift()?;
        Ok(Expr::Binary(op, Box::new(left), Box::new(right)))
    }

    fn parse_shift(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_additive()?;
        loop {
            let op = if self.eat_op("<<", &["<<="]) {
                BinOp::ShiftLeft
            } else if self.eat_op(">>", &[">>="]) {
                BinOp::ShiftRight
            } else {
                return Ok(left);
            };
            let right = self.parse_additive()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn parse_additive(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = if self.eat_op("+", &["+="]) {
                BinOp::Add
            } else if self.eat_op("-", &["-="]) {
                BinOp::Sub
            } else if self.eat_op(".", &[".=", ".."]) {
                BinOp::Concat
            } else {
                return Ok(left);
            };
            let right = self.parse_multiplicative()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_bind()?;
        loop {
            let op = if self.eat_op("*", &["**", "*="]) {
                BinOp::Mul
            } else if self.eat_op("/", &["/=", "//"]) {
                BinOp::Div
            } else if self.eat_op("%", &["%="]) {
                BinOp::Mod
            } else if self.repeat_next() {
                self.i += 1;
                BinOp::Repeat
            } else {
                return Ok(left);
            };
            let right = self.parse_bind()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    /// `x` as the repetition operator (in operator position, followed by
    /// something that is not an identifier character other than a digit).
    fn repeat_next(&mut self) -> bool {
        self.skip_space();
        self.peek() == Some(b'x')
            && self.peek_at(1) != Some(b'=')
            && !self
                .peek_at(1)
                .is_some_and(|b| is_ident(b) && !b.is_ascii_digit())
    }

    fn parse_bind(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_unary()?;
        loop {
            let negate = if self.eat_op("=~", &[]) {
                false
            } else if self.eat_op("!~", &[]) {
                true
            } else {
                return Ok(left);
            };
            self.skip_space();
            let regex = self.parse_match_literal()?;
            left = Expr::Match {
                target: Box::new(left),
                regex,
                negate,
            };
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        self.skip_space();
        let op = match self.peek() {
            Some(b'!') if self.peek_at(1) != Some(b'~') && self.peek_at(1) != Some(b'=') => {
                UnOp::Not
            }
            Some(b'~') => UnOp::Complement,
            Some(b'\\') => UnOp::Ref,
            Some(b'-') if self.peek_at(1) != Some(b'=') && self.peek_at(1) != Some(b'-') => {
                // a negative numeric literal is still unary minus applied to
                // the literal, as in Perl (`-2**2` is -4)
                UnOp::Neg
            }
            Some(b'+') if self.peek_at(1) != Some(b'+') && self.peek_at(1) != Some(b'=') => {
                self.i += 1;
                return self.parse_unary();
            }
            _ => return self.parse_pow(),
        };
        self.i += 1;
        let operand = self.parse_unary()?;
        Ok(Expr::Unary(op, Box::new(operand)))
    }

    fn parse_pow(&mut self) -> Result<Expr, ParseError> {
        let base = self.parse_postfix()?;
        if self.eat_op("**", &["**="]) {
            let exponent = self.parse_unary()?;
            return Ok(Expr::Binary(BinOp::Pow, Box::new(base), Box::new(exponent)));
        }
        Ok(base)
    }

    fn parse_postfix(&mut self) -> Result<Expr, ParseError> {
        let term = self.parse_term()?;
        if self.looking_at("++") || self.looking_at("--") {
            return Err(self.error("increment"));
        }
        Ok(term)
    }

    fn parse_term(&mut self) -> Result<Expr, ParseError> {
        self.skip_space();
        let Some(b) = self.peek() else {
            return Err(self.error("expected a term"));
        };
        match b {
            b'(' => {
                self.i += 1;
                if self.eat_op(")", &[]) {
                    return Ok(Expr::List(Vec::new()));
                }
                let inner = self.parse_low_or()?;
                self.expect(")")?;
                if self.looking_at("[") {
                    return Err(self.error("list slice"));
                }
                Ok(match inner {
                    Expr::List(items) => Expr::List(items),
                    other => Expr::List(vec![other]),
                })
            }
            b'0'..=b'9' => self.parse_number(),
            b'.' if self.peek_at(1).is_some_and(|d| d.is_ascii_digit()) => self.parse_number(),
            b'\'' => {
                self.i += 1;
                Ok(Expr::Str(self.parse_single_quoted(b'\'')?))
            }
            b'"' => {
                self.i += 1;
                self.parse_double_quoted(b'"')
            }
            b'$' => self.parse_scalar_term(),
            b'@' => {
                self.i += 1;
                let name = self.parse_ident()?;
                Ok(Expr::Array(name))
            }
            b'%' => {
                self.i += 1;
                let name = self.parse_ident()?;
                Ok(Expr::Hash(name))
            }
            b'/' => Ok(Expr::Match {
                target: Box::new(Expr::Scalar("_".into())),
                regex: self.parse_match_literal()?,
                negate: false,
            }),
            _ if is_ident_start(b) => self.parse_word(),
            _ => Err(self.error("unsupported term")),
        }
    }

    fn parse_ident(&mut self) -> Result<String, ParseError> {
        let start = self.i;
        if !self.peek().is_some_and(is_ident_start) {
            return Err(self.error("expected a name"));
        }
        while self.peek().is_some_and(is_ident) {
            self.i += 1;
        }
        Ok(String::from_utf8(self.s[start..self.i].to_vec()).expect("ASCII name"))
    }

    /// A bareword, possibly package-qualified (`Image::ExifTool::Exif::X`).
    fn parse_qualified(&mut self) -> Result<String, ParseError> {
        let mut name = self.parse_ident()?;
        while self.peek() == Some(b':') && self.peek_at(1) == Some(b':') {
            self.i += 2;
            name.push_str("::");
            name.push_str(&self.parse_ident()?);
        }
        Ok(name)
    }

    fn parse_number(&mut self) -> Result<Expr, ParseError> {
        let start = self.i;
        if self.peek() == Some(b'0') && matches!(self.peek_at(1), Some(b'x' | b'X')) {
            self.i += 2;
            let mut value: u64 = 0;
            let mut digits = 0;
            while let Some(b) = self.peek() {
                if b == b'_' {
                    self.i += 1;
                    continue;
                }
                let Some(d) = (b as char).to_digit(16) else {
                    break;
                };
                value = value
                    .checked_mul(16)
                    .and_then(|v| v.checked_add(d as u64))
                    .ok_or_else(|| self.error("hex literal overflows"))?;
                digits += 1;
                self.i += 1;
            }
            if digits == 0 {
                return Err(self.error("hex literal"));
            }
            return Ok(Expr::Num(Scalar::from_uv(value)));
        }
        if self.peek() == Some(b'0') && self.peek_at(1).is_some_and(|d| d.is_ascii_digit()) {
            return Err(self.error("octal literal"));
        }
        let mut text = String::new();
        let mut is_float = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                text.push(b as char);
            } else if b != b'_' {
                break;
            }
            self.i += 1;
        }
        if self.peek() == Some(b'.') && self.peek_at(1) != Some(b'.') {
            is_float = true;
            text.push('.');
            self.i += 1;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    text.push(b as char);
                } else if b != b'_' {
                    break;
                }
                self.i += 1;
            }
        }
        if is_float
            && self.peek() == Some(b'.')
            && self.peek_at(1).is_some_and(|d| d.is_ascii_digit())
        {
            return Err(self.error("v-string"));
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let save = self.i;
            let mut exp = String::from("e");
            self.i += 1;
            if let Some(sign @ (b'+' | b'-')) = self.peek() {
                exp.push(sign as char);
                self.i += 1;
            }
            let digits_start = self.i;
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                exp.push(self.peek().unwrap() as char);
                self.i += 1;
            }
            if self.i == digits_start {
                self.i = save;
            } else {
                is_float = true;
                text.push_str(&exp);
            }
        }
        if self.peek().is_some_and(is_ident_start) {
            return Err(self.error("number followed by a name"));
        }
        if text.starts_with('.') {
            text.insert(0, '0');
        }
        if !is_float {
            if let Ok(v) = text.parse::<u64>() {
                return Ok(Expr::Num(Scalar::from_uv(v)));
            }
        }
        let value: f64 = text
            .parse()
            .map_err(|_| ParseError(format!("bad number {:?}", &self.s[start..self.i])))?;
        Ok(Expr::Num(Scalar::Float(value)))
    }

    /// The body of a `'...'` string: only `\\` and `\'` are escapes.
    fn parse_single_quoted(&mut self, close: u8) -> Result<Vec<u8>, ParseError> {
        let mut out = Vec::new();
        loop {
            let Some(b) = self.peek() else {
                return Err(self.error("unterminated string"));
            };
            self.i += 1;
            if b == close {
                return Ok(out);
            }
            if b == b'\\' && matches!(self.peek(), Some(c) if c == close || c == b'\\') {
                out.push(self.peek().unwrap());
                self.i += 1;
                continue;
            }
            out.push(b);
        }
    }

    /// The body of a `"..."` string, with escapes and interpolation.
    fn parse_double_quoted(&mut self, close: u8) -> Result<Expr, ParseError> {
        let mut parts = Vec::new();
        let mut lit = Vec::new();
        loop {
            let Some(b) = self.peek() else {
                return Err(self.error("unterminated string"));
            };
            if b == close {
                self.i += 1;
                break;
            }
            match b {
                b'\\' => {
                    self.i += 1;
                    self.parse_escape(&mut lit)?;
                }
                b'$' if !self.interpolates_scalar() => {
                    return Err(self.error(
                        "`$` in a string that is not `$name`, `${name}` or `$1` (Perl interpolates `$ name`, `$.` and `$#name`, and rejects a final `$`)",
                    ));
                }
                b'$' => {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(std::mem::take(&mut lit)));
                    }
                    let e = self.parse_interpolated_scalar()?;
                    parts.push(Part::Scalar(e));
                }
                b'@' if self
                    .peek_at(1)
                    .is_some_and(|c| is_ident_start(c) || c == b'{') =>
                {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(std::mem::take(&mut lit)));
                    }
                    self.i += 1;
                    if self.peek() == Some(b'{') {
                        return Err(self.error("array block interpolation"));
                    }
                    let name = self.parse_ident()?;
                    if matches!(self.peek(), Some(b'[' | b'{')) {
                        return Err(self.error("slice interpolation"));
                    }
                    parts.push(Part::Array(Expr::Array(name)));
                }
                _ => {
                    lit.push(b);
                    self.i += 1;
                }
            }
        }
        if parts.is_empty() {
            return Ok(Expr::Str(lit));
        }
        if !lit.is_empty() {
            parts.push(Part::Lit(lit));
        }
        Ok(Expr::Interp(parts))
    }

    /// Whether the `$` at the cursor starts one of the interpolated forms
    /// this parser handles: `$name`, `${...}`, `$$...` and `$1`.
    fn interpolates_scalar(&self) -> bool {
        self.peek_at(1)
            .is_some_and(|c| is_ident_start(c) || c == b'{' || c.is_ascii_digit() || c == b'$')
    }

    fn parse_interpolated_scalar(&mut self) -> Result<Expr, ParseError> {
        self.i += 1; // '$'
        let name = if self.peek() == Some(b'{') {
            self.i += 1;
            let name = self.parse_ident()?;
            if self.peek() != Some(b'}') {
                return Err(self.error("expression in ${...}"));
            }
            self.i += 1;
            // `"${val}[1]"` is `$val` followed by the text `[1]`
            return Ok(Expr::Scalar(name));
        } else if self.peek() == Some(b'$') {
            return Err(self.error("dereference in a string"));
        } else if self.peek().is_some_and(|c| c.is_ascii_digit()) {
            let start = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
            return Ok(Expr::Scalar(
                String::from_utf8(self.s[start..self.i].to_vec()).expect("digits"),
            ));
        } else {
            let name = self.parse_ident()?;
            if self.peek() == Some(b':') && self.peek_at(1) == Some(b':') {
                return Err(self.error("package variable in a string"));
            }
            name
        };
        match self.peek() {
            Some(b'[') => {
                // Perl guesses whether `[` starts a subscript (intuit_more);
                // accept only the unambiguous forms: digits or a variable
                self.i += 1;
                let index = self.parse_low_or()?;
                if !matches!(
                    index,
                    Expr::Num(_) | Expr::Scalar(_) | Expr::Unary(UnOp::Neg, _)
                ) {
                    return Err(self.error("complex subscript in a string"));
                }
                self.expect("]")?;
                Ok(Expr::Elem(name, Box::new(index)))
            }
            Some(b'{') => Err(self.error("hash element in a string")),
            Some(b'-') if self.peek_at(1) == Some(b'>') => Err(self.error("-> in a string")),
            _ => Ok(Expr::Scalar(name)),
        }
    }

    /// One backslash escape of a double-quoted string or a regex
    /// replacement (the backslash is consumed).
    fn parse_escape(&mut self, out: &mut Vec<u8>) -> Result<(), ParseError> {
        let Some(c) = self.peek() else {
            return Err(self.error("unterminated escape"));
        };
        self.i += 1;
        match c {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'f' => out.push(0x0c),
            b'a' => out.push(0x07),
            b'e' => out.push(0x1b),
            b'0'..=b'7' => {
                let mut v: u32 = (c - b'0') as u32;
                for _ in 0..2 {
                    match self.peek() {
                        Some(d @ b'0'..=b'7') => {
                            v = v * 8 + (d - b'0') as u32;
                            self.i += 1;
                        }
                        _ => break,
                    }
                }
                if v > 0xff {
                    return Err(self.error("octal escape above 255"));
                }
                out.push(v as u8);
            }
            b'x' => {
                if self.peek() == Some(b'{') {
                    return Err(self.error("\\x{...}"));
                }
                let mut v: u32 = 0;
                for _ in 0..2 {
                    match self.peek().and_then(|d| (d as char).to_digit(16)) {
                        Some(d) => {
                            v = v * 16 + d;
                            self.i += 1;
                        }
                        None => break,
                    }
                }
                out.push(v as u8);
            }
            b'c' | b'N' | b'u' | b'l' | b'U' | b'L' | b'Q' | b'E' => {
                return Err(self.error("case or control escape"));
            }
            _ if c.is_ascii_alphanumeric() => {
                return Err(self.error("unknown escape"));
            }
            _ => out.push(c),
        }
        Ok(())
    }

    /// `$name`, `$name[...]`, `$name{...}`, `$$name`, `$$name{...}...`,
    /// `$name->{...}`, `$name->Method(...)`, `$1`.
    fn parse_scalar_term(&mut self) -> Result<Expr, ParseError> {
        self.i += 1; // '$'
        if self.peek() == Some(b'$') {
            self.i += 1;
            let name = self.parse_ident()?;
            if self.peek() == Some(b'{') {
                let keys = self.parse_hash_subscripts()?;
                return Ok(Expr::Member(name, keys));
            }
            if self.peek() == Some(b'[') {
                return Err(self.error("array dereference element"));
            }
            return Ok(Expr::Deref(name));
        }
        if self.peek() == Some(b'#') {
            return Err(self.error("$#array"));
        }
        if self.peek().is_some_and(|c| c.is_ascii_digit()) {
            let start = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
            return Ok(Expr::Scalar(
                String::from_utf8(self.s[start..self.i].to_vec()).expect("digits"),
            ));
        }
        if self.peek() == Some(b'{') {
            return Err(self.error("${...}"));
        }
        let name = self.parse_ident()?;
        if self.peek() == Some(b':') && self.peek_at(1) == Some(b':') {
            return Err(self.error("package variable"));
        }
        match self.peek() {
            Some(b'[') => {
                self.i += 1;
                let index = self.parse_low_or()?;
                self.expect("]")?;
                Ok(Expr::Elem(name, Box::new(index)))
            }
            Some(b'{') => {
                let mut keys = self.parse_hash_subscripts()?;
                if keys.len() != 1 {
                    return Err(self.error("nested element of a hash variable"));
                }
                Ok(Expr::HashElem(name, Box::new(keys.remove(0))))
            }
            _ => {
                self.skip_space();
                if self.peek() == Some(b'-') && self.peek_at(1) == Some(b'>') {
                    self.i += 2;
                    self.skip_space();
                    if self.peek() == Some(b'{') {
                        let keys = self.parse_hash_subscripts()?;
                        return Ok(Expr::Member(name, keys));
                    }
                    let method = self.parse_ident()?;
                    self.skip_space();
                    let args = if self.peek() == Some(b'(') {
                        self.parse_paren_args()?
                    } else {
                        Vec::new()
                    };
                    return Ok(Expr::Method {
                        invocant: name,
                        name: method,
                        args,
                    });
                }
                Ok(Expr::Scalar(name))
            }
        }
    }

    /// One or more `{key}` subscripts; a bareword key is a string.
    fn parse_hash_subscripts(&mut self) -> Result<Vec<Expr>, ParseError> {
        let mut keys = Vec::new();
        while self.peek() == Some(b'{') {
            self.i += 1;
            self.skip_space();
            let start = self.i;
            let bare = if self.peek().is_some_and(is_ident_start) {
                let word = self.parse_ident()?;
                self.skip_space();
                if self.peek() == Some(b'}') {
                    Some(word)
                } else {
                    self.i = start;
                    None
                }
            } else {
                None
            };
            let key = match bare {
                Some(word) => Expr::Str(word.into_bytes()),
                None => self.parse_low_or()?,
            };
            self.expect("}")?;
            keys.push(key);
            if self.peek() == Some(b'[')
                || (self.peek() == Some(b'-') && self.peek_at(1) == Some(b'>'))
            {
                return Err(self.error("array subscript or arrow after a hash element"));
            }
        }
        Ok(keys)
    }

    fn parse_paren_args(&mut self) -> Result<Vec<Expr>, ParseError> {
        self.expect("(")?;
        if self.eat_op(")", &[]) {
            return Ok(Vec::new());
        }
        let inner = self.parse_low_or()?;
        self.expect(")")?;
        Ok(match inner {
            Expr::List(items) => items,
            other => vec![other],
        })
    }

    fn parse_word(&mut self) -> Result<Expr, ParseError> {
        let start = self.i;
        let name = self.parse_qualified()?;
        match name.as_str() {
            "m" | "qr" | "s" | "tr" | "y" | "q" | "qq" | "qw" if self.quote_like_next() => {
                if name == "m" {
                    self.i = start;
                    return Ok(Expr::Match {
                        target: Box::new(Expr::Scalar("_".into())),
                        regex: self.parse_match_literal()?,
                        negate: false,
                    });
                }
                return Err(self.error(&format!("{name}// operator")));
            }
            "undef" => {
                self.skip_space();
                if self.peek() == Some(b'(') {
                    let args = self.parse_paren_args()?;
                    if !args.is_empty() {
                        return Err(self.error("undef(EXPR)"));
                    }
                }
                return Ok(Expr::Undef);
            }
            "my" | "our" | "local" | "return" | "if" | "unless" | "foreach" | "for" | "while"
            | "sub" | "do" | "eval" | "map" | "grep" | "last" | "next" | "require" | "die"
            | "warn" | "print" | "push" | "pop" | "shift" | "unshift" | "splice" | "keys"
            | "values" | "exists" | "delete" | "scalar" | "wantarray" | "lt" | "gt" | "le"
            | "ge" | "eq" | "ne" | "cmp" | "x" | "and" | "or" | "not" | "xor" => {
                return Err(self.error(&format!("keyword {name}")));
            }
            _ => {}
        }
        self.skip_space();
        if self.peek() == Some(b'(') {
            let args = self.parse_paren_args()?;
            return Ok(Expr::Call { name, args });
        }
        if self.peek() == Some(b'=') && self.peek_at(1) == Some(b'>') {
            return Err(self.error("bareword before =>"));
        }
        if NAMED_UNARY.contains(&name.as_str()) {
            if self.unary_operand_absent() {
                return Err(self.error(&format!("{name} without an operand")));
            }
            let operand = self.parse_shift()?;
            return Ok(Expr::Call {
                name,
                args: vec![operand],
            });
        }
        if LIST_OPERATORS.contains(&name.as_str()) {
            if self.list_ends() {
                return Ok(Expr::Call {
                    name,
                    args: Vec::new(),
                });
            }
            let first = self.parse_assign()?;
            let mut args = vec![first];
            while self.eat_comma() {
                if self.list_ends() {
                    break;
                }
                args.push(self.parse_assign()?);
            }
            return Ok(Expr::Call { name, args });
        }
        Err(self.error(&format!("bareword {name} without parentheses")))
    }

    fn quote_like_next(&self) -> bool {
        self.peek().is_some_and(|c| {
            !c.is_ascii_whitespace()
                && !is_ident(c)
                && c != b','
                && c != b';'
                && c != b')'
                && c != b'='
        })
    }

    /// A named unary operator with no operand (`defined` alone, or before
    /// an operator) applies to `$_`; not supported.
    fn unary_operand_absent(&mut self) -> bool {
        self.skip_space();
        matches!(
            self.peek(),
            None | Some(b')' | b';' | b',' | b'?' | b':' | b'=' | b'<' | b'>')
        ) || self.looking_at("or")
            || self.looking_at("and")
            || self.looking_at("eq")
            || self.looking_at("ne")
    }

    /// `/.../flags` or `m<delim>...<delim>flags`.
    fn parse_match_literal(&mut self) -> Result<Regex, ParseError> {
        self.skip_space();
        let open = match self.peek() {
            Some(b'/') => {
                self.i += 1;
                b'/'
            }
            Some(b'm')
                if self
                    .peek_at(1)
                    .is_some_and(|c| !is_ident(c) && !c.is_ascii_whitespace()) =>
            {
                self.i += 1;
                let d = self.peek().expect("delimiter");
                self.i += 1;
                d
            }
            _ => return Err(self.error("expected a match operator")),
        };
        let close = match open {
            b'{' => b'}',
            b'(' => b')',
            b'[' => b']',
            b'<' => b'>',
            other => other,
        };
        let pattern = self.scan_delimited(open, close)?;
        if open == b'\'' {
            return Err(self.error("m'' (no interpolation)"));
        }
        check_no_interpolation(&pattern).map_err(|what| self.error(what))?;
        let mut flags = String::new();
        while let Some(c) = self.peek() {
            if !c.is_ascii_alphabetic() {
                break;
            }
            if !b"imsx".contains(&c) {
                return Err(self.error(&format!("regex modifier {}", c as char)));
            }
            flags.push(c as char);
            self.i += 1;
        }
        Ok(Regex { pattern, flags })
    }

    /// The text up to the closing delimiter, as written: escaped
    /// delimiters keep their backslash, and nested bracket pairs count.
    fn scan_delimited(&mut self, open: u8, close: u8) -> Result<Vec<u8>, ParseError> {
        let mut out = Vec::new();
        let mut depth = 0;
        loop {
            let Some(b) = self.peek() else {
                return Err(self.error("unterminated pattern"));
            };
            self.i += 1;
            if b == b'\\' {
                let Some(next) = self.peek() else {
                    return Err(self.error("unterminated pattern"));
                };
                out.push(b);
                out.push(next);
                self.i += 1;
                continue;
            }
            if open != close && b == open {
                depth += 1;
            } else if b == close {
                if depth == 0 {
                    return Ok(out);
                }
                depth -= 1;
            }
            out.push(b);
        }
    }
}

/// Reject a pattern Perl would interpolate: `$` or `@` followed by a
/// variable name. A `$` before `)`, `|` or the end is an anchor.
fn check_no_interpolation(pattern: &[u8]) -> Result<(), &'static str> {
    let mut i = 0;
    while i < pattern.len() {
        match pattern[i] {
            b'\\' => i += 2,
            b'$' | b'@' => {
                let next = pattern.get(i + 1).copied();
                if next.is_some_and(|c| is_ident(c) || c == b'{' || c == b'$' || c == b':') {
                    return Err("variable interpolated into a pattern");
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    Ok(())
}
