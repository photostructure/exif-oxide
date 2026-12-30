//! Perl regular-expression matching for the ported subs: the one seam.
//!
//! Patterns run on PCRE2 (question 56-13 A), the bundled 10.46 built by
//! `pcre2-sys` (`PCRE2_SYS_STATIC=1` in `.cargo/config.toml`), with UTF off
//! so patterns and subjects are bytes as Perl's byte strings are. PCRE2
//! takes Perl's syntax as is: `$` matches at the end or before a final
//! newline, `\d \w \s` and `/i` are ASCII-only, and lookaround, `\G`, octal
//! and `\x` escapes behave as in Perl. Only the compile flags are mapped
//! (`i m s x`). What Perl does around the regex engine is ported here: the
//! `//g` rule that a match may not be empty where the previous empty match
//! was (PCRE2's `NOTEMPTY_ATSTART`), `s///g`, and `split`.
//!
//! `tests/regex_differential.rs` runs the 518 regex literals of the
//! milestone-1 tables and subs through these functions and through Perl and
//! requires identical results.
//!
//! A pattern PCRE2 rejects, or a match that hits a PCRE2 resource limit,
//! returns [`PerlError::Unsupported`]: Perl's message for a bad pattern
//! can't be reproduced, so the request goes to real ExifTool.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use pcre2::bytes::{Regex, RegexBuilder};

use crate::perl::{self, Match, Matcher, PerlError, Scalar};

/// A pattern compiled twice over: as written, and with
/// `(*NOTEMPTY_ATSTART)` for the search that follows an empty match.
struct Compiled {
    regex: Regex,
    not_empty_at_start: OnceCell<Regex>,
    pattern: String,
    flags: String,
}

/// Compiled patterns by (pattern, flags).
type Cache = HashMap<(Vec<u8>, String), Rc<Compiled>>;

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(HashMap::new());
}

fn unsupported(what: impl std::fmt::Display) -> PerlError {
    PerlError::Unsupported(what.to_string())
}

/// PCRE2 takes the pattern as `&str`: bytes that aren't ASCII, and NUL,
/// become `\x{HH}`. After an unescaped backslash the byte is already
/// escaped, so only `x{HH}` follows it.
fn pcre2_source(pattern: &[u8]) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut escaped = false;
    for &b in pattern {
        if b >= 0x80 || b == 0 {
            out.push_str(&format!("{}x{{{b:02X}}}", if escaped { "" } else { "\\" }));
            escaped = false;
        } else {
            out.push(b as char);
            escaped = b == b'\\' && !escaped;
        }
    }
    out
}

/// `PCRE2_ERROR_JIT_STACKLIMIT` (pcre2.h)
const JIT_STACK_LIMIT_ERROR: i32 = -46;

/// The JIT stack for a match that overflows PCRE2's default 32 KB. A
/// pattern like `(..)*?` saves 24 bytes for each repetition, so this holds
/// about 2.8 million of them. Only the part a match uses is touched.
const LARGE_JIT_STACK: usize = 64 << 20;

fn build(source: &str, flags: &str, jit_stack: Option<usize>) -> Result<Regex, PerlError> {
    RegexBuilder::new()
        .utf(false)
        .caseless(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .dotall(flags.contains('s'))
        .extended(flags.contains('x'))
        .jit_if_available(true)
        .max_jit_stack_size(jit_stack)
        .build(source)
        .map_err(|e| unsupported(format!("regex /{source}/{flags}: {e}")))
}

fn compile(pattern: &[u8], flags: &str) -> Result<Rc<Compiled>, PerlError> {
    if let Some(bad) = flags.chars().find(|c| !"imsx".contains(*c)) {
        return Err(unsupported(format!("regex compile flag {bad}")));
    }
    let key = (pattern.to_vec(), flags.to_string());
    if let Some(c) = CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Ok(c);
    }
    let source = pcre2_source(pattern);
    let compiled = Rc::new(Compiled {
        regex: build(&source, flags, None)?,
        not_empty_at_start: OnceCell::new(),
        pattern: source,
        flags: flags.to_string(),
    });
    CACHE.with(|cache| cache.borrow_mut().insert(key, compiled.clone()));
    Ok(compiled)
}

