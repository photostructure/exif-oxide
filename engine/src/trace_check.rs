//! Test support: check the expression evaluator against a Perl trace while
//! the production engine reads a file.
//!
//! `crate::replay` answers evaluations from a trace, and
//! `engine/tests/expr_goldens.rs` runs recorded evaluations on a stand-in
//! reader. Here the engine reads the file as it does in production: the
//! evaluator, the hand ports and the subs they call all run on the real
//! reader. With a trace loaded, `reader::eval_string` and
//! `reader::call_code` hand each evaluation to [`begin`] before it runs and
//! to [`end`] after it, and `exiftool::found_tag` reports each call to
//! [`found_tag`].
//!
//! [`begin`] finds the trace record of the same site and text (or code
//! reference) whose inputs and reader members equal the engine's. [`end`]
//! compares what the evaluation did with that record: result, die, warnings,
//! the site's variables, the reader's members and the tags it found.
//!
//! Evaluations outside GetValue must come in Perl's order, one per record.
//! GetValue's (ValueConv, PrintConv, OTHER) may not: it gets a Composite
//! tag's required values with `foreach (keys %$val)`, and keeps some results
//! in `$$self{BOTH}`, so Perl's hash order decides which conversion runs
//! first and which runs twice. There, a used record that changed no reader
//! member is compared again when no unused one matches.
//!
//! PrintConv and ValueConv hash lookups evaluate no table code and are not
//! checked here, except the `OTHER` sub a lookup miss calls.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;

use crate::expr::{EvalSite, Vars};
use crate::perl::{PerlError, Scalar};
use crate::reader::{hget, ExifTool};
use crate::replay::{code_matches, named, site_name};

struct Record {
    json: Value,
    used: bool,
}

/// The state of one evaluation in progress.
struct Frame {
    /// The trace record it matched; `None` when none did.
    record: Option<usize>,
    /// The reader's members before it ran (see [`fingerprint`]).
    before: BTreeMap<Vec<u8>, Member>,
    warnings: Vec<String>,
    /// How many tags it has found.
    found: usize,
}

struct Check {
    records: Vec<Record>,
    blob_dir: PathBuf,
    blobs: RefCell<HashMap<String, Rc<Vec<u8>>>>,
    frames: Vec<Frame>,
    /// The `seq` of the last record matched outside GetValue.
    last_seq: Option<u64>,
    wrong: Vec<String>,
}

thread_local! {
    static CHECK: RefCell<Option<Check>> = const { RefCell::new(None) };
}

/// What [`finish`] reports about one read.
pub(crate) struct Checked {
    /// Every difference from Perl.
    pub wrong: Vec<String>,
    /// Table code (see [`record_key`]) with the number of records of it that
    /// were compared.
    pub items: BTreeMap<String, usize>,
    /// Evaluations Perl made that the engine didn't, except repeats.
    pub not_reached: Vec<String>,
}

/// Check this thread's evaluations against the trace records in `jsonl`,
/// with large byte strings in `blob_dir`.
pub(crate) fn start(jsonl: &str, blob_dir: &Path) {
    let records = jsonl
        .lines()
        .map(|l| serde_json::from_str(l).expect("trace record"))
        .filter(|r: &Value| r["conv_type"] != "hash")
        .map(|json| Record { json, used: false })
        .collect();
    CHECK.with(|c| {
        *c.borrow_mut() = Some(Check {
            records,
            blob_dir: blob_dir.to_path_buf(),
            blobs: RefCell::default(),
            frames: Vec::new(),
            last_seq: None,
            wrong: Vec::new(),
        })
    });
}

/// Stop checking.
pub(crate) fn finish() -> Checked {
    let check = CHECK
        .with(|c| c.borrow_mut().take())
        .expect("check started");
    let mut items: BTreeMap<String, usize> = BTreeMap::new();
    let mut not_reached = Vec::new();
    for r in &check.records {
        let key = record_key(&r.json);
        // (a repeat is compared through the record it repeats)
        if r.used || check.repeats_a_used_record(&r.json) {
            *items.entry(key).or_default() += 1;
        } else {
            not_reached.push(format!("seq {}: {key}", r.json["seq"]));
        }
    }
    Checked {
        wrong: check.wrong,
        items,
        not_reached,
    }
}

