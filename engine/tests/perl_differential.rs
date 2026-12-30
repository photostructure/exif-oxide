//! Runs a table of inputs through Perl and through `exif_oxide_engine::perl`
//! and `exif_oxide_engine::json`, and requires identical results: the same
//! bytes, the same undef, the same die message, and the same integer/double
//! type for each numeric result.
//!
//! The Perl side is `tests/perl/scalar_diff.pl`, run with the `perl` on
//! PATH (the perl that runs ExifTool) against vendored ExifTool in
//! `third-party/exiftool`; it compiles the JSON subs from the vendored
//! `exiftool` script itself. A case whose Rust result is
//! `PerlError::Unsupported` is not sent; `unsupported_expectation` says
//! which cases may and must return it, and the test fails on any other.

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

use exif_oxide_engine::json::{convert_binary, escape_json, format_json, BinaryOutput};
use exif_oxide_engine::perl::{self, LiteralMatcher, PerlError, PerlHash, Scalar};
use exif_oxide_engine::xmp::fix_utf8;

enum Outcome {
    One(Scalar),
    List(Vec<Scalar>),
}

struct Case {
    op: &'static str,
    args: Vec<Scalar>,
}

fn s(x: &[u8]) -> Scalar {
    Scalar::Str(x.to_vec())
}

fn arr(items: Vec<Scalar>) -> Scalar {
    Scalar::new_array(items)
}

fn hash(pairs: Vec<(&[u8], Scalar)>) -> Scalar {
    let mut h = PerlHash::new();
    for (k, v) in pairs {
        h.insert(k.to_vec(), v);
    }
    Scalar::new_hash(h)
}

fn encode(v: &Scalar, out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\t') {
        out.push(' ');
    }
    match v {
        Scalar::Undef => out.push('U'),
        Scalar::Int(i) => write!(out, "I{i}").unwrap(),
        Scalar::UInt(u) => write!(out, "I{u}").unwrap(),
        Scalar::Float(f) => write!(out, "N{:016x}", f.to_bits()).unwrap(),
        Scalar::Str(b) => {
            out.push('S');
            for byte in b {
                write!(out, "{byte:02x}").unwrap();
            }
        }
        Scalar::ArrayRef(items) => {
            out.push_str("A(");
            for item in items.borrow().iter() {
                encode(item, out);
            }
            out.push_str(" )");
        }
        Scalar::HashRef(h) => {
            out.push_str("H(");
            for (k, v) in h.borrow().iter() {
                encode(&Scalar::Str(k.clone()), out);
                encode(v, out);
            }
            out.push_str(" )");
        }
        Scalar::ScalarRef(r) => {
            out.push_str("R(");
            encode(&r.borrow(), out);
            out.push_str(" )");
        }
        Scalar::CodeRef(_) => panic!("code refs are not sent to Perl"),
    }
}

fn encode_outcome(r: &Result<Outcome, PerlError>) -> String {
    let mut out = String::new();
    match r {
        Ok(Outcome::One(v)) => encode(v, &mut out),
        Ok(Outcome::List(items)) => {
            out.push_str("L(");
            for item in items {
                encode(item, &mut out);
            }
            out.push_str(" )");
        }
        Err(PerlError::Die(msg)) => {
            out.push('D');
            for byte in msg.as_bytes() {
                write!(out, "{byte:02x}").unwrap();
            }
        }
        Err(PerlError::Unsupported(_)) => unreachable!("unsupported cases are not sent"),
    }
    // Perl's encoder writes "L( )" for an empty list; normalize "L(" + " )"
    out
}

fn one(v: Scalar) -> Result<Outcome, PerlError> {
    Ok(Outcome::One(v))
}