fn first_match(regex: &Regex, subject: &[u8], pos: usize) -> Result<Option<Match>, pcre2::Error> {
    let mut locations = regex.capture_locations();
    let found = regex.captures_read_at(&mut locations, subject, pos)?;
    Ok(found.map(|m| Match {
        start: m.start(),
        end: m.end(),
        groups: (1..locations.len()).map(|i| locations.get(i)).collect(),
    }))
}

impl Compiled {
    /// The leftmost match at or after `pos`; with `not_empty_at_start`, an
    /// empty match at `pos` itself doesn't count (other alternatives at
    /// `pos` are still tried, as in Perl).
    fn search(
        &self,
        subject: &[u8],
        pos: usize,
        not_empty_at_start: bool,
    ) -> Result<Option<Match>, PerlError> {
        if pos > subject.len() {
            return Ok(None);
        }
        let not_empty_source = || format!("(*NOTEMPTY_ATSTART){}", self.pattern);
        let regex = if not_empty_at_start {
            match self.not_empty_at_start.get() {
                Some(r) => r,
                None => {
                    let r = build(&not_empty_source(), &self.flags, None)?;
                    self.not_empty_at_start.get_or_init(|| r)
                }
            }
        } else {
            &self.regex
        };
        let mut found = first_match(regex, subject, pos);
        if matches!(&found, Err(e) if e.code() == JIT_STACK_LIMIT_ERROR) {
            // The larger stack is not the default because each search makes
            // new match data, and a JIT stack with it: allocating one took
            // 100 times as long as matching a short subject.
            let source = if not_empty_at_start {
                &not_empty_source()
            } else {
                &self.pattern
            };
            let regex = build(source, &self.flags, Some(LARGE_JIT_STACK))?;
            found = first_match(&regex, subject, pos);
        }
        found.map_err(|e| unsupported(format!("regex /{}/{}: {e}", self.pattern, self.flags)))
    }

    /// Perl's `while ($subject =~ /PATTERN/g)` from position 0.
    fn find_all(&self, subject: &[u8]) -> Result<Vec<Match>, PerlError> {
        let mut out = Vec::new();
        let mut pos = 0;
        let mut previous_empty = false;
        while let Some(m) = self.search(subject, pos, previous_empty)? {
            previous_empty = m.start == m.end;
            pos = m.end;
            out.push(m);
        }
        Ok(out)
    }
}

/// `pos($subject) = $pos; $subject =~ m/PATTERN/FLAGS g`: the leftmost
/// match that starts at or after `pos`, as Perl's `//g` finds it from
/// `pos()`, with byte offsets of the whole match and of each capture group
/// (`None` for a group that did not take part). `\G` anchors at `pos`.
///
/// `pattern` is the pattern Perl compiles: the text between the delimiters
/// after Perl has interpolated any variables into it. `flags` holds only
/// compile flags (`i`, `m`, `s`, `x`); the caller does what `g` and `c` do
/// to `pos()`.
pub fn find_at(
    pattern: &[u8],
    flags: &str,
    subject: &[u8],
    pos: usize,
) -> Result<Option<Match>, PerlError> {
    compile(pattern, flags)?.search(subject, pos, false)
}

/// Every match of `while ($subject =~ /PATTERN/FLAGS g)` (or `//g` in
/// list context), from position 0: after an empty match, the next one may
/// not be empty at the same position.
pub fn find_all(pattern: &[u8], flags: &str, subject: &[u8]) -> Result<Vec<Match>, PerlError> {
    compile(pattern, flags)?.find_all(subject)
}

