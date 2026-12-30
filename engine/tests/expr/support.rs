//! Replays trace records (tools/perl-differential/record-trace.pl) through
//! `exif_oxide_engine::expr` and compares every observable effect with what
//! Perl recorded: the result, die, warnings, changed site variables and
//! changed reader members.

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use exif_oxide_engine::expr::{self, Context, EvalEnv, EvalSite, Reader, Vars};
use exif_oxide_engine::perl::{PerlError, PerlHash, Scalar};
use exif_oxide_engine::tables::CodeRef;
use serde_json::{json, Value};

pub fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("engine/ has a parent")
        .to_path_buf()
}

/// Why a recorded value can't be rebuilt as a Rust scalar.
#[derive(Debug)]
pub struct NotDecodable(pub String);

/// Decode a value in the trace's value encoding.
pub fn decode(v: &Value, blobs: &Path) -> Result<Scalar, NotDecodable> {
    Ok(match v {
        Value::Null => Scalar::Undef,
        Value::String(s) => Scalar::Str(s.as_bytes().to_vec()),
        Value::Object(o) => {
            if let Some(Value::String(h)) = o.get("bytes") {
                Scalar::Str(hex_decode(h))
            } else if let Some(b) = o.get("blob") {
                let sha = b["sha256"].as_str().expect("blob sha256");
                let path = blobs.join(sha);
                Scalar::Str(
                    std::fs::read(&path).unwrap_or_else(|e| {
                        panic!("trace blob {} is missing: {e}", path.display())
                    }),
                )
            } else if o.contains_key("str") {
                return Err(NotDecodable(
                    "a string whose cached number differs from its numeric value".into(),
                ));
            } else if let Some(Value::String(iv)) = o.get("iv") {
                match iv.parse::<i64>() {
                    Ok(i) => Scalar::Int(i),
                    Err(_) => Scalar::from_uv(iv.parse::<u64>().expect("iv is an integer")),
                }
            } else if let Some(Value::String(nv)) = o.get("nv") {
                Scalar::Float(parse_nv(nv))
            } else if let Some(inner) = o.get("scalar_ref") {
                Scalar::new_scalar_ref(decode(inner, blobs)?)
            } else if let Some(Value::Array(items)) = o.get("array") {
                Scalar::new_array(
                    items
                        .iter()
                        .map(|i| decode(i, blobs))
                        .collect::<Result<_, _>>()?,
                )
            } else if let Some(Value::Array(pairs)) = o.get("hash") {
                let mut h = PerlHash::new();
                for pair in pairs {
                    let key = match decode(&pair[0], blobs)? {
                        Scalar::Str(k) => k,
                        _ => return Err(NotDecodable("a non-string hash key".into())),
                    };
                    h.insert(key, decode(&pair[1], blobs)?);
                }
                Scalar::new_hash(h)
            } else if o.contains_key("chars") {
                return Err(NotDecodable("a character string".into()));
            } else {
                return Err(NotDecodable(format!("opaque value {v}")));
            }
        }
        other => panic!("not a trace value: {other}"),
    })
}

fn parse_nv(s: &str) -> f64 {
    match s {
        "Inf" | "inf" => f64::INFINITY,
        "-Inf" | "-inf" => f64::NEG_INFINITY,
        "NaN" | "nan" | "-nan" => f64::NAN,
        _ => s.parse().unwrap_or_else(|_| panic!("bad nv {s}")),
    }
}

pub fn hex_decode(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
        .collect()
}

pub fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Perl-level equality of a Rust result and a recorded value: same type
/// class (undef, string, number, reference) and same value. An integral
/// double and an integer are the same number when Perl prints both the same
/// way: the recorder encodes a double that Perl has also cached as an exact
/// integer (`IOK`) as an integer.
pub fn same_value(rust: &Scalar, perl: &Scalar) -> bool {
    use Scalar::*;
    match (rust, perl) {
        (Undef, Undef) => true,
        (Str(a), Str(b)) => a == b,
        (Int(_) | UInt(_), Int(_) | UInt(_)) => rust.to_bytes() == perl.to_bytes(),
        // the recorder encodes a double as `0 + $v`, which turns -0 into 0,
        // so the sign of a zero can't be compared
        (Float(a), Float(b)) => a == b || (a.is_nan() && b.is_nan()),
        (Float(f), Int(_) | UInt(_)) | (Int(_) | UInt(_), Float(f)) => {
            let i = if let Float(_) = rust { perl } else { rust };
            f.fract() == 0.0 && f.abs() < 1e15 && *f == i.to_nv()
        }
        (ScalarRef(a), ScalarRef(b)) => same_value(&a.borrow(), &b.borrow()),
        (ArrayRef(a), ArrayRef(b)) => {
            let (a, b) = (a.borrow(), b.borrow());
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| same_value(x, y))
        }
        (HashRef(a), HashRef(b)) => {
            let (a, b) = (a.borrow(), b.borrow());
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|((ka, va), (kb, vb))| ka == kb && same_value(va, vb))
        }
        _ => false,
    }
}