/// The identity of an evaluated piece of table code: its site, and its text
/// or code reference.
pub(crate) fn record_key(r: &Value) -> String {
    let what = match r["conv_type"].as_str().expect("conv_type") {
        "string" => r["expr"].to_string(),
        _ => format!(
            "{}@{}:{}",
            r["code"]["name"].as_str().expect("code name"),
            r["code"]["file"].as_str().expect("code file"),
            r["code"]["line"]
        ),
    };
    format!(
        "{} in {}: {what}",
        r["kind"].as_str().expect("kind"),
        r["site"].as_str().expect("site")
    )
}

/// An evaluation is about to run. `what` is the code reference name (`Ok`)
/// or the expression text (`Err`).
pub(crate) fn begin(et: &ExifTool, site: EvalSite, what: Result<&str, &[u8]>, vars: &Vars) {
    CHECK.with(|c| {
        if let Some(check) = c.borrow_mut().as_mut() {
            check.begin(et, site, what, vars);
        }
    });
}

/// The evaluation [`begin`] announced last has run.
pub(crate) fn end(et: &ExifTool, result: &Result<Scalar, PerlError>, vars: &Vars) {
    CHECK.with(|c| {
        if let Some(check) = c.borrow_mut().as_mut() {
            check.end(et, result, vars);
        }
    });
}

/// Table code raised a Perl warning.
pub(crate) fn warned(text: &[u8]) {
    CHECK.with(|c| {
        if let Some(check) = c.borrow_mut().as_mut() {
            // Perl's recorder chains its handlers, so an evaluation's record
            // has the warnings of the evaluations inside it too
            for frame in &mut check.frames {
                frame
                    .warnings
                    .push(String::from_utf8_lossy(text).into_owned());
            }
        }
    });
}

/// `FoundTag` was called with a tag information hash or a tag name.
pub(crate) fn found_tag(tag_info: &Scalar, value: &Scalar) {
    CHECK.with(|c| {
        if let Some(check) = c.borrow_mut().as_mut() {
            check.found_tag(tag_info, value);
        }
    });
}

impl Check {
    fn begin(&mut self, et: &ExifTool, site: EvalSite, what: Result<&str, &[u8]>, vars: &Vars) {
        let mine = named(vars);
        let same_code = |r: &Value| {
            r["site"] == site_name(site)
                && r["kind"] == site.kind()
                && match what {
                    Err(text) => self.same_value(&Scalar::Str(text.to_vec()), &r["expr"]),
                    Ok(code) => r["conv_type"] == "code" && code_matches(r, code),
                }
        };
        let same_inputs = |r: &Value| {
            r["inputs"]
                .as_object()
                .expect("inputs")
                .iter()
                .all(|(name, v)| {
                    let (_, value) = mine
                        .iter()
                        .find(|(n, _)| n == name)
                        .unwrap_or_else(|| panic!("{site:?} has no variable {name}"));
                    self.same_value(value, v)
                })
                && reads(r).all(|read| self.member_is(et, &read["path"], &read["value"]))
                && match (vars, r.get("tag")) {
                    (Vars::RawConv { tag_info, .. }, Some(tag)) => self.same_value(tag_info, tag),
                    _ => true,
                }
        };
        let matches = |r: &Value| same_code(r) && same_inputs(r);
        let record = self
            .records
            .iter()
            .position(|r| !r.used && matches(&r.json))
            .or_else(|| {
                self.records
                    .iter()
                    .position(|r| r.used && repeatable(&r.json) && matches(&r.json))
            });
        if record.is_none() {
            let what = match what {
                Ok(code) => code.to_owned(),
                Err(text) => String::from_utf8_lossy(text).into_owned(),
            };
            let perl: Vec<&Value> = self
                .records
                .iter()
                .filter(|r| !r.used && same_code(&r.json))
                .map(|r| &r.json)
                .take(3)
                .collect();
            self.wrong.push(format!(
                "{site:?} {what:?}: no record has these inputs: {}; unused records of it: {}",
                shorten(&format!("{mine:?}")),
                shorten(&format!("{perl:?}"))
            ));
        }
        if let Some(i) = record.filter(|_| site_name(site) != GET_VALUE) {
            let r = &self.records[i].json;
            let seq = r["seq"].as_u64().expect("seq");
            if self.last_seq.is_some_and(|last| seq < last) {
                let text = format!("seq {seq} {}: ran later than in Perl", record_key(r));
                self.wrong.push(text);
            }
            self.last_seq = Some(seq);
        }
        self.frames.push(Frame {
            record,
            before: fingerprint(et),
            warnings: Vec::new(),
            found: 0,
        });
    }