/// `$subject =~ m/PATTERN/FLAGS` as a truth value: [`find_at`] from the
/// start.
pub fn is_match_at(pattern: &[u8], flags: &str, subject: &[u8]) -> Result<bool, PerlError> {
    Ok(find_at(pattern, flags, subject, 0)?.is_some())
}

/// `$subject =~ s/PATTERN/REPLACEMENT/FLAGS g`, with `replace` computing
/// each replacement (as `/e` does) from the subject and the match. Returns
/// the new string and the number of substitutions. The matches are
/// [`find_all`]'s, so empty matches follow Perl's rule
/// (`s/x*/-/g` on `"axxb"` gives `"-a--b-"`).
pub fn replace_all(
    pattern: &[u8],
    flags: &str,
    subject: &[u8],
    mut replace: impl FnMut(&[u8], &Match) -> Result<Vec<u8>, PerlError>,
) -> Result<(Vec<u8>, usize), PerlError> {
    let matches = find_all(pattern, flags, subject)?;
    let mut out = Vec::with_capacity(subject.len());
    let mut last = 0;
    for m in &matches {
        out.extend_from_slice(&subject[last..m.start]);
        out.extend_from_slice(&replace(subject, m)?);
        last = m.end;
    }
    out.extend_from_slice(&subject[last..]);
    Ok((out, matches.len()))
}

/// `split /PATTERN/FLAGS, $subject, $limit` ([`perl::split`] with this
/// pattern). `split /^/` means `split /^/m`, as perlfunc says. `split ' '`
/// is [`perl::split_awk`], not this.
pub fn split(
    pattern: &[u8],
    flags: &str,
    subject: &Scalar,
    limit: i64,
) -> Result<Vec<Scalar>, PerlError> {
    let flags = if pattern == b"^" && !flags.contains('m') {
        format!("{flags}m")
    } else {
        flags.to_string()
    };
    perl::split(&*compile(pattern, &flags)?, subject, limit)
}

impl Matcher for Compiled {
    fn find_at(
        &self,
        haystack: &[u8],
        pos: usize,
        min_end: usize,
    ) -> Result<Option<Match>, PerlError> {
        // split asks for a match ending past `pos` (Perl's minend of 1),
        // which is NOTEMPTY_ATSTART at `pos`
        assert!(min_end <= pos + 1, "min_end beyond pos + 1 is not used");
        self.search(haystack, pos, min_end > pos)
    }
}

/// The bytes of capture group `n` (1-based) of a match, or `None` when the
/// group did not take part (`$n` undef).
pub fn group<'a>(subject: &'a [u8], m: &Match, n: usize) -> Option<&'a [u8]> {
    m.groups[n - 1].map(|(s, e)| &subject[s..e])
}