/// Remove Perl's `" at FILE line N.\n"` from a warning or die message.
pub fn strip_location(msg: &str) -> String {
    let trimmed = msg.strip_suffix('\n').unwrap_or(msg);
    if let Some(at) = trimmed.rfind(" at ") {
        if trimmed[at..].contains(" line ") {
            return trimmed[..at].to_string();
        }
    }
    trimmed.to_string()
}

/// A reader holding exactly the members the trace recorded, and the reader
/// options of the traced command line. Reading a member the trace didn't
/// record, or the byte order, marks the replay as not recorded.
pub struct TestReader {
    members: PerlHash,
    options: Scalar,
    recorded: Vec<Vec<u8>>,
    pub unrecorded: RefCell<Vec<String>>,
    pub written: Vec<Vec<u8>>,
    pub warnings: Vec<String>,
    /// Treat every member as recorded (a fresh reader in the call harness).
    pub all_recorded: bool,
}

impl TestReader {
    pub fn new(options: Scalar) -> Self {
        TestReader {
            members: PerlHash::new(),
            options,
            recorded: Vec::new(),
            unrecorded: RefCell::new(Vec::new()),
            written: Vec::new(),
            warnings: Vec::new(),
            all_recorded: false,
        }
    }

    /// Seed a recorded member at `path` (`None`: recorded as absent).
    pub fn seed(&mut self, path: &[Vec<u8>], value: Option<Scalar>) {
        self.recorded.push(path[0].clone());
        if path.len() == 1 {
            if let Some(v) = value {
                self.members.insert(path[0].clone(), v);
            }
            return;
        }
        let mut cur = match self.members.get(&path[0]) {
            Some(h @ Scalar::HashRef(_)) => h.clone(),
            _ => {
                let h = Scalar::new_hash(PerlHash::new());
                self.members.insert(path[0].clone(), h.clone());
                h
            }
        };
        for (i, key) in path[1..].iter().enumerate() {
            let last = i + 2 == path.len();
            let Scalar::HashRef(h) = cur.clone() else {
                panic!("seeding through a non-hash")
            };
            if last {
                if let Some(v) = value {
                    h.borrow_mut().insert(key.clone(), v);
                }
                return;
            }
            let next = h.borrow().get(key).cloned();
            cur = match next {
                Some(n @ Scalar::HashRef(_)) => n,
                _ => {
                    let n = Scalar::new_hash(PerlHash::new());
                    h.borrow_mut().insert(key.clone(), n.clone());
                    n
                }
            };
        }
    }

    pub fn get(&self, path: &[Vec<u8>]) -> Option<Scalar> {
        let mut cur = self.members.get(&path[0])?.clone();
        for key in &path[1..] {
            let next = match &cur {
                Scalar::HashRef(h) => h.borrow().get(key).cloned()?,
                _ => return None,
            };
            cur = next;
        }
        Some(cur)
    }
}

impl Reader for TestReader {
    fn member(&self, name: &[u8]) -> Option<Scalar> {
        if !self.all_recorded
            && !self.recorded.iter().any(|r| r == name)
            && !self.written.iter().any(|w| w == name)
        {
            self.unrecorded
                .borrow_mut()
                .push(format!("member {}", String::from_utf8_lossy(name)));
        }
        self.members.get(name).cloned()
    }

    fn set_member(&mut self, name: &[u8], value: Scalar) {
        self.written.push(name.to_vec());
        self.members.insert(name.to_vec(), value);
    }

    fn delete_member(&mut self, name: &[u8]) -> Option<Scalar> {
        // deleting a member the reader doesn't have changes nothing
        let old = self.members.remove(name);
        if old.is_some() {
            self.written.push(name.to_vec());
        }
        old
    }