fn rust_eval(case: &Case) -> Result<Outcome, PerlError> {
    let a = &case.args;
    let arg = |i: usize| a.get(i).cloned().unwrap_or(Scalar::Undef);
    match case.op {
        "str" => one(Scalar::Str(a[0].to_bytes().into_owned())),
        "truth" => one(Scalar::Int(a[0].is_true() as i64)),
        "nv" => Ok(Outcome::One(perl::unpack_scalar(
            b"d",
            &perl::pack(b"d", a)?,
        )?)),
        "iv" => Ok(Outcome::One(perl::unpack_scalar(
            b"q",
            &perl::pack(b"q", a)?,
        )?)),
        "uv" => Ok(Outcome::One(perl::unpack_scalar(
            b"Q",
            &perl::pack(b"Q", a)?,
        )?)),
        "add" => one(a[0].add(&a[1])),
        "sub" => one(a[0].sub(&a[1])),
        "mul" => one(a[0].mul(&a[1])),
        "div" => a[0].div(&a[1]).map(Outcome::One),
        "mod" => a[0].modulo(&a[1]).map(Outcome::One),
        "pow" => one(a[0].pow(&a[1])),
        "neg" => one(a[0].neg()),
        "int" => one(perl::int(&a[0])),
        "abs" => one(perl::abs(&a[0])),
        "band" => one(a[0].bit_and(&a[1])),
        "bor" => one(a[0].bit_or(&a[1])),
        "bxor" => one(a[0].bit_xor(&a[1])),
        "bnot" => one(a[0].bit_not()),
        "shl" => one(a[0].shift_left(&a[1])),
        "shr" => one(a[0].shift_right(&a[1])),
        "num_eq" => one(Scalar::from_bool(a[0].num_eq(&a[1]))),
        "num_lt" => one(Scalar::from_bool(a[0].num_lt(&a[1]))),
        "num_gt" => one(Scalar::from_bool(a[0].num_gt(&a[1]))),
        "num_cmp" => one(match a[0].num_cmp(&a[1]) {
            Some(o) => Scalar::Int(o as i64),
            None => Scalar::Undef,
        }),
        "str_cmp" => one(Scalar::Int(a[0].str_cmp(&a[1]) as i64)),
        "str_eq" => one(Scalar::from_bool(a[0].str_eq(&a[1]))),
        "concat" => one(a[0].concat(&a[1])),
        "repeat" => one(a[0].repeat(&a[1])),
        "sprintf" => Ok(Outcome::One(Scalar::Str(perl::sprintf(
            &a[0].to_bytes(),
            &a[1..],
        )?))),
        "pack" => Ok(Outcome::One(Scalar::Str(perl::pack(
            &a[0].to_bytes(),
            &a[1..],
        )?))),
        "unpack" => Ok(Outcome::List(perl::unpack(
            &a[0].to_bytes(),
            &a[1].to_bytes(),
        )?)),
        "unpack_scalar" => Ok(Outcome::One(perl::unpack_scalar(
            &a[0].to_bytes(),
            &a[1].to_bytes(),
        )?)),
        "substr2" => one(perl::substr(&a[0], &a[1], None)),
        "substr3" => one(perl::substr(&a[0], &a[1], Some(&a[2]))),
        "length" => one(perl::length(&a[0])),
        "index2" => one(perl::index(&a[0], &a[1], None)),
        "index3" => one(perl::index(&a[0], &a[1], Some(&a[2]))),
        "join" => one(perl::join(&a[0], &a[1..])),
        "split_lit" => perl::split(
            &LiteralMatcher(a[0].to_bytes().into_owned()),
            &a[1],
            a[2].to_iv(),
        )
        .map(Outcome::List),
        "split_awk" => Ok(Outcome::List(perl::split_awk(&a[0], a[1].to_iv()))),
        "uc" => one(perl::uc(&a[0])),
        "lc" => one(perl::lc(&a[0])),
        "ucfirst" => one(perl::ucfirst(&a[0])),
        "ord" => one(perl::ord(&a[0])),
        "chr" => perl::chr(&a[0]).map(Outcome::One),
        "hex" => one(perl::hex(&a[0])),
        "exp" => one(perl::exp(&a[0])),
        "log" => perl::log(&a[0]).map(Outcome::One),
        "sqrt" => perl::sqrt(&a[0]).map(Outcome::One),
        "sin" => one(perl::sin(&a[0])),
        "cos" => one(perl::cos(&a[0])),
        "atan2" => one(perl::atan2(&a[0], &a[1])),
        "defined" => one(perl::defined(&a[0])),
        "reverse_list" => Ok(Outcome::List(perl::reverse_list(a))),
        "reverse_scalar" => one(perl::reverse_scalar(a)),
        "sort" => Ok(Outcome::List(perl::sort_str(a))),
        "escape_json" => one(Scalar::Str(escape_json(
            &a[0].to_bytes(),
            a[1].is_true(),
            binary_output(&a[2]),
        ))),
        "format_json" => {
            let mut out = Vec::new();
            let sep = arg(2);
            let sep_bytes = sep.to_bytes();
            format_json(
                &mut out,
                &a[0],
                b"",
                a[1].is_true(),
                sep.is_defined().then_some(&sep_bytes[..]),
                binary_output(&a[3]),
            )?;
            one(Scalar::Str(out))
        }
        "convert_binary" => {
            let r = convert_binary(&a[0], binary_output(&a[1]));
            Ok(Outcome::List(vec![r, a[0].clone()]))
        }
        "fix_utf8" => {
            let mut b = a[0].to_bytes().into_owned();
            let fixed = fix_utf8(&mut b, None);
            Ok(Outcome::List(vec![
                Scalar::Str(b),
                Scalar::Int(fixed as i64),
            ]))
        }
        op => panic!("unknown op {op}"),
    }
}

