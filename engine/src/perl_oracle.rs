//! Test-only access to Perl: Perl's own regex matching, the ground truth
//! for [`crate::regex::find_at`], and a client for the function harness
//! (`tools/perl-differential/call-harness.pl`, see
//! `docs/guides/PERL-DIFFERENTIAL.md`), which calls vendored ExifTool's subs.
//!
//! Each runs as one long-lived `perl` process per test binary, shared by
//! all tests behind a mutex.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

use crate::perl::{Match, PerlError, PerlHash, Scalar};

/// How long one request may take before the test fails. A request answers
/// in milliseconds; a Perl process that stops answering would otherwise
/// hang the test binary while it holds the shared cargo lock.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

struct Process {
    script: PathBuf,
    child: Child,
    stdin: ChildStdin,
    /// Response lines, read by a thread so a request can time out.
    lines: Receiver<std::io::Result<String>>,
}

impl Process {
    fn spawn(script: PathBuf) -> Process {
        let mut child = Command::new("perl")
            .arg(&script)
            .env("PERL_HASH_SEED", "0")
            .env("PERL_PERTURB_KEYS", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("perl {}: {e}", script.display()));
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines() {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Process {
            script,
            child,
            stdin,
            lines,
        }
    }

    fn request(&mut self, line: &str) -> String {
        if let Err(e) = writeln!(self.stdin, "{line}").and_then(|()| self.stdin.flush()) {
            self.fail(&format!("exited ({e})"));
        }
        match self.lines.recv_timeout(RESPONSE_TIMEOUT) {
            Ok(response) => response.expect("read from perl"),
            Err(RecvTimeoutError::Disconnected) => self.fail("exited"),
            Err(RecvTimeoutError::Timeout) => {
                self.fail(&format!("gave no response within {RESPONSE_TIMEOUT:?}"))
            }
        }
    }

    /// Kill and reap the process, so it doesn't outlive the test, and fail.
    fn fail(&mut self, what: &str) -> ! {
        let _ = self.child.kill();
        let status = self.child.wait();
        panic!("perl {} {what} ({status:?})", self.script.display())
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("engine/ is in the repository")
        .to_path_buf()
}

static REGEX: Mutex<Option<Process>> = Mutex::new(None);
static HARNESS: Mutex<Option<Process>> = Mutex::new(None);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

/// What `crate::regex::find_at` should return, answered by Perl
/// (`engine/tests/perl/find_at.pl`).
pub(crate) fn find_at(
    pattern: &[u8],
    flags: &str,
    subject: &[u8],
    pos: usize,
) -> Result<Option<Match>, PerlError> {
    let mut guard = REGEX.lock().unwrap_or_else(|e| e.into_inner());
    let process = guard
        .get_or_insert_with(|| Process::spawn(repo_root().join("engine/tests/perl/find_at.pl")));
    let response = process.request(&format!("{} {flags} {} {pos}", hex(pattern), hex(subject)));
    if response == "-" {
        return Ok(None);
    }
    if let Some(message) = response.strip_prefix("E ") {
        let message = String::from_utf8(unhex(message)).expect("perl message");
        let message = message.rsplit_once(" at ").map_or(&*message, |(m, _)| m);
        return Err(PerlError::Die(message.to_owned()));
    }
    let mut fields = response.split(' ');
    let mut offset = || -> usize { fields.next().expect("offset").parse().expect("offset") };
    let (start, end) = (offset(), offset());
    let groups = fields
        .map(|g| {
            (g != "-").then(|| {
                let (s, e) = g.split_once(',').expect("start,end");
                (s.parse().expect("start"), e.parse().expect("end"))
            })
        })
        .collect();
    Ok(Some(Match { start, end, groups }))
}

/// What the function harness returned for one call.
#[derive(Debug)]
pub(crate) struct Called {
    /// The return value in scalar context; `None` in list context.
    pub result: Option<Scalar>,
    /// List context: the returned list.
    pub list: Option<Vec<Scalar>>,
    /// Arguments the sub changed through `@_`, by index.
    pub args_after: Vec<(usize, Scalar)>,
}

/// Call `sub` in vendored ExifTool through the function harness. `context`
/// is `scalar` or `list`.
pub(crate) fn call(sub: &str, args: &[Scalar], context: &str) -> Called {
    let request = json!({
        "id": 1,
        "sub": sub,
        "args": args.iter().map(to_json).collect::<Vec<_>>(),
        "context": context,
    });
    let response = harness(&request);
    let result = response.get("result");
    let (result, list) = match (context, result) {
        ("list", Some(Value::Array(items))) => (None, Some(items.iter().map(from_json).collect())),
        (_, Some(v)) => (Some(from_json(v)), None),
        (_, None) => (None, None),
    };
    let args_after = response["args_after"]
        .as_array()
        .expect("args_after")
        .iter()
        .map(|a| {
            (
                a["index"].as_u64().expect("index") as usize,
                from_json(&a["after"]),
            )
        })
        .collect();
    Called {
        result,
        list,
        args_after,
    }
}

/// One whole function-harness request (any of the fields
/// PERL-DIFFERENTIAL.md lists: `members`, `options`, `byte_order`,
/// `require`, ...) and its response. Fails the test when the harness
/// rejects the request or the sub dies.
pub(crate) fn harness(request: &Value) -> Value {
    let mut guard = HARNESS.lock().unwrap_or_else(|e| e.into_inner());
    let process = guard.get_or_insert_with(|| {
        Process::spawn(repo_root().join("tools/perl-differential/call-harness.pl"))
    });
    let response: Value =
        serde_json::from_str(&process.request(&request.to_string())).expect("harness JSON");
    assert!(
        response.get("error").is_none(),
        "harness rejected {request}: {response}"
    );
    assert!(
        response.get("die").is_none(),
        "{} died in Perl: {response}",
        request["sub"]
    );
    response
}

/// A Perl value in the harness's request encoding.
pub(crate) fn to_json(v: &Scalar) -> Value {
    match v {
        Scalar::Undef => Value::Null,
        Scalar::Int(i) => json!({ "iv": i.to_string() }),
        Scalar::UInt(u) => json!({ "iv": u.to_string() }),
        Scalar::Float(f) => json!({ "nv": format!("{f:?}") }),
        Scalar::Str(b) if b.is_ascii() => {
            Value::String(String::from_utf8(b.clone()).expect("ASCII"))
        }
        Scalar::Str(b) => json!({ "bytes": hex(b) }),
        Scalar::ScalarRef(r) => json!({ "scalar_ref": to_json(&r.borrow()) }),
        Scalar::ArrayRef(items) => {
            json!({ "array": items.borrow().iter().map(to_json).collect::<Vec<_>>() })
        }
        other => panic!("not sent to the harness: {other:?}"),
    }
}

/// A value in the harness's response encoding (see PERL-DIFFERENTIAL.md).
pub(crate) fn from_json(v: &Value) -> Scalar {
    match v {
        Value::Null => Scalar::Undef,
        Value::String(s) => Scalar::Str(s.as_bytes().to_vec()),
        Value::Object(o) => {
            if let Some(s) = o.get("str") {
                // a string whose numeric value differs: the string is what prints
                return from_json(s);
            }
            if let Some(b) = o.get("bytes") {
                return Scalar::Str(unhex(b.as_str().expect("hex")));
            }
            if let Some(i) = o.get("iv") {
                let text = i.as_str().expect("iv text");
                return match text.parse::<i64>() {
                    Ok(i) => Scalar::Int(i),
                    Err(_) => Scalar::from_uv(text.parse().expect("uv")),
                };
            }
            if let Some(n) = o.get("nv") {
                let text = n.as_str().expect("nv text");
                return Scalar::Float(match text {
                    "Inf" | "inf" => f64::INFINITY,
                    "-Inf" | "-inf" => f64::NEG_INFINITY,
                    "NaN" | "nan" => f64::NAN,
                    _ => text.parse().expect("nv"),
                });
            }
            if let Some(r) = o.get("scalar_ref") {
                return Scalar::new_scalar_ref(from_json(r));
            }
            if let Some(a) = o.get("array") {
                return Scalar::new_array(
                    a.as_array().expect("array").iter().map(from_json).collect(),
                );
            }
            if let Some(h) = o.get("hash") {
                let mut hash = PerlHash::new();
                for pair in h.as_array().expect("pairs") {
                    let key = from_json(&pair[0]).to_bytes().into_owned();
                    hash.insert(key, from_json(&pair[1]));
                }
                return Scalar::new_hash(hash);
            }
            panic!("value encoding not handled: {v}")
        }
        other => panic!("value encoding not handled: {other}"),
    }
}

/// The same Perl value: same type (undef, integer, double, string,
/// reference kind) and same contents.
pub(crate) fn same_value(a: &Scalar, b: &Scalar) -> bool {
    match (a, b) {
        (Scalar::Undef, Scalar::Undef) => true,
        (Scalar::Int(x), Scalar::Int(y)) => x == y,
        (Scalar::UInt(x), Scalar::UInt(y)) => x == y,
        (Scalar::Float(x), Scalar::Float(y)) => {
            x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan())
        }
        (Scalar::Str(x), Scalar::Str(y)) => x == y,
        (Scalar::ScalarRef(x), Scalar::ScalarRef(y)) => same_value(&x.borrow(), &y.borrow()),
        (Scalar::ArrayRef(x), Scalar::ArrayRef(y)) => {
            let (x, y) = (x.borrow(), y.borrow());
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(a, b)| same_value(a, b))
        }
        (Scalar::HashRef(x), Scalar::HashRef(y)) => {
            let (x, y) = (x.borrow(), y.borrow());
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|((ka, va), (kb, vb))| ka == kb && same_value(va, vb))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `perl /dev/null` runs an empty program and exits without answering.
    #[test]
    #[should_panic(expected = "perl /dev/null exited")]
    fn a_perl_that_exits_without_answering_fails_the_request() {
        let mut process = Process::spawn(PathBuf::from("/dev/null"));
        process.request("anything");
    }
}