    fn option(&self, name: &str) -> Scalar {
        let Scalar::HashRef(h) = &self.options else {
            unreachable!()
        };
        let h = h.borrow();
        // every option ExifTool has is in the dumps, except the ones with no
        // Rust value (TextOut, a file handle)
        h.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name.as_bytes()))
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("option {name} is not in the options dump"))
    }

    fn set_warning(&mut self, text: &[u8]) {
        self.warnings
            .push(String::from_utf8_lossy(text).into_owned());
    }

    // (a record doesn't say, and every warning has to match Perl's)
    fn in_extract(&self) -> bool {
        true
    }

    fn outer_capture(&self) -> Scalar {
        Scalar::Undef
    }

    fn call(
        &mut self,
        sub: &str,
        _args: &[Scalar],
        _context: Context,
    ) -> Result<Vec<Scalar>, PerlError> {
        if sub == "Image::ExifTool::GetByteOrder" {
            self.unrecorded.borrow_mut().push("byte order".into());
            return Ok(vec![Scalar::from("II")]);
        }
        Err(PerlError::Unsupported(format!(
            "{sub} (a T3 sub) in the replay reader"
        )))
    }
}

/// The reader options of `-j -struct -G -all`, from
/// `engine/tests/data/expr/options-j-struct-G-all.json`, produced by
/// `engine/tests/perl/DumpOptions.pm` (see its header for the command).
pub fn argv_options() -> Scalar {
    let path = project_root().join("engine/tests/data/expr/options-j-struct-G-all.json");
    let text = std::fs::read_to_string(&path).expect("options dump");
    let v: Value = serde_json::from_str(&text).expect("options JSON");
    let mut h = PerlHash::new();
    for (k, val) in v.as_object().expect("object") {
        if let Ok(s) = decode(val, Path::new("/nonexistent")) {
            h.insert(k.as_bytes().to_vec(), s);
        }
    }
    Scalar::new_hash(h)
}

// ----- Perl helper processes ----------------------------------------------

/// How long a test waits for one reply from a Perl helper before it kills
/// the helper and fails, so a protocol bug can't hang the shared build lock.
pub const PERL_REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// A running Perl helper: requests go to its stdin, and a thread reads its
/// stdout lines into a channel so every read has a timeout.
struct PerlProc {
    child: Child,
    stdin: Option<ChildStdin>,
    replies: Receiver<String>,
    what: String,
}