/// `BINARY_OUTPUTS[v]`, the order `binary_output` in scalar_diff.pl has too.
fn binary_output(v: &Scalar) -> BinaryOutput {
    BINARY_OUTPUTS[v.to_iv() as usize]
}

const BINARY_OUTPUTS: [BinaryOutput; 4] = [
    BinaryOutput::Placeholder,
    BinaryOutput::Raw,
    BinaryOutput::Encoded,
    BinaryOutput::Omitted,
];

/// Scalars that exercise numification, stringification and the integer /
/// double split.
fn values() -> Vec<Scalar> {
    let mut v = vec![
        Scalar::Undef,
        Scalar::Int(0),
        Scalar::Int(1),
        Scalar::Int(-1),
        Scalar::Int(2),
        Scalar::Int(3),
        Scalar::Int(7),
        Scalar::Int(-7),
        Scalar::Int(64),
        Scalar::Int(65),
        Scalar::Int(128),
        Scalar::Int(255),
        Scalar::Int(256),
        Scalar::Int(65535),
        Scalar::Int(70000),
        Scalar::Int(4294967295),
        Scalar::Int(1 << 53),
        Scalar::Int((1 << 53) + 1),
        Scalar::Int(i64::MAX),
        Scalar::Int(i64::MIN),
        Scalar::Int(i64::MIN + 1),
        Scalar::UInt(1 << 63),
        Scalar::UInt((1 << 63) + 1025),
        Scalar::UInt(u64::MAX),
        Scalar::Int(-1025),
        Scalar::Float(0.0),
        Scalar::Float(-0.0),
        Scalar::Float(0.5),
        Scalar::Float(1.5),
        Scalar::Float(2.5),
        Scalar::Float(-2.5),
        Scalar::Float(-1.5),
        Scalar::Float(2.9),
        Scalar::Float(-2.9),
        Scalar::Float(3.0),
        Scalar::Float(-3.0),
        Scalar::Float(0.1),
        Scalar::Float(1.0 / 3.0),
        Scalar::Float(0.125),
        Scalar::Float(1e-5),
        Scalar::Float(1e-300),
        Scalar::Float(123456789.123),
        Scalar::Float(1e15),
        Scalar::Float(1e16),
        Scalar::Float(9007199254740992.0),
        Scalar::Float(9007199254740994.0),
        Scalar::Float(1e19),
        Scalar::Float(1e20),
        Scalar::Float(-1e20),
        Scalar::Float(1.8446744073709552e19),
        Scalar::Float(9.223372036854776e18),
        Scalar::Float(-9.223372036854776e18),
        Scalar::Float(1e300),
        Scalar::Float(f64::INFINITY),
        Scalar::Float(f64::NEG_INFINITY),
        Scalar::Float(f64::NAN),
    ];
    for t in [
        "",
        "0",
        "0.0",
        "00",
        " 0",
        "1",
        "-1",
        "2",
        "12",
        " 12 ",
        "-12",
        "+5",
        "abc",
        "12abc",
        "1e3",
        "1.5e3",
        "1e-1",
        "12.0",
        "12.",
        ".5",
        "-.5e1",
        "0x1A",
        "0X10",
        "x1f",
        "1_f",
        "inf",
        "-Infinity",
        "info",
        "nan",
        "0 but true",
        "0 but true ",
        "1_000",
        "9223372036854775807",
        "9223372036854775808",
        "18446744073709551615",
        "18446744073709551616",
        "-9223372036854775808",
        "-9223372036854775809",
        "9007199254740993",
        "9007199254740993.0",
        "\n12",
        "12\n",
        "\x0b12",
        "1e-400",
        "1e400",
        "-abc",
        "_x",
        "-",
        "+",
        "+x",
        "-0",
        "-0.0",
        "1.00",
        "3.14159",
        "-2.5",
        "255",
        "65",
        "e5",
        "1e",
        "1e+",
        "- 5",
        "1.#INF",
        "123456789012345678",
        "0.1",
        "1e16",
        "1.5e16",
        "1e19",
        "-1e19",
        "9.2233720368547758e18",
        "-9.2233720368547758e18",
        "1.8446744073709551615e19",
        "1.2345678901234567e17",
    ] {
        v.push(s(t.as_bytes()));
    }
    v.push(s(b"\xff\x00a"));
    v.push(s(b"12\x00"));
    v.push(s(b"\xa012"));
    v.push(s(b"A\xc4b"));
    v
}