/// Perl's `quotemeta` on a byte string, as `\Q...\E` applies it when a
/// variable is interpolated into a pattern: a backslash before every byte
/// that is not an ASCII letter, digit or underscore (bytes 0x80-0xff
/// included, as for any string without the UTF-8 flag).
pub fn quotemeta(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for &b in s {
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

// ---------------------------------------------------------------------------
// Fixed patterns by their Perl spelling

/// Split a Perl match spelling (`/PATTERN/FLAGS` or `m<delim>PATTERN<delim>FLAGS`,
/// with `()`, `{}`, `[]` or `<>` as a bracketing pair) into the pattern and
/// its flags. Escaped delimiters stay escaped, which PCRE2 reads as the
/// literal character, as Perl's regex compiler does.
fn parse_spelling(spelling: &str) -> (&[u8], &str) {
    let s = spelling.strip_prefix('m').unwrap_or(spelling).as_bytes();
    let open = s[0];
    let close = match open {
        b'(' => b')',
        b'{' => b'}',
        b'[' => b']',
        b'<' => b'>',
        other => other,
    };
    let mut depth = 0usize;
    let mut i = 1;
    while i < s.len() {
        match s[i] {
            b'\\' => i += 1,
            c if c == close && depth == 0 => {
                let flags = std::str::from_utf8(&s[i + 1..]).expect("ASCII flags");
                return (&s[1..i], flags);
            }
            c if c == close => depth -= 1,
            c if c == open && open != close => depth += 1,
            _ => {}
        }
        i += 1;
    }
    panic!("unterminated regex spelling {spelling}")
}

/// `$subject =~ PATTERN` for a pattern given in its Perl source spelling
/// (delimiters and flags included, as in `"/^Canon/"`), so a ported sub
/// reads like its Perl: the first match, with byte offsets of the whole
/// match and each capture group.
pub fn find(spelling: &str, subject: &[u8]) -> Result<Option<Match>, PerlError> {
    let (pattern, flags) = parse_spelling(spelling);
    find_at(pattern, flags, subject, 0)
}

/// `$subject =~ PATTERN` as a truth value, for a spelled pattern.
pub fn is_match(spelling: &str, subject: &[u8]) -> Result<bool, PerlError> {
    Ok(find(spelling, subject)?.is_some())
}

/// ExtractInfo's `$buff =~ /^$magicNumber{$type}/s` for a `%magicNumber`
/// pattern (Perl source text from the table).
pub fn magic_number_matches(magic: &[u8], buff: &[u8]) -> Result<bool, PerlError> {
    is_match_at(&[b"^", magic].concat(), "s", buff)
}

/// IdentifyTrailer's tests on the last 64 bytes of a file, in order.
pub fn trailer_type(buff: &[u8]) -> Result<Option<&'static str>, PerlError> {
    const TESTS: &[(&str, &str)] = &[
        ("/AXS(!|\\*).{8}$/s", "AFCP"),
        ("/\\xa1\\xb2\\xc3\\xd4$/", "FotoStation"),
        ("/cbipcbbl$/", "PhotoMechanic"),
        ("/^CANON OPTIONAL DATA\\0/", "CanonVRD"),
        (
            "/~\\0\\x04\\0zmie~\\0\\0\\x06.{4}[\\x10\\x18]\\x04$/s",
            "MIE",
        ),
        (
            "/~\\0\\x04\\0zmie~\\0\\0\\x0a.{8}[\\x10\\x18]\\x08$/s",
            "MIE",
        ),
        ("/\\0\\0(QDIOBS|SEFT)$/", "Samsung"),
        ("/8db42d694ccc418790edff439fe026bf$/s", "Insta360"),
        ("m(\\0{6}/NIKON APP$)", "NikonApp"),
        ("/\\xff{4}\\x1b\\*9HWfu\\x84\\x93\\xa2\\xb1$/", "Vivo"),
        ("/jxrs...\\0$/s", "OnePlus"),
    ];
    for (pattern, name) in TESTS {
        if is_match(pattern, buff)? {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    // perl -e 'my $s="a&amp;b"; pos($s)=1; $s =~ /&(#?\w+);/g; print "@- @+"'
    // prints "1 2 5 6": the whole match at 1..6, group 1 at 2..5.
    #[test]
    fn find_at_reports_whole_match_and_groups() {
        let m = find_at(br"&(#?\w+);", "", b"a&amp;b", 1).unwrap().unwrap();
        assert_eq!((m.start, m.end), (1, 6));
        assert_eq!(m.groups, vec![Some((2, 5))]);
    }

    // perl -e '$_="ab"; pos=1; print /\Ga/g ? "y" : "n"'  prints "n"
    #[test]
    fn g_anchor_is_pos() {
        assert!(find_at(br"\Ga", "", b"ab", 1).unwrap().is_none());
        assert!(find_at(br"\Gb", "", b"ab", 1).unwrap().is_some());
    }

    // perl -e '"x" =~ /(a)|(x)/; print defined $-[1] ? "d" : "u", " $#+"'
    // prints "u 2": group 1 undef, two groups.
    #[test]
    fn unmatched_groups_are_none() {
        let m = find_at(b"(a)|(x)", "", b"x", 0).unwrap().unwrap();
        assert_eq!(m.groups, vec![None, Some((0, 1))]);
    }

    // ProcessBinaryData's var_ustring pattern on more text than PCRE2's
    // default JIT stack holds (1,364 characters).
    // perl -e '$_=("\0a" x 1000000)."\0\0"; pos=0; $_ =~ /\G(..)*?\0\0/sg; print "@- @+"'
    // prints "0 1999998 2000002 2000000"; without the "\0\0", there is no match.
    #[test]
    fn long_subjects_get_a_larger_jit_stack() {
        let pattern = br"\G(..)*?\0\0";
        let mut subject = b"\0a".repeat(1_000_000);
        assert!(find_at(pattern, "s", &subject, 0).unwrap().is_none());
        subject.extend(b"\0\0");
        let m = find_at(pattern, "s", &subject, 0).unwrap().unwrap();
        assert_eq!((m.start, m.end), (0, 2_000_002));
        assert_eq!(m.groups, vec![Some((1_999_998, 2_000_000))]);
        // the larger stack has a limit too
        assert!(matches!(
            find_at(pattern, "s", &b"\0a".repeat(3_000_000), 0),
            Err(PerlError::Unsupported(_))
        ));
    }

    #[test]
    fn bad_pattern_is_unsupported() {
        assert!(matches!(
            find_at(b"(", "", b"x", 0),
            Err(PerlError::Unsupported(_))
        ));
    }

    // perl -e '$_="a1b22c"; s/(\d+)/<$1>/g; print'  prints "a<1>b<22>c"
    #[test]
    fn replace_all_replaces_each_match() {
        let (out, n) = replace_all(br"(\d+)", "", b"a1b22c", |s, m| {
            Ok([b"<", group(s, m, 1).unwrap(), b">"].concat())
        })
        .unwrap();
        assert_eq!(out, b"a<1>b<22>c");
        assert_eq!(n, 2);
    }

    // perl -e '$_="axxb"; s/x*/-/g; print'  prints "-a--b-"
    #[test]
    fn replace_all_follows_perls_empty_match_rule() {
        let (out, n) = replace_all(b"x*", "", b"axxb", |_, _| Ok(b"-".to_vec())).unwrap();
        assert_eq!(out, b"-a--b-");
        assert_eq!(n, 4);
    }

    // perl -e 'print "a\xe9b" =~ /\xe9/ ? "y":"n", "\xe9" =~ /^\xe9$/ ? "y":"n",
    //   "xa\0b" =~ /a\0b/ ? "y":"n", "\xc9" =~ /\xe9/i ? "y":"n"'  prints "yyyn":
    // raw bytes above 0x7f and NULs match themselves, and /i folds only ASCII.
    #[test]
    fn raw_high_bytes_and_nuls_in_patterns() {
        assert!(is_match_at(b"\xe9", "", b"a\xe9b").unwrap());
        assert!(is_match_at(b"^\\\xe9$", "", b"\xe9").unwrap());
        assert!(is_match_at(b"a\0b", "", b"xa\0b").unwrap());
        assert!(!is_match_at(b"\xe9", "i", b"\xc9").unwrap());
    }

    // perl -e 'print join "|", split /^/, "a\nb\nc"'  prints "a\n|b\n|c"
    #[test]
    fn split_caret_means_multiline() {
        let fields = split(b"^", "", &Scalar::from("a\nb\nc"), 0).unwrap();
        let fields: Vec<_> = fields.iter().map(|f| f.to_bytes().into_owned()).collect();
        assert_eq!(fields, [&b"a\n"[..], b"b\n", b"c"]);
    }

    #[test]
    fn spellings_parse_like_perl() {
        assert_eq!(parse_spelling("/^Canon/"), (&b"^Canon"[..], ""));
        assert_eq!(
            parse_spelling("/^(.{0,4})Exif\\0./is"),
            (&b"^(.{0,4})Exif\\0."[..], "is")
        );
        assert_eq!(
            parse_spelling("m(\\0{6}/NIKON APP$)"),
            (&b"\\0{6}/NIKON APP$"[..], "")
        );
        assert_eq!(parse_spelling("m{a(b)c}x"), (&b"a(b)c"[..], "x"));
    }

    /// `find_at` against Perl's own match (`crate::perl_oracle`) on the
    /// spelled patterns the ported subs use and on subjects that hit and
    /// miss each one.
    #[test]
    fn spelled_patterns_match_perl() {
        let spellings = [
            "/^\\xff{4}.\\0\\0/s",
            "/^\\w+ ([A-Z]{3}) Compressed$/",
            "/\\bD60\\b/",
            "/^Canon/",
            "/\\b(20D|350D|REBEL XT|Kiss Digital N)\\b/",
            "/\\b(FV\\b|OPTURA)/",
            "/(PowerShot|IXUS|IXY)/",
            "/^(Binary data|\\xff\\xd8\\xff)/",
            "/^(II|MM).{4}HEAPJPGM/s",
            "/^(.{0,4})Exif\\0./is",
            "/AXS(!|\\*).{8}$/s",
            "/\\xa1\\xb2\\xc3\\xd4$/",
            "/cbipcbbl$/",
            "/^CANON OPTIONAL DATA\\0/",
            "/~\\0\\x04\\0zmie~\\0\\0\\x06.{4}[\\x10\\x18]\\x04$/s",
            "/~\\0\\x04\\0zmie~\\0\\0\\x0a.{8}[\\x10\\x18]\\x08$/s",
            "/\\0\\0(QDIOBS|SEFT)$/",
            "/8db42d694ccc418790edff439fe026bf$/s",
            "m(\\0{6}/NIKON APP$)",
            "/\\xff{4}\\x1b\\*9HWfu\\x84\\x93\\xa2\\xb1$/",
            "/jxrs...\\0$/s",
        ];
        let subjects: Vec<&[u8]> = vec![
            b"",
            b"\n",
            b"\xff\xd8\xff\xe1",
            b"Exif\0\0II",
            b"xxxxExif\0\0",
            b"xxxxxExif\0\0",
            b"EXIF\0Z",
            b"exif\0\n",
            b"II\0\0\0\0HEAPJPGM",
            b"AXS!12345678",
            b"AXS*12345678\n",
            b"x\xa1\xb2\xc3\xd4\n",
            b"abccbipcbbl",
            b"CANON OPTIONAL DATA\0x",
            b"~\0\x04\0zmie~\0\0\x06abcd\x10\x04",
            b"~\0\x04\0zmie~\0\0\x0aabcdefgh\x18\x08\n",
            b"\0\0QDIOBS",
            b"\0\0SEFT\n",
            b"88db42d694ccc418790edff439fe026bf",
            b"\0\0\0\0\0\0/NIKON APP",
            b"\xff\xff\xff\xff\x1b*9HWfu\x84\x93\xa2\xb1",
            b"jxrsabc\0",
            b"Canon EOS 20D",
            b"Canon EOS 20Da",
            b"Kiss Digital NX",
            b"Canon FV M30",
            b"FVX",
            b"Canon OPTURA50",
            b"PowerShot S110",
            b"IXY DIGITAL",
            b"Binary data 12 bytes",
            b"Canon CR2 Compressed",
            b"Nikon NEF Compressed\n",
            b"a  ABC Compressed",
            b"\xff\xff\xff\xff\x02\0\0\0",
            b"\xff\xff\xff\x02\0\0\0\0",
            b"Canon EOS D60",
            b"D60x",
        ];
        for spelling in spellings {
            let (pattern, flags) = parse_spelling(spelling);
            for s in &subjects {
                assert_eq!(
                    find(spelling, s).unwrap(),
                    crate::perl_oracle::find_at(pattern, flags, s, 0).unwrap(),
                    "{spelling} on {s:?}"
                );
            }
        }
    }
}