impl PerlProc {
    fn spawn(mut cmd: Command, what: &str) -> PerlProc {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("run {what}: {e}"));
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let (tx, replies) = channel();
        std::thread::spawn(move || {
            for line in stdout.lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        PerlProc {
            child,
            stdin: Some(stdin),
            replies,
            what: what.to_string(),
        }
    }

    fn read(&mut self) -> String {
        match self.replies.recv_timeout(PERL_REPLY_TIMEOUT) {
            Ok(line) => line,
            Err(e) => {
                let _ = self.child.kill();
                panic!(
                    "no reply from {} within {PERL_REPLY_TIMEOUT:?} ({e})",
                    self.what
                );
            }
        }
    }

    fn ask(&mut self, line: &str) -> String {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{line}").expect("write to perl");
        stdin.flush().expect("flush");
        self.read()
    }
}

impl Drop for PerlProc {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Run a Perl helper on `requests` (one line each, written from another
/// thread so neither process blocks on a full pipe) and return its reply
/// lines, one per request.
pub fn perl_lines(cmd: Command, what: &str, requests: Vec<String>) -> Vec<String> {
    let mut proc = PerlProc::spawn(cmd, what);
    let mut stdin = proc.stdin.take().expect("stdin");
    let n = requests.len();
    let writer = std::thread::spawn(move || {
        for req in requests {
            if writeln!(stdin, "{req}").is_err() {
                break;
            }
        }
    });
    let out: Vec<String> = (0..n).map(|_| proc.read()).collect();
    writer.join().expect("writer thread");
    out
}

// ----- expression cases evaluated by Perl --------------------------------------

/// Table code to evaluate at an eval site, in Perl (tests/perl/expr_eval.pl)
/// and in the engine. `kind` and `sub` are the trace's `kind` and `site`.
pub struct ExprCase {
    pub kind: &'static str,
    pub sub: &'static str,
    pub text: &'static str,
    /// The site's variables, by Perl spelling, in the trace's encoding.
    pub vars: Value,
    /// `$$self{NAME}` members set before the evaluation.
    pub members: Value,
    /// Whether the engine runs it (`false`: it must answer Unsupported).
    pub runs: bool,
}

/// Perl's answer for each case, from tests/perl/expr_eval.pl.
pub fn perl_expr_results(cases: &[ExprCase]) -> Vec<Value> {
    let mut cmd = Command::new("perl");
    cmd.arg(project_root().join("engine/tests/perl/expr_eval.pl"));
    let requests = cases
        .iter()
        .map(|c| {
            let package = c.sub.rsplit_once("::").expect("qualified sub").0;
            json!({"package": package, "text": c.text, "vars": c.vars, "members": c.members})
                .to_string()
        })
        .collect();
    perl_lines(cmd, "expr_eval.pl", requests)
        .iter()
        .map(|l| serde_json::from_str(l).expect("expr_eval.pl reply"))
        .collect()
}

/// A trace record built from Perl's answer, for [`replay`]. Every member
/// the text names is recorded as read, present or absent.
pub fn expr_record(c: &ExprCase, perl: &Value) -> Value {
    let members = c.members.as_object().unwrap();
    let mut reads = Vec::new();
    let mut changes = Vec::new();
    for (name, v) in members {
        reads.push(json!({"path": [name], "value": v}));
    }
    let mut i = 0;
    while let Some(off) = c.text[i..].find("$$self{") {
        let start = i + off + 7;
        let end = start + c.text[start..].find('}').unwrap();
        let name = &c.text[start..end];
        if !members.contains_key(name) && !reads.iter().any(|r| r["path"][0] == name) {
            reads.push(json!({"path": [name], "value": {"absent": true}}));
        }
        i = end;
    }
    for (name, v) in perl["members"].as_object().unwrap() {
        let before = members
            .get(name)
            .cloned()
            .unwrap_or(json!({"absent": true}));
        if &before != v {
            changes.push(json!({"path": [name], "before": before, "after": v}));
        }
    }
    let mut inputs_after = serde_json::Map::new();
    for (name, v) in perl["vars"].as_object().unwrap() {
        if c.vars.get(name) != Some(v) {
            inputs_after.insert(name.clone(), v.clone());
        }
    }
    let mut r = json!({
        "conv_type": "string",
        "kind": c.kind,
        "site": c.sub,
        "expr": c.text,
        "inputs": c.vars,
        "inputs_after": inputs_after,
        "result": perl["result"],
        "warnings": perl["warnings"],
        "self_reads": reads,
        "self_changes": changes,
    });
    if c.kind == "Hook" {
        // ProcessBinaryData evaluates a Hook in void context
        r["context"] = json!("void");
    }
    if let Some(d) = perl.get("die") {
        r["die"] = d.clone();
    }
    r
}

/// Run every case through Perl and the engine; one line per case that
/// differs from Perl, or that runs when it should be Unsupported or the
/// other way round.
pub fn check_expr_cases(cases: &[ExprCase]) -> Vec<String> {
    let perl = perl_expr_results(cases);
    let options = argv_options();
    let blobs = Path::new("/nonexistent");
    let mut failures = Vec::new();
    for (c, p) in cases.iter().zip(&perl) {
        let outcome = replay(&expr_record(c, p), blobs, &options);
        match (&outcome, c.runs) {
            (Outcome::Pass, true) | (Outcome::Unsupported(_), false) => {}
            _ => failures.push(format!(
                "{} {:?} with {}: {outcome:?}; Perl: {p}",
                c.kind, c.text, c.vars
            )),
        }
    }
    failures
}

// ----- replaying records -------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Wrong(String),
    Unsupported(String),
    /// The record lacks an input the code reads (a member or the byte
    /// order not recorded, an undecodable value).
    NotRecorded(String),
}

/// The identity of an evaluated piece of table code.
pub fn record_key(r: &Value) -> Option<(EvalSite, String)> {
    if r["conv_type"] == "hash" {
        return None;
    }
    let site = site_from_trace(r["kind"].as_str()?, r["site"].as_str()?)?;
    let text = match r["conv_type"].as_str()? {
        "string" => r["expr"].as_str()?.to_string(),
        _ => code_label(r),
    };
    Some((site, text))
}

pub fn code_label(r: &Value) -> String {
    let c = &r["code"];
    format!(
        "{}@{}:{}",
        c["name"].as_str().unwrap(),
        c["file"].as_str().unwrap(),
        c["line"]
    )
}

fn code_ref(r: &Value) -> CodeRef {
    let c = &r["code"];
    let name = c["name"].as_str().unwrap();
    if name.ends_with("::__ANON__") {
        let file = c["file"].as_str().unwrap();
        CodeRef::Anon {
            file: file.strip_prefix("lib/").unwrap_or(file).into(),
            line: c["line"].as_u64().unwrap() as u32,
        }
    } else {
        CodeRef::Named(name.into())
    }
}

fn key_path(v: &Value) -> Vec<Vec<u8>> {
    v.as_array()
        .expect("path")
        .iter()
        .map(|p| p.as_str().expect("path element").as_bytes().to_vec())
        .collect()
}

/// Replay one record with the regex engine installed for this thread.
pub fn replay(r: &Value, blobs: &Path, options: &Scalar) -> Outcome {
    replay_with(r, blobs, options, &|site, text, env| {
        expr::eval(site, text, env)
    })
}

/// The signature of something that runs a table string: `expr::eval`, or a
/// hand port under test.
pub type Runner<'r> = &'r dyn Fn(EvalSite, &[u8], &mut EvalEnv) -> Result<Scalar, PerlError>;

/// Replay one record, running a table string with `run` (code references
/// always go through `expr::call_code`).
pub fn replay_with(r: &Value, blobs: &Path, options: &Scalar, run: Runner) -> Outcome {
    match replay_inner(r, blobs, options, run) {
        Ok(o) => o,
        Err(NotDecodable(why)) => Outcome::NotRecorded(why),
    }
}

fn replay_inner(
    r: &Value,
    blobs: &Path,
    options: &Scalar,
    run: Runner,
) -> Result<Outcome, NotDecodable> {
    let (site, _) = record_key(r).expect("replayable record");
    let mut inputs: BTreeMap<String, Scalar> = BTreeMap::new();
    if let Some(Value::Object(ins)) = r.get("inputs") {
        for (name, v) in ins {
            inputs.insert(name.clone(), decode(v, blobs)?);
        }
    }
    let vars = make_vars(site, &inputs);
    let mut reader = TestReader::new(options.clone());
    for read in r
        .get("self_reads")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let path = key_path(&read["path"]);
        let v = &read["value"];
        if v.get("absent").is_some() {
            reader.seed(&path, None);
        } else {
            reader.seed(&path, Some(decode(v, blobs)?));
        }
    }
    let mut env = EvalEnv {
        reader: &mut reader,
        vars,
    };
    let result = match r["conv_type"].as_str().unwrap() {
        "string" => run(site, r["expr"].as_str().unwrap().as_bytes(), &mut env),
        _ => expr::call_code(site, &code_ref(r), &mut env),
    };
    let vars_after = env.vars.clone();
    drop(env);