/// A count or width small enough to allocate.
fn small_count(v: &Scalar) -> bool {
    let f = v.to_nv();
    f.is_finite() && (-100.0..=300.0).contains(&f)
}

fn cases() -> Vec<Case> {
    let vals = values();
    let mut cases = Vec::new();
    let unary = [
        "str", "truth", "nv", "iv", "uv", "neg", "int", "abs", "bnot", "length", "defined", "ord",
        "uc", "lc", "ucfirst", "hex", "exp", "log", "sqrt", "sin", "cos", "chr",
    ];
    for op in unary {
        for v in &vals {
            cases.push(Case {
                op,
                args: vec![v.clone()],
            });
        }
    }
    let binary = [
        "add", "sub", "mul", "div", "mod", "pow", "band", "bor", "bxor", "shl", "shr", "num_eq",
        "num_lt", "num_gt", "num_cmp", "str_cmp", "str_eq", "concat", "repeat", "atan2",
    ];
    for op in binary {
        for a in &vals {
            for b in &vals {
                if op == "repeat" && !small_count(b) {
                    continue; // `"x" x 1e18` runs both sides out of memory
                }
                cases.push(Case {
                    op,
                    args: vec![a.clone(), b.clone()],
                });
            }
        }
    }
    sprintf_cases(&vals, &mut cases);
    pack_cases(&vals, &mut cases);
    string_cases(&vals, &mut cases);
    json_cases(&vals, &mut cases);
    cases
}

fn sprintf_cases(vals: &[Scalar], cases: &mut Vec<Case>) {
    let formats = [
        "%d",
        "%i",
        "%u",
        "%x",
        "%X",
        "%o",
        "%b",
        "%B",
        "%e",
        "%E",
        "%f",
        "%F",
        "%g",
        "%G",
        "%s",
        "%c",
        "%.3d",
        "%5d",
        "%-5d|",
        "%05d",
        "%+d",
        "% d",
        "%#x",
        "%#X",
        "%#o",
        "%#b",
        "%#B",
        "%.0f",
        "%.2f",
        "%.15g",
        "%.17g",
        "%.16g",
        "%10.4f",
        "%-10s|",
        "%.2s",
        "%5.1s|",
        "%05s",
        "%hd",
        "%hhd",
        "%hu",
        "%hhu",
        "%ld",
        "%lld",
        "%qd",
        "%Lf",
        "%hf",
        "%hhg",
        "%je",
        "%zf",
        "%tG",
        "%llf",
        "%qe",
        "%hs",
        "%lu",
        "%lx",
        "%.0d",
        "%.0x",
        "%#.0o",
        "%#.3g",
        "%#g",
        "%#.0e",
        "%#.0f",
        "%.0e",
        "%.0g",
        "%.1g",
        "%.2g",
        "%.10g",
        "%+.3e",
        "%+g",
        "% g",
        "%08.3f",
        "%-08.3f|",
        "%+08d",
        "%#010x",
        "%.4x",
        "0x%.4x",
        "%.3d.%.3d",
        "%D",
        "%U",
        "%O",
        "%y",
        "%5%",
        "%-5%|",
        "%%",
        "%",
        "%2$s",
        "%1$s %1$s",
        "%*d",
        "%-*d|",
        "%.*f",
        "%*.*f",
        "%v",
        "%.20f",
        "%.30e",
        "%40.30g",
        "%s %s",
        "[%s|%d]",
        "%z",
        "%*y|%s",
        "%.*y|%s",
        "%*hf|%s",
        "%#5o",
        "%+5s",
    ];
    for f in formats {
        for v in vals {
            if f.contains('*') && !small_count(v) {
                continue; // a huge `*` width allocates gigabytes on both sides
            }
            cases.push(Case {
                op: "sprintf",
                args: vec![
                    s(f.as_bytes()),
                    v.clone(),
                    Scalar::Int(3),
                    Scalar::Float(2.71875),
                ],
            });
        }
        cases.push(Case {
            op: "sprintf",
            args: vec![s(f.as_bytes())],
        });
    }
}

