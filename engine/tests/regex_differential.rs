//! Every regex of the milestone-1 tables and ported subs
//! (`tests/data/regex_patterns.tsv`) run through `exif_oxide_engine::regex`
//! and through Perl (`tests/perl/regex_diff.pl`, the `perl` on PATH that runs
//! ExifTool) on the same subjects: edge cases plus the subjects generated
//! from each pattern (`tests/data/regex_inputs.tsv`). Matches, `//g`
//! iterations, capture groups (including ones that did not take part),
//! `s///` results and `split` fields must be identical.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

use exif_oxide_engine::perl::{self, Match, PerlError, Scalar};
use exif_oxide_engine::regex;

struct Pattern {
    id: String,
    op: String,
    flags: String,
    pattern: Vec<u8>,
    replacement: Option<Vec<u8>>,
    replkind: String,
    limit: String,
    awk: bool,
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn data(name: &str) -> String {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn rows(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect())
}

fn patterns() -> Vec<Pattern> {
    rows(&data("regex_patterns.tsv"))
        .map(|f| Pattern {
            id: f[0].into(),
            op: f[1].into(),
            flags: f[2].into(),
            pattern: unhex(f[3]),
            replacement: (f[4] != "-").then(|| unhex(f[4])),
            replkind: f[5].into(),
            limit: f[6].into(),
            awk: f[7] == "1",
        })
        .collect()
}

/// Edge cases tried on every pattern.
const EDGES: &[&[u8]] = &[
    b"",
    b"\n",
    b"\n\n",
    b" ",
    b"  ",
    b"a",
    b"A",
    b"a\n",
    b"abc\0def",
    b"\0",
    b"\0\0\0\0",
    b"\x80",
    b"\xff",
    b"\xc3\xa9",
    b"\xc3\x28",
    b"\xe2\x82",
    b"\xa0",
    b"\x85",
    b"\t\x0b\x0c\r",
    b"Canon EOS 5D Mark III\n",
    b"canon eos",
    b"CANON",
    b"Canon",
    b"  leading",
    b"trailing  ",
    b"1/250",
    b"0.5",
    b"-1",
    b"+12",
    b"inf",
    b"Unknown (255)",
    b"12:34:56",
    b"2024:01:02 03:04:05",
    b"2024:01:02 03:04:05+01:00",
    b"2024:01:02 03:04:05.123",
    b"n/a",
    b"line1\nline2",
    b"line1\nline2\n",
    b"a\r\n",
    b"\xff\xd8\xff\xe1",
    b"II*\0",
    b"MM\0*",
    b"x\xe9y",
    b"\xc0\xaf",
    b"Copyright\n(c)\n",
    b"EF-S18-55mm f/3.5-5.6 IS",
];

fn describe(m: &Match) -> String {
    let mut r = format!("{},{}", m.start, m.end);
    for g in &m.groups {
        match g {
            Some((a, b)) => write!(r, ";{a},{b}").unwrap(),
            None => r.push_str(";u"),
        }
    }
    r
}

/// A Perl `s///` replacement that is a template: `$N`, `${N}`, `$&` and
/// the backslash escapes (`\n \t \r`, octal, `\xHH`) the measured patterns
/// use.
fn expand(repl: &[u8], subject: &[u8], m: &Match) -> Vec<u8> {
    let group = |n: usize| -> &[u8] {
        let span = if n == 0 {
            Some((m.start, m.end))
        } else {
            m.groups.get(n - 1).copied().flatten()
        };
        span.map_or(b"", |(a, b)| &subject[a..b])
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < repl.len() {
        let b = repl[i];
        if b == b'\\' && i + 1 < repl.len() {
            let n = repl[i + 1];
            i += 2;
            match n {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'0'..=b'7' => {
                    // up to three octal digits
                    let mut v = u32::from(n - b'0');
                    let mut k = 0;
                    while k < 2 && i < repl.len() && (b'0'..=b'7').contains(&repl[i]) {
                        v = v * 8 + u32::from(repl[i] - b'0');
                        i += 1;
                        k += 1;
                    }
                    out.push(v as u8);
                }
                b'x' => {
                    // up to two hex digits
                    let mut v = 0u32;
                    let mut k = 0;
                    while k < 2 && i < repl.len() && repl[i].is_ascii_hexdigit() {
                        v = v * 16 + (repl[i] as char).to_digit(16).unwrap();
                        i += 1;
                        k += 1;
                    }
                    out.push(v as u8);
                }
                other => out.push(other),
            }
            continue;
        }
        if b == b'$' && i + 1 < repl.len() {
            let rest = &repl[i + 1..];
            if rest[0] == b'&' {
                out.extend_from_slice(group(0));
                i += 2;
                continue;
            }
            if rest[0].is_ascii_digit() {
                let j = rest
                    .iter()
                    .position(|c| !c.is_ascii_digit())
                    .unwrap_or(rest.len());
                let n: usize = std::str::from_utf8(&rest[..j]).unwrap().parse().unwrap();
                out.extend_from_slice(group(n));
                i += 1 + j;
                continue;
            }
            if rest[0] == b'{' {
                let end = rest.iter().position(|&c| c == b'}').expect("${N}");
                let n: usize = std::str::from_utf8(&rest[1..end]).unwrap().parse().unwrap();
                out.extend_from_slice(group(n));
                i += 2 + end;
                continue;
            }
        }
        out.push(b);
        i += 1;
    }
    out
}

fn rust_result(p: &Pattern, subject: &[u8]) -> Result<String, PerlError> {
    let flags: String = p.flags.chars().filter(|c| "imsx".contains(*c)).collect();
    let global = p.flags.contains('g');
    let limit: i64 = p.limit.parse().unwrap_or(0);
    if p.op == "split" {
        let s = Scalar::from(subject);
        let fields = if p.awk {
            perl::split_awk(&s, limit)
        } else {
            regex::split(&p.pattern, &flags, &s, limit)?
        };
        let mut out = String::from("S");
        for f in fields {
            match f {
                Scalar::Undef => out.push_str(",u"),
                f => write!(out, ",{}", hex(&f.to_bytes())).unwrap(),
            }
        }
        return Ok(out);
    }
    let matches: Vec<Match> = if global {
        let mut all = regex::find_all(&p.pattern, &flags, subject)?;
        all.truncate(1000);
        all
    } else {
        regex::find_at(&p.pattern, &flags, subject, 0)?
            .into_iter()
            .collect()
    };
    let mut out = if matches.is_empty() {
        "N".to_string()
    } else {
        matches.iter().map(describe).collect::<Vec<_>>().join("|")
    };
    if p.op == "subst" && (p.replkind == "template" || p.replkind == "literal") {
        let repl = p.replacement.as_deref().expect("replacement");
        let literal = p.replkind == "literal";
        let replace = |s: &[u8], m: &Match| -> Result<Vec<u8>, PerlError> {
            Ok(if literal {
                repl.to_vec()
            } else {
                expand(repl, s, m)
            })
        };
        let result = if global {
            regex::replace_all(&p.pattern, &flags, subject, replace)?.0
        } else {
            match matches.first() {
                Some(m) => [
                    &subject[..m.start],
                    &replace(subject, m)?,
                    &subject[m.end..],
                ]
                .concat(),
                None => subject.to_vec(),
            }
        };
        write!(out, "=>{}", hex(&result)).unwrap();
    }
    Ok(out)
}

#[test]
fn regexes_match_perl() {
    let patterns = patterns();
    assert_eq!(patterns.len(), 518, "regex_patterns.tsv");
    let mut generated: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for f in rows(&data("regex_inputs.tsv")) {
        generated.entry(f[0].into()).or_default().push(unhex(f[1]));
    }

    let mut input = String::new();
    let mut cases = Vec::new();
    for p in &patterns {
        let subjects = EDGES
            .iter()
            .map(|s| s.to_vec())
            .chain(generated.get(&p.id).into_iter().flatten().cloned());
        for subject in subjects {
            writeln!(
                input,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                p.op,
                p.flags,
                hex(&p.pattern),
                p.replacement.as_deref().map_or("-".into(), hex),
                p.replkind,
                p.limit,
                u8::from(p.awk),
                hex(&subject)
            )
            .unwrap();
            let rust = rust_result(p, &subject).unwrap_or_else(|e| format!("rust error: {e}"));
            cases.push((p, subject, rust));
        }
    }

    let script = format!("{}/tests/perl/regex_diff.pl", env!("CARGO_MANIFEST_DIR"));
    let mut child = Command::new("perl")
        .arg(&script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run perl");
    let mut stdin = child.stdin.take().expect("stdin");
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()).expect("write"));
    let mut output = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut output)
        .expect("read");
    writer.join().expect("writer");
    assert!(child.wait().expect("perl exit").success(), "perl failed");

    let perl: Vec<&str> = output.lines().collect();
    assert_eq!(perl.len(), cases.len(), "one response per request");
    let failures: Vec<String> = cases
        .iter()
        .zip(&perl)
        .filter(|((_, _, rust), perl)| rust != *perl)
        .map(|((p, subject, rust), perl)| {
            format!(
                "{} {} /{}/{} on {:?}\n    perl: {perl}\n    rust: {rust}",
                p.id,
                p.op,
                String::from_utf8_lossy(&p.pattern),
                p.flags,
                String::from_utf8_lossy(subject)
            )
        })
        .collect();
    eprintln!(
        "{} evaluations of {} patterns, {} differ",
        cases.len(),
        patterns.len(),
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {} evaluations differ from Perl:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