    if let Err(PerlError::Unsupported(why)) = &result {
        return Ok(Outcome::Unsupported(why.clone()));
    }
    let unrecorded = reader.unrecorded.borrow().clone();
    if !unrecorded.is_empty() {
        return Ok(Outcome::NotRecorded(unrecorded.join("; ")));
    }
    let mut wrong = Vec::new();
    let perl_die = r.get("die").and_then(Value::as_str).map(strip_location);
    match (&result, &perl_die) {
        (Err(PerlError::Die(m)), Some(p)) if m == p => {}
        (Err(PerlError::Die(m)), _) => wrong.push(format!("died {m:?}, Perl: {perl_die:?}")),
        (Ok(_), Some(p)) => wrong.push(format!("returned, Perl died {p:?}")),
        (Ok(v), None) => {
            if r.get("context").and_then(Value::as_str) != Some("void") {
                let expected = decode(&r["result"], blobs)?;
                if !same_value(v, &expected) {
                    wrong.push(format!("result {v:?}, Perl {expected:?}"));
                }
            }
        }
        (Err(PerlError::Unsupported(_)), _) => unreachable!(),
    }
    let perl_warnings: Vec<String> = r
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|w| strip_location(w.as_str().unwrap()))
        .collect();
    if perl_warnings != reader.warnings {
        wrong.push(format!(
            "warnings {:?}, Perl {perl_warnings:?}",
            reader.warnings
        ));
    }
    // site variables: changed as Perl changed them, the rest unchanged
    let mut expected_after = inputs.clone();
    if let Some(Value::Object(after)) = r.get("inputs_after") {
        for (name, v) in after {
            expected_after.insert(name.clone(), decode(v, blobs)?);
        }
    }
    for (name, expected) in &expected_after {
        let actual = var_value(&vars_after, name);
        if !same_value(&actual, expected) {
            wrong.push(format!("{name} after: {actual:?}, Perl {expected:?}"));
        }
    }
    // reader members
    let mut changed: Vec<Vec<u8>> = Vec::new();
    for ch in r
        .get("self_changes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let path = match ch.get("path") {
            Some(p) => key_path(p),
            None => {
                wrong.push(format!(
                    "Perl changed member {} (a change this replay can't check)",
                    ch["member"]
                ));
                continue;
            }
        };
        let after = &ch["after"];
        let actual = reader.get(&path);
        if after.get("absent").is_some() {
            if actual.is_some() {
                wrong.push(format!("member {path:?} exists, Perl deleted it"));
            }
        } else if after.get("ref").is_some() {
            wrong.push(format!("Perl changed the contents of member {path:?}"));
        } else {
            let expected = decode(after, blobs)?;
            match actual {
                Some(a) if same_value(&a, &expected) => {}
                other => wrong.push(format!("member {path:?}: {other:?}, Perl {expected:?}")),
            }
        }
        changed.push(path[0].clone());
    }
    for w in &reader.written {
        if !changed.contains(w) {
            // a write that stored the value already there is no change
            let before = r
                .get("self_reads")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|read| key_path(&read["path"]) == vec![w.clone()])
                .map(|read| decode(&read["value"], blobs));
            let same = match (before, reader.get(std::slice::from_ref(w))) {
                (Some(Ok(b)), Some(a)) => same_value(&a, &b),
                _ => false,
            };
            if !same {
                wrong.push(format!(
                    "wrote member {}, Perl didn't change it",
                    String::from_utf8_lossy(w)
                ));
            }
        }
    }
    if r.get("found_tags")
        .and_then(Value::as_array)
        .is_some_and(|f| !f.is_empty())
    {
        wrong.push("Perl found tags during the evaluation".into());
    }
    Ok(if wrong.is_empty() {
        Outcome::Pass
    } else {
        Outcome::Wrong(wrong.join("; "))
    })
}