fn pack_cases(vals: &[Scalar], cases: &mut Vec<Case>) {
    let datas: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x00],
        vec![0x80],
        vec![0xff, 0xfe],
        vec![0x01, 0x02, 0x03],
        b"ab \0\n\t ".to_vec(),
        b"ab\0cd".to_vec(),
        b"abcd".to_vec(),
        (0u8..17).collect(),
        (0x70u8..0x90).collect(),
        vec![0, 0, 0, 0, 0, 0, 0xf0, 0x3f],
        vec![0x3f, 0xf0, 0, 0, 0, 0, 0, 0, 0x7f, 0xf0, 0, 0, 0, 0, 0, 0],
        b"MM\0\x2a\0\0\0\x08".to_vec(),
        b"II\x2a\0\x08\0\0\0".to_vec(),
        // uuencoded lines: with a checksum byte, cut, and with other bytes
        b"#86)C\n#9&5F\n \n#86)C".to_vec(),
        b"#86)CX\n#9&5F".to_vec(),
        b"M86)C".to_vec(),
        b"%86\x80)C9&5F-abc".to_vec(),
    ];
    let unpack_templates = [
        "C",
        "C*",
        "c*",
        "CC",
        "n",
        "n*",
        "n2",
        "n3",
        "N",
        "N*",
        "N2",
        "v",
        "v*",
        "v2",
        "V",
        "V*",
        "n!",
        "v!",
        "N!",
        "V!",
        "s",
        "S",
        "l",
        "L",
        "q",
        "Q",
        "j",
        "J",
        "s<",
        "s>",
        "S>",
        "l<",
        "L>",
        "q>",
        "Q<",
        "i",
        "I",
        "s!",
        "l!",
        "L!",
        "f",
        "d",
        "f>",
        "d<",
        "d>",
        "F",
        "a",
        "a*",
        "a2",
        "a5",
        "A*",
        "A2",
        "A5",
        "Z*",
        "Z2",
        "Z3",
        "Z5",
        "H",
        "H*",
        "H2",
        "H3",
        "H5",
        "h*",
        "h3",
        "b*",
        "b10",
        "B*",
        "B10",
        "x",
        "x2 n",
        "x*",
        "x5",
        "X",
        "a2 X2 a1",
        "(H2)*",
        "(H2)2",
        "(H2)0",
        "(xV)2",
        "Cn2C",
        "x8n2N",
        "x8V",
        "x67N2",
        "x2N2",
        "LL",
        "(H4)2 n",
        "n0",
        "a0",
        "H0",
        "C0",
        "w",
        "U",
        "u",
        "@2 n",
        "n/a",
        "N # comment\n n",
        "(n",
        "n[2]",
        "x1 (C)*",
    ];
    for t in unpack_templates {
        for d in &datas {
            for op in ["unpack", "unpack_scalar"] {
                cases.push(Case {
                    op,
                    args: vec![s(t.as_bytes()), s(d)],
                });
            }
        }
    }
    let pack_templates = [
        "n", "N", "v", "V", "n!", "N!", "v!", "V!", "C", "c", "s", "S", "l", "L", "q", "Q", "j",
        "J", "s<", "L>", "f", "d", "d>", "F", "a", "a5", "a1", "a*", "A5", "A*", "Z5", "Z2", "Z*",
        "Z1", "H*", "H3", "H5", "h*", "h3", "b*", "B*", "B8", "b3", "x3", "n x2 n", "C*", "n*",
        "(n)*", "N2", "v2", "(C)2", "Xn", "n X", "C0", "a0", "U", "w", "u",
    ];
    for t in pack_templates {
        for v in vals {
            cases.push(Case {
                op: "pack",
                args: vec![s(t.as_bytes()), v.clone(), Scalar::Int(258)],
            });
        }
        cases.push(Case {
            op: "pack",
            args: vec![s(t.as_bytes())],
        });
    }
    for hex in [
        "12aBzG", "1234", "12", "0", "", "deadBEEF", "1011", "xyz", "1",
    ] {
        for t in ["H*", "h*", "H3", "H5", "b*", "B*", "B8"] {
            cases.push(Case {
                op: "pack",
                args: vec![s(t.as_bytes()), s(hex.as_bytes())],
            });
        }
    }
}