    fn end(&mut self, et: &ExifTool, result: &Result<Scalar, PerlError>, vars: &Vars) {
        let frame = self.frames.pop().expect("an evaluation is running");
        let Some(i) = frame.record else { return };
        if let Err(PerlError::Unsupported(_)) = result {
            // the whole request goes to real ExifTool
            return;
        }
        self.records[i].used = true;
        let r = &self.records[i].json;
        let wrong = self.differences(et, r, &frame, result, vars);
        if !wrong.is_empty() {
            let text = format!("seq {} {}: {}", r["seq"], record_key(r), wrong.join("; "));
            self.wrong.push(text);
        }
    }

    fn differences(
        &self,
        et: &ExifTool,
        r: &Value,
        frame: &Frame,
        result: &Result<Scalar, PerlError>,
        vars: &Vars,
    ) -> Vec<String> {
        let mut wrong = Vec::new();
        let perl_die = r.get("die").map(without_location);
        match (result, &perl_die) {
            (Err(PerlError::Die(m)), Some(p)) if m == p => {}
            (Err(e), p) => wrong.push(format!("died {e:?}, Perl {p:?}")),
            (Ok(_), Some(p)) => wrong.push(format!("returned, Perl died {p:?}")),
            (Ok(_), None) if r["context"] == "void" => {}
            (Ok(v), None) => {
                if !self.same_value(v, r.get("result").expect("result")) {
                    wrong.push(format!("result {v:?}, Perl {}", r["result"]));
                }
            }
        }
        let perl_warnings: Vec<String> = list(r, "warnings").map(without_location).collect();
        if frame.warnings != perl_warnings {
            wrong.push(format!(
                "warnings {:?}, Perl {perl_warnings:?}",
                frame.warnings
            ));
        }
        let after = named(vars);
        for (name, before) in r["inputs"].as_object().expect("inputs") {
            let expected = r
                .get("inputs_after")
                .and_then(|a| a.get(name))
                .unwrap_or(before);
            let (_, value) = after.iter().find(|(n, _)| n == name).expect("variable");
            if !self.same_value(value, expected) {
                wrong.push(format!("{name} after: {value:?}, Perl {expected}"));
            }
        }
        // the members the expression names
        let mut named_members = BTreeSet::new();
        for read in reads(r) {
            let path = &read["path"];
            let expected = changes(r)
                .find(|ch| ch.get("path") == Some(path))
                .map_or(&read["value"], |ch| &ch["after"]);
            if !self.member_is(et, path, expected) {
                wrong.push(format!("member {path} after is not Perl's {expected}"));
            }
            if path.as_array().expect("path").len() == 1 {
                named_members.insert(path[0].as_str().expect("member").as_bytes().to_vec());
            }
        }
        // the others, compared as the recorder compares them
        let mut perl_changes: BTreeMap<Vec<u8>, &Value> = changes(r)
            .filter_map(|ch| Some((ch.get("member")?.as_str()?.as_bytes().to_vec(), ch)))
            .collect();
        let now = fingerprint(et);
        for name in frame
            .before
            .keys()
            .chain(now.keys())
            .collect::<BTreeSet<_>>()
        {
            if named_members.contains(name) {
                continue;
            }
            let (b, a) = (frame.before.get(name), now.get(name));
            let shown = String::from_utf8_lossy(name);
            match perl_changes.remove(name) {
                None if same_member(b, a) => {}
                None => wrong.push(format!(
                    "changed member {shown}: {b:?} to {a:?}, Perl didn't"
                )),
                Some(ch) => {
                    if !self.member_entry_is(b, &ch["before"])
                        || !self.member_entry_is(a, &ch["after"])
                    {
                        wrong.push(format!("member {shown}: {b:?} to {a:?}, Perl {ch}"));
                    }
                }
            }
        }
        for ch in perl_changes.values() {
            wrong.push(format!("Perl changed a member the engine lacks: {ch}"));
        }
        let perl_found = list(r, "found_tags").count();
        if frame.found != perl_found {
            wrong.push(format!("found {} tags, Perl {perl_found}", frame.found));
        }
        wrong
    }