/// The trace's `kind` and `site` fields as an [`EvalSite`]; `None` for a
/// site the engine has no variant for.
pub fn site_from_trace(kind: &str, sub: &str) -> Option<EvalSite> {
    use EvalSite::*;
    Some(match (kind, sub) {
        ("ValueConv", "Image::ExifTool::GetValue") => ValueConv,
        ("PrintConv", "Image::ExifTool::GetValue") => PrintConv,
        ("OTHER", "Image::ExifTool::GetValue") => Other,
        ("Condition", "Image::ExifTool::GetTagInfo") => Condition,
        ("RawConv", "Image::ExifTool::HandleTag") => HandleTagRawConv,
        ("Start", "Image::ExifTool::HandleTag") => HandleTagStart,
        ("RawConv", "Image::ExifTool::FoundTag") => FoundTagRawConv,
        ("Format size", "Image::ExifTool::ProcessBinaryData") => BinaryFormatSize,
        ("Hook", "Image::ExifTool::ProcessBinaryData") => BinaryHook,
        ("Base", "Image::ExifTool::ProcessBinaryData") => BinaryBase,
        ("Start", "Image::ExifTool::ProcessBinaryData") => BinaryStart,
        ("IsOffset", "Image::ExifTool::ProcessBinaryData") => BinaryIsOffset,
        ("FixOffsets", "Image::ExifTool::Exif::ProcessExif") => ExifFixOffsets,
        ("ChangeBase", "Image::ExifTool::Exif::ProcessExif") => ExifChangeBase,
        ("Start", "Image::ExifTool::Exif::ProcessExif") => ExifStart,
        ("Base", "Image::ExifTool::Exif::ProcessExif") => ExifBase,
        ("OffsetPt", "Image::ExifTool::Exif::ProcessExif") => ExifOffsetPt,
        ("Validate", "Image::ExifTool::Exif::ProcessExif") => ExifValidate,
        ("IsOffset", "Image::ExifTool::Exif::ProcessExif") => ExifIsOffset,
        ("WrongBase", "Image::ExifTool::Exif::ProcessExif") => ExifWrongBase,
        ("Start", "Image::ExifTool::MakerNotes::LocateIFD") => MakerNotesStart,
        ("Base", "Image::ExifTool::MakerNotes::LocateIFD") => MakerNotesBase,
        ("OffsetPt", "Image::ExifTool::MakerNotes::LocateIFD") => MakerNotesOffsetPt,
        ("Format", "Image::ExifTool::Canon::ProcessSerialData") => CanonSerialFormat,
        ("Validate", "Image::ExifTool::ICC_Profile::ProcessICC_Profile") => IccValidate,
        ("Base", "Image::ExifTool::RIFF::ProcessChunks") => RiffBase,
        ("Validate", "Image::ExifTool::CanonRaw::ProcessCanonRaw") => CanonRawValidate,
        ("Start", "Image::ExifTool::Jpeg2000::ProcessJpeg2000Box") => Jpeg2000Start,
        _ => return None,
    })
}

fn array_of(inputs: &BTreeMap<String, Scalar>, name: &str) -> Vec<Scalar> {
    match inputs.get(name) {
        Some(Scalar::ArrayRef(a)) => a.borrow().clone(),
        None => Vec::new(),
        Some(other) => panic!("array input {name} is {other:?}"),
    }
}