fn string_cases(vals: &[Scalar], cases: &mut Vec<Case>) {
    let strings: Vec<Scalar> = [
        "",
        "a",
        "abc",
        "hello world",
        "a,b,,c,,",
        ",a",
        "a,b,c",
        "aXbXXc",
        "  a b\t\tc  ",
    ]
    .iter()
    .map(|x| s(x.as_bytes()))
    .chain([
        s(b"a\x0bb\xa0c\x85d\x0ce\rf"),
        s(b"\xff\x00\xfe"),
        Scalar::Int(-12345),
        Scalar::Float(1.5),
        Scalar::Undef,
    ])
    .collect();
    let positions: Vec<Scalar> = [-6i64, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 11, 12, 100]
        .iter()
        .map(|&i| Scalar::Int(i))
        .chain([
            Scalar::Undef,
            Scalar::Float(1.9),
            Scalar::Float(-1.5),
            s(b"2abc"),
            Scalar::UInt(u64::MAX),
            Scalar::UInt(1 << 63),
            s(b"18446744073709551615"),
            s(b"1e19"),
            Scalar::Float(1e20),
        ])
        .collect();
    for st in &strings {
        for p in &positions {
            cases.push(Case {
                op: "substr2",
                args: vec![st.clone(), p.clone()],
            });
            for l in &positions {
                cases.push(Case {
                    op: "substr3",
                    args: vec![st.clone(), p.clone(), l.clone()],
                });
            }
            for needle in ["", "l", "o", "a", "b", "xyz", ",", "ll"] {
                cases.push(Case {
                    op: "index3",
                    args: vec![st.clone(), s(needle.as_bytes()), p.clone()],
                });
            }
        }
        for needle in ["", "l", "o", "a", "b", "xyz", ",", "ll"] {
            cases.push(Case {
                op: "index2",
                args: vec![st.clone(), s(needle.as_bytes())],
            });
        }
        for limit in [-1i64, 0, 1, 2, 3, 4] {
            for pat in ["", ",", "X", "XX", " ", "\t", "ab", "b"] {
                cases.push(Case {
                    op: "split_lit",
                    args: vec![s(pat.as_bytes()), st.clone(), Scalar::Int(limit)],
                });
            }
            cases.push(Case {
                op: "split_awk",
                args: vec![st.clone(), Scalar::Int(limit)],
            });
        }
    }
    let lists: Vec<Vec<Scalar>> = vec![
        vec![],
        vec![
            s(b"b"),
            s(b"B"),
            s(b"a"),
            s(b"10"),
            s(b"9"),
            s(b""),
            Scalar::Int(-1),
            Scalar::Float(1.5),
            Scalar::Undef,
        ],
        vals.iter().take(30).cloned().collect(),
        vals.iter().skip(54).cloned().collect(),
    ];
    for list in &lists {
        for sep in [s(b", "), s(b""), Scalar::Undef, Scalar::Int(0)] {
            let mut args = vec![sep];
            args.extend(list.iter().cloned());
            cases.push(Case { op: "join", args });
        }
        for op in ["reverse_list", "reverse_scalar", "sort"] {
            cases.push(Case {
                op,
                args: list.clone(),
            });
        }
    }
}