    fn found_tag(&mut self, tag_info: &Scalar, value: &Scalar) {
        // (Perl's recorder gives a tag to the innermost evaluation)
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        let n = frame.found;
        frame.found += 1;
        let Some(i) = frame.record else { return };
        let r = &self.records[i].json;
        // (one tag more than Perl found fails in `differences`)
        let Some(perl) = list(r, "found_tags").nth(n) else {
            return;
        };
        if !self.same_value(tag_info, &perl["tag"]) || !self.same_value(value, &perl["value"]) {
            let tag = match tag_info {
                Scalar::HashRef(_) => hget(tag_info, b"Name"),
                name => name.clone(),
            };
            let text = format!(
                "seq {} {}: found tag {tag:?} = {}, Perl {}",
                r["seq"],
                record_key(r),
                shorten(&format!("{value:?}")),
                shorten(&perl.to_string())
            );
            self.wrong.push(text);
        }
    }

    /// Whether `r` is a second record of a used one's evaluation, equal but
    /// for `seq`: Perl evaluated twice where the engine found the value in
    /// `$$self{BOTH}`.
    fn repeats_a_used_record(&self, r: &Value) -> bool {
        let without_seq = |r: &Value| {
            let mut r = r.clone();
            r.as_object_mut().expect("record object").remove("seq");
            r
        };
        repeatable(r)
            && self
                .records
                .iter()
                .any(|u| u.used && without_seq(&u.json) == without_seq(r))
    }

    /// Whether the reader member at `path` is the recorded value.
    fn member_is(&self, et: &ExifTool, path: &Value, value: &Value) -> bool {
        let mut path = path.as_array().expect("path").iter();
        let mut key = || path.next().map(|k| k.as_str().expect("key").as_bytes());
        let mut cur = et.members.get(key().expect("member")).cloned();
        while let Some(k) = key() {
            cur = match &cur {
                Some(Scalar::HashRef(h)) => h.borrow().get(k).cloned(),
                _ => None,
            };
        }
        match cur {
            None => value.get("absent").is_some(),
            Some(v) => self.same_value(&v, value),
        }
    }

    /// Whether a member's fingerprint is the recorder's (its `EntryJson`):
    /// a scalar's value, or a reference's type and element count.
    fn member_entry_is(&self, member: Option<&Member>, value: &Value) -> bool {
        match member {
            None => value.get("absent").is_some(),
            Some(Member::Value(v)) => self.same_value(v, value),
            Some(Member::Ref { kind, count, .. }) => {
                value["ref"] == *kind && value.get("count").and_then(Value::as_u64) == *count
            }
        }
    }