/// The site's variables from a record's inputs. Variables a record lacks
/// are undef (or empty), as the site's `my` leaves them.
pub fn make_vars(site: EvalSite, inputs: &BTreeMap<String, Scalar>) -> Vars {
    use EvalSite::*;
    let sv = |n: &str| inputs.get(n).cloned().unwrap_or_default();
    let hash = |n: &str| {
        inputs
            .get(n)
            .cloned()
            .unwrap_or_else(|| Scalar::new_hash(PerlHash::new()))
    };
    match site {
        ValueConv | PrintConv => Vars::Conv {
            val: sv("$val"),
            tag: sv("$tag"),
            val_list: array_of(inputs, "@val"),
            prt: array_of(inputs, "@prt"),
            raw: array_of(inputs, "@raw"),
        },
        Other => Vars::Other {
            val: sv("$val"),
            conv: sv("$conv"),
        },
        Condition => Vars::Condition {
            val_pt: sv("$valPt"),
            format: sv("$format"),
            count: sv("$count"),
        },
        HandleTagRawConv | FoundTagRawConv => Vars::RawConv {
            val: sv("$val"),
            tag: sv("$tag"),
            tag_info: sv("$tagInfo"),
            priority: sv("$priority"),
            grps: array_of(inputs, "@grps"),
            val_list: array_of(inputs, "@val"),
        },
        HandleTagStart | ExifOffsetPt | MakerNotesStart | MakerNotesOffsetPt => Vars::ValuePtr {
            value_ptr: sv("$valuePtr"),
        },
        ExifStart => Vars::ExifStart {
            value_ptr: sv("$valuePtr"),
            val: sv("$val"),
        },
        BinaryBase | ExifBase | MakerNotesBase => Vars::Base {
            start: sv("$start"),
            base: sv("$base"),
        },
        BinaryFormatSize => Vars::FormatSize {
            val: hash("%val"),
            size: sv("$size"),
            var_size: sv("$varSize"),
        },
        BinaryHook => Vars::Hook {
            format: sv("$format"),
            var_size: sv("$varSize"),
            size: sv("$size"),
            data_pt: sv("$dataPt"),
            pos: sv("$pos"),
        },
        BinaryStart => Vars::BinaryStart {
            val: sv("$val"),
            dir_start: sv("$dirStart"),
        },
        BinaryIsOffset | ExifIsOffset => Vars::IsOffset { val: sv("$val") },
        ExifFixOffsets => Vars::FixOffsets {
            value_ptr: sv("$valuePtr"),
            val_end: sv("$valEnd"),
            size: sv("$size"),
            tag_id: sv("$tagID"),
            w_flag: sv("$wFlag"),
        },
        ExifChangeBase => Vars::ChangeBase {
            dir_start: sv("$dirStart"),
            data_pos: sv("$dataPos"),
        },
        ExifValidate => Vars::Validate {
            val: sv("$val"),
            dir_data: sv("$dirData"),
            subdir_start: sv("$subdirStart"),
            size: sv("$size"),
        },
        ExifWrongBase => Vars::SelfOnly,
        CanonSerialFormat => Vars::SerialFormat {
            val: hash("%val"),
            size: sv("$size"),
        },
        IccValidate => Vars::IccValidate { type_: sv("$type") },
        RiffBase => Vars::RiffBase {
            start: sv("$start"),
        },
        CanonRawValidate => Vars::CanonRawValidate {
            dir_data: sv("$dirData"),
            subdir_start: sv("$subdirStart"),
            size: sv("$size"),
        },
        Jpeg2000Start => Vars::Jpeg2000Start {
            value_ptr: sv("$valuePtr"),
            data_pt: sv("$dataPt"),
        },
    }
}