fn json_cases(vals: &[Scalar], cases: &mut Vec<Case>) {
    let mut strings: Vec<Scalar> = vals.to_vec();
    for t in [
        &b"true"[..],
        b"TRUE",
        b"False\n",
        b"true\n\n",
        b"truex",
        b"1.00",
        b"01",
        b"-0",
        b"-01",
        b"1e5",
        b"1E+05",
        b"1e-1234",
        b"1e123",
        b"123456789012345",
        b"1234567890123456",
        b"0.1234567890123456",
        b"0.12345678901234567",
        b"1.",
        b".1",
        b"1\n",
        b"1\n\n",
        b"\n1",
        b"+1",
        b"--1",
        b"a\"b\\c\td\ne\rf\x00g\x01h\x1fi\x7fj",
        b"\xc3\xa9",
        b"\xc3",
        b"\xc3(",
        b"\xe0\x80\x80",
        b"\xe0\xa0\x80",
        b"\xed\xa0\x80",
        b"\xed\x9f\xbf",
        b"\xef\xbf\xbe",
        b"\xef\xbf\xbd",
        b"\xf4\x90\x80\x80",
        b"\xf4\x8f\xbf\xbf",
        b"\xf0\x8f\xbf\xbf",
        b"\xf8\x88\x80\x80\x80",
        b"\xc0\x80",
        b"\xc1\xbf",
        b"\xf0\x9f\x98\x80",
        b"\xf0\x9f\x98",
        b"\x80\x80abc\xff",
        b"Binary data 12 bytes",
        b"(Binary data 12 bytes, use -b option to extract)",
    ] {
        strings.push(s(t));
    }
    for v in &strings {
        if v.is_defined() {
            for quote in [0, 1] {
                // (Placeholder and Encoded: Raw doesn't go with -j)
                for binary in [0, 2] {
                    cases.push(Case {
                        op: "escape_json",
                        args: vec![v.clone(), Scalar::Int(quote), Scalar::Int(binary)],
                    });
                }
            }
        }
        cases.push(Case {
            op: "fix_utf8",
            args: vec![v.clone()],
        });
    }
    let ordered = hash(vec![
        (b"b", Scalar::Int(1)),
        (b"a", s(b"x\ty")),
        (b"c", arr(vec![Scalar::Float(1.5), s(b"1.00")])),
        (b"_ordered_keys_", arr(vec![s(b"c"), s(b"a"), s(b"b")])),
    ]);
    let structures = vec![
        arr(vec![]),
        arr(vec![
            Scalar::Int(1),
            s(b"two"),
            Scalar::Float(3.5),
            s(b"true"),
            s(b"1.00"),
        ]),
        arr(vec![arr(vec![Scalar::Int(1)]), hash(vec![(b"k", s(b"v"))])]),
        hash(vec![]),
        hash(vec![
            (b"Zed", Scalar::Int(1)),
            (b"alpha", s(b"x")),
            (b"Beta\"q", Scalar::Float(0.1)),
        ]),
        hash(vec![(
            b"nested",
            hash(vec![(b"deep", arr(vec![s(b"\xff"), Scalar::Int(-5)]))]),
        )]),
        ordered,
        Scalar::new_scalar_ref(s(b"abc")),
        arr(vec![Scalar::new_scalar_ref(s(b"abc")), Scalar::Int(2)]),
        s(b"plain"),
        Scalar::Int(42),
        Scalar::Float(1e20),
        Scalar::Float(0.1 + 0.2),
        arr(vec![s(b"a"), s(b"b,c")]),
    ];
    for v in &structures {
        for quote in [0, 1] {
            for sep in [Scalar::Undef, s(b", "), s(b";")] {
                for binary in [0, 2] {
                    let args = vec![
                        v.clone(),
                        Scalar::Int(quote),
                        sep.clone(),
                        Scalar::Int(binary),
                    ];
                    cases.push(Case {
                        op: "format_json",
                        args,
                    });
                }
            }
        }
    }
    // (built for each case: ConvertBinary changes them in place)
    let binaries = || {
        vec![
            Scalar::new_scalar_ref(s(b"abc")),
            Scalar::new_scalar_ref(s(b"")),
            Scalar::new_scalar_ref(s(b"Binary data 123 bytes")),
            Scalar::new_scalar_ref(s(b"Binary data 123 bytes\n")),
            Scalar::new_scalar_ref(s(b"Binary data 123 bytes\n\n")),
            Scalar::new_scalar_ref(s(b"Binary data x bytes")),
            Scalar::new_scalar_ref(s(b"\xff\x00")),
            Scalar::new_scalar_ref(s(b"a\x7f")),
            Scalar::new_scalar_ref(s(b"tab\tline\r\n")),
            Scalar::new_scalar_ref(s("caf\u{e9} \u{1f600}".as_bytes())),
            Scalar::new_scalar_ref(s(b"caf\xe9")),
            hash(vec![
                (b"a", Scalar::new_scalar_ref(s(b"xyz"))),
                (b"b", s(b"plain")),
            ]),
            arr(vec![
                Scalar::new_scalar_ref(s(b"xyz")),
                s(b"plain"),
                arr(vec![Scalar::new_scalar_ref(s(b"q"))]),
            ]),
            s(b"plain"),
            Scalar::Int(5),
        ]
    };
    for binary in 0..BINARY_OUTPUTS.len() as i64 {
        for b in binaries() {
            cases.push(Case {
                op: "convert_binary",
                args: vec![b, Scalar::Int(binary)],
            });
        }
    }
}

/// Whether a case may return `PerlError::Unsupported`, and whether it must.
/// Only Perl features that make character strings or that the port leaves
/// out qualify: a code outside 0..=255 for `chr` and `%c` (Perl makes a
/// wide character; an infinity or NaN dies instead), the `%v` flag, and the
/// pack letters `U w u @ /` and bracketed counts.
fn unsupported_expectation(case: &Case) -> (bool, bool) {
    let a = &case.args;
    let wide = |v: &Scalar| !(0..=255).contains(&v.to_iv());
    match case.op {
        "chr" => (wide(&a[0]), false),
        "sprintf" => {
            let fmt = a[0].to_bytes();
            let vector = fmt.windows(2).any(|w| w == b"%v");
            let c = fmt.windows(2).any(|w| w == b"%c") && a.get(1).is_some_and(wide);
            (vector || c, vector)
        }
        "pack" | "unpack" | "unpack_scalar" => {
            // (u is ported for unpack only)
            let letters: &[u8] = if case.op == "pack" {
                b"Uwu@/["
            } else {
                b"Uw@/["
            };
            let unported = a[0].to_bytes().iter().any(|b| letters.contains(b));
            (unported, unported)
        }
        _ => (false, false),
    }
}