    /// Whether `v` is the recorded value (the value encoding in
    /// docs/guides/PERL-DIFFERENTIAL.md): the same type (undef, string,
    /// number, reference) and contents. An integral double equals the same
    /// integer, because the recorder encodes a double Perl has also cached as
    /// an integer as an integer; but only below 1e15, where Perl prints both
    /// the same (the rule of `same_value` in engine/tests/expr/support.rs).
    fn same_value(&self, v: &Scalar, perl: &Value) -> bool {
        let o = match perl {
            Value::Null => return !v.is_defined(),
            Value::String(s) => return matches!(v, Scalar::Str(b) if b == s.as_bytes()),
            Value::Object(o) => o,
            other => panic!("not a trace value: {other}"),
        };
        let (kind, inner) = o.iter().next().expect("a value encoding");
        assert_eq!(o.len(), 1, "value encoding not handled: {perl}");
        match (kind.as_str(), v) {
            ("bytes", Scalar::Str(b)) => {
                let hex = inner.as_str().expect("hex");
                hex.len() == 2 * b.len()
                    && b.iter()
                        .enumerate()
                        .all(|(i, x)| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16) == Ok(*x))
            }
            ("blob", Scalar::Str(b)) => {
                inner["length"].as_u64() == Some(b.len() as u64) && *self.blob(inner) == *b
            }
            ("iv" | "nv", Scalar::Int(_) | Scalar::UInt(_) | Scalar::Float(_)) => {
                let text = inner.as_str().expect("number text");
                let perl: f64 = text.parse().expect("number");
                let exact = |double: f64| double.fract() == 0.0 && double.abs() < 1e15;
                match (kind.as_str(), v) {
                    // (the recorder's `0 + $v` loses the sign of a zero)
                    ("nv", Scalar::Float(f)) => *f == perl || (f.is_nan() && perl.is_nan()),
                    ("nv", _) => exact(perl) && v.to_nv() == perl,
                    (_, Scalar::Float(f)) => exact(*f) && *f == perl,
                    _ => *v.to_bytes() == *text.as_bytes(),
                }
            }
            ("scalar_ref", Scalar::ScalarRef(r)) => self.same_value(&r.borrow(), inner),
            ("array", Scalar::ArrayRef(items)) => {
                let (items, perl) = (items.borrow(), inner.as_array().expect("array"));
                items.len() == perl.len()
                    && items.iter().zip(perl).all(|(a, b)| self.same_value(a, b))
            }
            ("hash", Scalar::HashRef(h)) => {
                let (h, pairs) = (h.borrow(), inner.as_array().expect("pairs"));
                h.len() == pairs.len()
                    && pairs.iter().all(|p| {
                        let key = p[0].as_str().expect("an ASCII string key");
                        h.get(key.as_bytes())
                            .is_some_and(|v| self.same_value(v, &p[1]))
                    })
            }
            ("tag_info", Scalar::HashRef(_)) => self.same_tag(v, inner),
            (
                "bytes" | "blob" | "iv" | "nv" | "scalar_ref" | "array" | "hash" | "tag_info"
                | "absent",
                _,
            ) => false,
            _ => panic!("value encoding not handled: {perl}"),
        }
    }

    /// Whether `v` is the tag information hash the recorder's `TagIdent`
    /// describes: table, tag ID, name, and position among the ID's
    /// conditional entries.
    fn same_tag(&self, v: &Scalar, perl: &Value) -> bool {
        let table = hget(v, b"Table");
        let id = hget(v, b"TagID");
        let mut mine = serde_json::Map::new();
        let mut set = |key: &str, value: &Scalar| {
            let text = String::from_utf8(value.to_bytes().into_owned()).expect("ASCII");
            mine.insert(key.to_owned(), Value::String(text));
        };
        set("name", &hget(v, b"Name"));
        if table.is_defined() {
            set("table", &hget(&table, b"TABLE_NAME"));
        }
        if id.is_defined() {
            set("id", &id);
            if let Scalar::ArrayRef(entries) = hget(&table, &id.to_bytes()) {
                let index = entries
                    .borrow()
                    .iter()
                    .position(|e| crate::reader::same_ref(e, v))
                    .expect("the tag is in its table");
                mine.insert("index".to_owned(), index.into());
            }
        }
        Value::Object(mine) == *perl
    }

    fn blob(&self, blob: &Value) -> Rc<Vec<u8>> {
        let sha = blob["sha256"].as_str().expect("sha256");
        self.blobs
            .borrow_mut()
            .entry(sha.to_owned())
            .or_insert_with(|| {
                let path = self.blob_dir.join(sha);
                Rc::new(std::fs::read(&path).unwrap_or_else(|e| panic!("blob {path:?}: {e}")))
            })
            .clone()
    }
}

const GET_VALUE: &str = "Image::ExifTool::GetValue";