/// A variable's value after the evaluation, by its Perl spelling.
pub fn var_value(vars: &Vars, name: &str) -> Scalar {
    let arr = |v: &Vec<Scalar>| Scalar::new_array(v.clone());
    match (vars, name) {
        (Vars::Conv { val, .. }, "$val") => val.clone(),
        (Vars::Conv { val_list, .. }, "@val") => arr(val_list),
        (Vars::Conv { prt, .. }, "@prt") => arr(prt),
        (Vars::Conv { raw, .. }, "@raw") => arr(raw),
        (Vars::Other { val, .. }, "$val") => val.clone(),
        (Vars::Condition { val_pt, .. }, "$valPt") => val_pt.clone(),
        (Vars::Condition { format, .. }, "$format") => format.clone(),
        (Vars::Condition { count, .. }, "$count") => count.clone(),
        (Vars::RawConv { val, .. }, "$val") => val.clone(),
        (Vars::RawConv { tag, .. }, "$tag") => tag.clone(),
        (Vars::RawConv { priority, .. }, "$priority") => priority.clone(),
        (Vars::RawConv { grps, .. }, "@grps") => arr(grps),
        (Vars::RawConv { val_list, .. }, "@val") => arr(val_list),
        (Vars::ValuePtr { value_ptr }, "$valuePtr") => value_ptr.clone(),
        (Vars::ExifStart { value_ptr, .. }, "$valuePtr") => value_ptr.clone(),
        (Vars::ExifStart { val, .. }, "$val") => val.clone(),
        (Vars::FormatSize { val, .. }, "%val") => val.clone(),
        (Vars::FormatSize { size, .. }, "$size") => size.clone(),
        (Vars::FormatSize { var_size, .. }, "$varSize") => var_size.clone(),
        (Vars::Hook { format, .. }, "$format") => format.clone(),
        (Vars::Hook { var_size, .. }, "$varSize") => var_size.clone(),
        (Vars::Hook { size, .. }, "$size") => size.clone(),
        (Vars::Hook { data_pt, .. }, "$dataPt") => data_pt.clone(),
        (Vars::Hook { pos, .. }, "$pos") => pos.clone(),
        (Vars::IsOffset { val }, "$val") => val.clone(),
        (Vars::Validate { val, .. }, "$val") => val.clone(),
        (Vars::Validate { dir_data, .. }, "$dirData") => dir_data.clone(),
        (Vars::Validate { subdir_start, .. }, "$subdirStart") => subdir_start.clone(),
        (Vars::Validate { size, .. }, "$size") => size.clone(),
        (Vars::SerialFormat { val, .. }, "%val") => val.clone(),
        (Vars::SerialFormat { size, .. }, "$size") => size.clone(),
        (Vars::IccValidate { type_ }, "$type") => type_.clone(),
        (Vars::RiffBase { start }, "$start") => start.clone(),
        (Vars::CanonRawValidate { dir_data, .. }, "$dirData") => dir_data.clone(),
        (Vars::CanonRawValidate { subdir_start, .. }, "$subdirStart") => subdir_start.clone(),
        (Vars::CanonRawValidate { size, .. }, "$size") => size.clone(),
        (Vars::Jpeg2000Start { value_ptr, .. }, "$valuePtr") => value_ptr.clone(),
        (Vars::Jpeg2000Start { data_pt, .. }, "$dataPt") => data_pt.clone(),
        (Vars::Other { conv, .. }, "$conv") => conv.clone(),
        (Vars::RawConv { tag_info, .. }, "$tagInfo") => tag_info.clone(),
        (Vars::Base { start, .. }, "$start") => start.clone(),
        (Vars::Base { base, .. }, "$base") => base.clone(),
        (Vars::BinaryStart { val, .. }, "$val") => val.clone(),
        (Vars::BinaryStart { dir_start, .. }, "$dirStart") => dir_start.clone(),
        (Vars::FixOffsets { value_ptr, .. }, "$valuePtr") => value_ptr.clone(),
        (Vars::FixOffsets { val_end, .. }, "$valEnd") => val_end.clone(),
        (Vars::FixOffsets { size, .. }, "$size") => size.clone(),
        (Vars::FixOffsets { tag_id, .. }, "$tagID") => tag_id.clone(),
        (Vars::FixOffsets { w_flag, .. }, "$wFlag") => w_flag.clone(),
        (Vars::ChangeBase { dir_start, .. }, "$dirStart") => dir_start.clone(),
        (Vars::ChangeBase { data_pos, .. }, "$dataPos") => data_pos.clone(),
        (vars, name) => panic!("no variable {name} in {vars:?}"),
    }
}

/// The recorded traces of the milestone-1 slice, from
/// `engine/tests/expr/record-goldens.sh`.
pub fn golden_dir() -> PathBuf {
    project_root().join(".cache/perl-differential/canon-all")
}

/// Every replayable record of every trace file, with its file name. Fails
/// unless the directory holds a complete recording of the current slice
/// list (see record-goldens.sh).
pub fn load_records(dir: &Path) -> Vec<(String, Value)> {
    let slice =
        std::fs::read_to_string(project_root().join("engine/tests/expr/canon-slice.txt")).unwrap();
    let complete = std::fs::read_to_string(dir.join("complete")).unwrap_or_else(|e| {
        panic!(
            "no complete recording in {} ({e}); run engine/tests/expr/record-goldens.sh",
            dir.display()
        )
    });
    assert_eq!(
        complete,
        slice,
        "{} was recorded from another slice list; run engine/tests/expr/record-goldens.sh",
        dir.display()
    );
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    assert_eq!(
        files.len(),
        slice.lines().count(),
        "one trace per slice file in {}",
        dir.display()
    );
    let mut out = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.is_empty(), "empty trace {}", f.display());
        for line in text.lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            if record_key(&v).is_some() {
                out.push((name.clone(), v));
            }
        }
    }
    out
}