/// Replace every NaN's bits with `NaN`. Which NaN an operation returns
/// (its sign and payload) depends on the C library and CPU, and Perl prints
/// every NaN as `NaN`.
fn normalize_nan(encoded: &str) -> String {
    encoded
        .split(' ')
        .map(|t| {
            match t
                .strip_prefix('N')
                .and_then(|h| u64::from_str_radix(h, 16).ok())
            {
                Some(bits) if f64::from_bits(bits).is_nan() && t.len() == 17 => "NaN".to_string(),
                _ => t.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn perl_and_rust_agree() {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let script = format!("{manifest}/tests/perl/scalar_diff.pl");
    let exiftool_dir = format!("{manifest}/../third-party/exiftool");
    assert!(
        std::path::Path::new(&format!("{exiftool_dir}/exiftool")).exists(),
        "vendored ExifTool missing at {exiftool_dir}"
    );

    let mut sent = Vec::new();
    let mut unsupported: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut input = String::new();
    for case in cases() {
        // (before the call: convert_binary changes its argument in place)
        let mut tokens = String::new();
        for a in &case.args {
            encode(a, &mut tokens);
        }
        let rust = rust_eval(&case);
        let (allowed, required) = unsupported_expectation(&case);
        let is_unsupported = matches!(rust, Err(PerlError::Unsupported(_)));
        assert!(
            allowed || !is_unsupported,
            "{} returned Unsupported for a supported case: {:?}",
            case.op,
            case.args
        );
        assert!(
            !required || is_unsupported,
            "{} must return Unsupported: {:?}",
            case.op,
            case.args
        );
        if let Err(PerlError::Unsupported(why)) = &rust {
            *unsupported
                .entry(format!("{}: {why}", case.op))
                .or_default() += 1;
            continue;
        }
        writeln!(input, "{}\t{}\t{}", sent.len(), case.op, tokens).unwrap();
        sent.push((case.op, tokens, encode_outcome(&rust)));
    }

    let mut child = Command::new("perl")
        .arg(&script)
        .arg(&exiftool_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run perl");
    let mut stdin = child.stdin.take().expect("stdin");
    let writer =
        std::thread::spawn(move || stdin.write_all(input.as_bytes()).expect("write requests"));
    let mut output = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut output)
        .expect("read responses");
    writer.join().expect("writer thread");
    assert!(child.wait().expect("perl exit").success(), "perl failed");

    let responses: Vec<&str> = output.lines().collect();
    assert_eq!(responses.len(), sent.len(), "one response per request");
    let mut failures = Vec::new();
    for (line, (op, args, rust)) in responses.iter().zip(&sent) {
        let (_, perl) = line.split_once('\t').expect("id\tresult");
        if normalize_nan(perl) != normalize_nan(rust) {
            failures.push(format!("{op} [{args}]\n    perl: {perl}\n    rust: {rust}"));
        }
    }
    eprintln!(
        "{} cases compared, {} differ; not sent (unsupported in Rust): {unsupported:#?}",
        sent.len(),
        failures.len()
    );
    let mut by_op: std::collections::BTreeMap<&str, Vec<&String>> =
        std::collections::BTreeMap::new();
    for f in &failures {
        by_op
            .entry(f.split(' ').next().unwrap_or(""))
            .or_default()
            .push(f);
    }
    let all = format!(
        "{}/perl_differential_failures.txt",
        env!("CARGO_TARGET_TMPDIR")
    );
    std::fs::write(&all, failures.join("\n")).expect("write failure list");
    let summary: Vec<String> = by_op
        .iter()
        .map(|(op, v)| format!("{op}: {}", v.len()))
        .collect();
    let samples: Vec<&str> = by_op
        .values()
        .flat_map(|v| v.iter().take(4))
        .map(|f| f.as_str())
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases differ from Perl ({}); all are in {all}. Examples:\n{}",
        failures.len(),
        sent.len(),
        summary.join(", "),
        samples.join("\n")
    );
}