/// Whether Perl's hash order can decide how often this evaluation runs: a
/// GetValue conversion that changed nothing in the reader.
fn repeatable(r: &Value) -> bool {
    r["site"] == GET_VALUE && changes(r).next().is_none()
}

/// The items of a record's optional list.
fn list<'r>(r: &'r Value, field: &str) -> impl Iterator<Item = &'r Value> {
    r.get(field).and_then(Value::as_array).into_iter().flatten()
}

fn reads(r: &Value) -> impl Iterator<Item = &Value> {
    list(r, "self_reads")
}

fn changes(r: &Value) -> impl Iterator<Item = &Value> {
    list(r, "self_changes")
}

/// A recorded warning or die message without Perl's `" at FILE line N.\n"`.
fn without_location(message: &Value) -> String {
    let message = message.as_str().expect("an ASCII message");
    match message.rsplit_once(" at ") {
        Some((text, location)) if location.contains(" line ") => text.to_owned(),
        _ => message.to_owned(),
    }
}

fn shorten(text: &str) -> String {
    let mut short: String = text.chars().take(600).collect();
    if short.len() < text.len() {
        short.push_str("...");
    }
    short
}

/// A top-level reader member, as the recorder's `Fingerprint` sees it: a
/// scalar's value, or a reference's address, type and element count (none
/// for a scalar or code reference).
#[derive(Debug)]
enum Member {
    Value(Scalar),
    Ref {
        referent: Scalar,
        kind: &'static str,
        count: Option<u64>,
    },
}

fn fingerprint(et: &ExifTool) -> BTreeMap<Vec<u8>, Member> {
    et.members
        .iter()
        .map(|(name, v)| {
            let count = match v {
                Scalar::HashRef(h) => Some(h.borrow().len() as u64),
                Scalar::ArrayRef(a) => Some(a.borrow().len() as u64),
                _ => None,
            };
            let member = match v.ref_type() {
                Some(kind) => Member::Ref {
                    referent: v.clone(),
                    kind,
                    count,
                },
                None => Member::Value(v.clone()),
            };
            (name.clone(), member)
        })
        .collect()
}

/// The recorder's `SameEntry`: whether a member is unchanged.
fn same_member(before: Option<&Member>, after: Option<&Member>) -> bool {
    match (before, after) {
        (None, None) => true,
        (Some(Member::Value(b)), Some(Member::Value(a))) => crate::perl_oracle::same_value(b, a),
        (
            Some(Member::Ref {
                referent: b,
                count: bc,
                ..
            }),
            Some(Member::Ref {
                referent: a,
                count: ac,
                ..
            }),
        ) => crate::reader::same_ref(b, a) && bc == ac,
        _ => false,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use super::*;
    use crate::replay::tests::{perl_run, repo, scratch_copy, settle_access_time, tempdir, ALL};

    /// What one checked read of a file gave.
    struct Read {
        /// The Unsupported cause, when real ExifTool answers the file.
        unsupported: Option<String>,
        checked: Checked,
    }

    /// Read `file` with vendored ExifTool under the trace recorder, then with
    /// the production engine, checking each evaluation.
    fn read(file: &Path) -> Read {
        read_with(file, |trace| trace)
    }

    /// [`read`] against the trace that `alter` makes of Perl's. The engine
    /// runs on a new thread, because its tag tables and loaded modules are
    /// per thread and the Perl process starts with fresh ones.
    fn read_with(file: &Path, alter: impl Fn(String) -> String) -> Read {
        settle_access_time(file);
        let scratch = tempdir::Dir::new();
        let (perl_stdout, perl_status, trace, blobs) = perl_run(file, scratch.path(), &ALL);
        let trace = alter(trace);
        let mut argv: Vec<Vec<u8>> = ALL.iter().map(|a| a.as_bytes().to_vec()).collect();
        argv.push(file.to_str().expect("path").as_bytes().to_vec());
        let (result, mut checked) = std::thread::spawn(move || {
            start(&trace, &blobs);
            let argv: Vec<&[u8]> = argv.iter().map(Vec::as_slice).collect();
            (crate::json::exiftool_main(&argv), finish())
        })
        .join()
        .unwrap_or_else(|_| panic!("reading {file:?} panicked"));
        let unsupported = match result {
            Err(PerlError::Unsupported(why)) => Some(why),
            Err(e) => panic!("reading {file:?} died: {e}"),
            Ok(out) => {
                if out.stdout != perl_stdout || out.exit_status != perl_status {
                    checked.wrong.push("stdout or exit status differs".into());
                }
                let not_reached = checked.not_reached.iter();
                checked
                    .wrong
                    .extend(not_reached.map(|n| format!("the engine didn't evaluate {n}")));
                None
            }
        };
        Read {
            unsupported,
            checked,
        }
    }

    /// Require a native read of `file` whose every evaluation, the tags it
    /// finds included, matches vendored ExifTool's.
    pub(crate) fn check_file(file: &Path) {
        let read = read(file);
        let name = file.display();
        assert_eq!(read.unsupported, None, "{name}");
        assert!(
            read.checked.wrong.is_empty(),
            "{name}: {:#?}",
            read.checked.wrong
        );
    }

    /// Milestone 1 item 3: the production engine reads each file of the
    /// milestone-1 slice (engine/tests/expr/canon-slice.txt) natively, and
    /// evaluates every table string and code reference vendored ExifTool
    /// does, with the same effect.
    #[test]
    #[ignore = "needs the second corpus in ~/src/test-images"]
    fn canon_slice_evaluations_match_perl() {
        let slice = std::fs::read_to_string(repo().join("engine/tests/expr/canon-slice.txt"))
            .expect("canon-slice.txt");
        // (where engine/tests/expr/record-goldens.sh looks for it)
        let corpus2 = std::env::var("TEST_IMAGES2").unwrap_or_else(|_| {
            format!("{}/src/test-images", std::env::var("HOME").expect("HOME"))
        });
        let files: Vec<PathBuf> = slice
            .lines()
            .map(|line| {
                let (_, path) = line.split_once("  ").expect("hash and path");
                match path.strip_prefix("@test-images2/") {
                    Some(rel) => Path::new(&corpus2).join(rel),
                    None => repo().join(path),
                }
            })
            .collect();
        let next = AtomicUsize::new(0);
        let reads = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let read = read(file);
                        reads.lock().expect("reads").push((file, read));
                    }
                });
            }
        });
        let reads = reads.into_inner().expect("reads");
        let mut items: BTreeMap<&str, usize> = BTreeMap::new();
        let mut wrong = Vec::new();
        for (file, read) in &reads {
            for (key, compared) in &read.checked.items {
                *items.entry(key).or_default() += compared;
            }
            let unsupported = read.unsupported.iter().map(|w| format!("Unsupported: {w}"));
            // (on a native read, a record not compared is one of `wrong`)
            for w in read.checked.wrong.iter().cloned().chain(unsupported) {
                wrong.push(format!("{}: {w}", file.display()));
            }
        }
        println!(
            "{} files; {} items and {} records compared with Perl",
            reads.len(),
            items.len(),
            items.values().sum::<usize>(),
        );
        assert!(
            wrong.is_empty(),
            "{} differences from Perl:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    /// An integer and a double are equal only when Perl prints them the same
    /// and `==` finds them equal. `perl -e 'print 1234567890123456.0, " ",
    /// 1e16'` prints `1.23456789012346e+15 1e+16`, not those integers'
    /// digits; `perl -e 'print 5.000000000000001, " ", (0.1+0.2)*10'` prints
    /// `5 3`, but neither is `==` to that integer.
    #[test]
    fn an_integer_and_a_double_are_equal_only_when_exact() {
        start("", Path::new("/nonexistent"));
        for (value, perl, equal) in [
            (Scalar::Int(5), serde_json::json!({"nv": "5"}), true),
            (Scalar::Float(5.0), serde_json::json!({"iv": "5"}), true),
            (Scalar::Float(0.1), serde_json::json!({"nv": "0.1"}), true),
            (
                Scalar::Int(1234567890123456),
                serde_json::json!({"nv": "1234567890123456"}),
                false,
            ),
            (
                Scalar::Float(1e16),
                serde_json::json!({"iv": "10000000000000000"}),
                false,
            ),
            (
                Scalar::Int(3),
                serde_json::json!({"nv": "3.0000000000000004"}),
                false,
            ),
            (
                Scalar::Float(5.000000000000001),
                serde_json::json!({"iv": "5"}),
                false,
            ),
            (Scalar::from("5"), serde_json::json!({"iv": "5"}), false),
            (Scalar::Int(5), serde_json::json!("5"), false),
        ] {
            let same = CHECK.with(|c| {
                let c = c.borrow();
                c.as_ref().expect("check started").same_value(&value, &perl)
            });
            assert_eq!(same, equal, "{value:?} against {perl}");
        }
        finish();
    }

    /// A trace that differs from the read in one field of one record is
    /// reported. The record is the RawConv `$$self{Make} = $val`, which has a
    /// value, a result and a changed reader member.
    #[test]
    fn a_record_that_differs_is_reported() {
        type Alter = fn(&mut Value);
        let cases: [(Alter, &str); 10] = [
            (|r| r["result"] = "x".into(), "result Str"),
            (
                |r| r["die"] = "oops at (eval 1) line 1.\n".into(),
                "Perl died \"oops\"",
            ),
            (
                |r| r["warnings"] = serde_json::json!(["oops at (eval 1) line 1.\n"]),
                "warnings [], Perl [\"oops\"]",
            ),
            (
                |r| r["inputs_after"] = serde_json::json!({"$val": "x"}),
                "$val after",
            ),
            (
                |r| r["self_changes"] = serde_json::json!([]),
                "member [\"Make\"] after is not Perl's",
            ),
            (
                |r| {
                    // as if the text didn't name the member
                    let r = r.as_object_mut().expect("record object");
                    r.remove("self_reads");
                    r.remove("self_changes");
                },
                "changed member Make",
            ),
            (
                |r| r["found_tags"] = serde_json::json!([{"tag": "Warning", "value": "x"}]),
                "found 0 tags, Perl 1",
            ),
            (|r| r["seq"] = 1_000_000.into(), "ran later than in Perl"),
            (
                |r| r["inputs"]["$val"] = "x".into(),
                "no record has these inputs",
            ),
            (
                |r| r["inputs"]["$val"] = "x".into(),
                "the engine didn't evaluate",
            ),
        ];
        let file = repo().join("third-party/exiftool/t/images/Canon.jpg");
        for (alter, expected) in cases {
            let read = read_with(&file, |trace| {
                let mut altered = 0;
                let lines: Vec<String> = trace
                    .lines()
                    .map(|line| {
                        let mut r: Value = serde_json::from_str(line).expect("record");
                        if r["kind"] == "RawConv" && r["tag"]["tag_info"]["name"] == "Make" {
                            alter(&mut r);
                            altered += 1;
                        }
                        r.to_string()
                    })
                    .collect();
                assert_eq!(altered, 1);
                lines.join("\n")
            });
            assert!(
                read.checked.wrong.iter().any(|w| w.contains(expected)),
                "{expected}: {:#?}",
                read.checked.wrong
            );
        }
    }

    /// t/images/Canon.jpg with its MakerNote's first bytes replaced by the
    /// Nikon signature: both sides pick `MakerNoteNikon`.
    #[test]
    fn a_nikon_maker_note_in_a_canon_file_reads_as_nikon() {
        let src = repo().join("third-party/exiftool/t/images/Canon.jpg");
        let (_dir, file) = scratch_copy(&src);
        let mut data = std::fs::read(&file).expect("copy");
        // the MakerNote: an IFD of 26 entries, the first one CanonCameraSettings
        let maker_note = data
            .windows(8)
            .position(|w| w == b"\x1a\0\x01\0\x03\0\x2e\0")
            .expect("the Canon MakerNote");
        data[maker_note..maker_note + 10].copy_from_slice(b"Nikon\0\x02\x10\0\0");
        std::fs::write(&file, data).expect("write");
        check_file(&file);
    }
}
