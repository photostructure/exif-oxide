//! Runs ported ExifTool subs (the registry's helpers and named code
//! references) against the subs themselves through
//! tools/perl-differential/call-harness.pl, and compares the result, die,
//! warnings and reader changes.
//!
//! A case names the Perl sub and its arguments in the harness's value
//! encoding (docs/guides/PERL-DIFFERENTIAL.md); for a sub that takes the
//! ExifTool object first, the first argument is `{"object":
//! "Image::ExifTool"}`, and the Rust port gets the rest. Both readers start
//! with ExifTool's default options plus the case's `options`, and the case's
//! `members`. The defaults are engine/tests/data/expr/options-default.json,
//! written from the project root by:
//!
//! ```text
//! perl -I third-party/exiftool/lib -I tools/perl-differential/lib -MImage::ExifTool \
//!   -MExifOxide::PerlTrace -e 'my $o = Image::ExifTool->new->{OPTIONS}; print "{" .
//!   join(",", map { ExifOxide::PerlTrace::EncodeString($_) . ":" .
//!   ExifOxide::PerlTrace::Encode($$o{$_}) } sort keys %$o) . "}\n"' \
//!   > engine/tests/data/expr/options-default.json
//! ```

#![allow(dead_code)]

use std::path::Path;
use std::process::Command;

use exif_oxide_engine::expr::{self, registry, EvalEnv, EvalSite, Vars};
use exif_oxide_engine::perl::{PerlError, PerlHash, Scalar};
use exif_oxide_engine::tables::CodeRef;
use serde_json::{json, Value};

use super::support::{decode, perl_lines, project_root, same_value, strip_location, TestReader};

/// One call of a ported sub.
pub struct HarnessCase {
    /// The fully qualified Perl sub name.
    pub sub: &'static str,
    /// The arguments, a JSON array in the harness's encoding.
    pub args: Value,
    /// Options set on the reader (`{"DateFormat": "%Y"}`).
    pub options: Value,
    /// Reader members (`{"Make": "Canon"}`).
    pub members: Value,
}

pub fn case(sub: &'static str, args: Value) -> HarnessCase {
    HarnessCase {
        sub,
        args,
        options: json!({}),
        members: json!({}),
    }
}

fn default_options(extra: &Value) -> Scalar {
    let path = project_root().join("engine/tests/data/expr/options-default.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut h = PerlHash::new();
    for (k, val) in v.as_object().unwrap() {
        // TextOut (a file handle) has no Rust value; TestReader::option
        // panics if a port reads it
        if let Ok(value) = decode(val, Path::new("/nonexistent")) {
            h.insert(k.as_bytes().to_vec(), value);
        }
    }
    for (k, val) in extra.as_object().unwrap() {
        h.insert(
            k.as_bytes().to_vec(),
            decode(val, Path::new("/nonexistent")).unwrap(),
        );
    }
    Scalar::new_hash(h)
}

fn module_of(sub: &str) -> String {
    sub.rsplit_once("::").unwrap().0.to_string()
}

/// Send requests to call-harness.pl and return its responses, in order.
pub fn perl_call(requests: &[Value]) -> Vec<Value> {
    let mut cmd = Command::new("perl");
    cmd.arg(project_root().join("tools/perl-differential/call-harness.pl"));
    perl_lines(
        cmd,
        "call-harness.pl",
        requests.iter().map(Value::to_string).collect(),
    )
    .iter()
    .map(|l| serde_json::from_str(l).expect("call-harness.pl reply"))
    .collect()
}

/// Run every case through Perl and through the port; returns one line per
/// difference, and counts the cases the port answered Unsupported.
pub fn check(cases: &[HarnessCase]) -> (Vec<String>, usize) {
    let requests: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({
                "id": i,
                "sub": c.sub,
                "args": c.args,
                "options": c.options,
                "members": c.members,
                "require": [module_of(c.sub)],
            })
        })
        .collect();
    let responses = perl_call(&requests);
    let mut failures = Vec::new();
    let mut unsupported = 0;
    for (c, resp) in cases.iter().zip(&responses) {
        assert!(
            resp.get("error").is_none(),
            "bad harness request for {}: {resp}",
            c.sub
        );
        match run_port(c, resp) {
            Ok(None) => {}
            Ok(Some(why)) => failures.push(format!("{} {}: {why}", c.sub, c.args)),
            Err(PerlError::Unsupported(_)) => unsupported += 1,
            Err(e) => failures.push(format!("{} {}: {e:?}", c.sub, c.args)),
        }
    }
    (failures, unsupported)
}

/// `Ok(None)`: same as Perl; `Ok(Some(why))`: differs.
fn run_port(c: &HarnessCase, resp: &Value) -> Result<Option<String>, PerlError> {
    let (port, takes_reader) = match registry::helper(c.sub) {
        Some(helper) => (helper.port, helper.takes_reader),
        None => {
            let code = registry::code_port(&CodeRef::Named(c.sub.into()))
                .unwrap_or_else(|| panic!("{} has no port", c.sub));
            (code.port, false)
        }
    };
    let blobs = Path::new("/nonexistent");
    let mut args = Vec::new();
    for (i, a) in c.args.as_array().unwrap().iter().enumerate() {
        let is_reader = a == &json!({"object": "Image::ExifTool"});
        if i == 0 && takes_reader {
            assert!(is_reader, "{} takes the reader first", c.sub);
        }
        // (a code reference gets it second)
        if is_reader {
            continue;
        }
        args.push(decode(a, blobs).expect("decodable argument"));
    }
    let mut reader = TestReader::new(default_options(&c.options));
    reader.all_recorded = true;
    for (name, v) in c.members.as_object().unwrap() {
        reader.seed(&[name.as_bytes().to_vec()], Some(decode(v, blobs).unwrap()));
    }
    let mut env = EvalEnv {
        reader: &mut reader,
        vars: Vars::SelfOnly,
    };
    let result = expr::at_site(EvalSite::PrintConv, || port(&mut env, &args));
    drop(env);
    let mut why = Vec::new();
    match (&result, resp.get("die")) {
        (Err(PerlError::Unsupported(_)), _) => return result.map(|_| None),
        (Err(PerlError::Die(m)), Some(d)) if *m == strip_location(d.as_str().unwrap()) => {}
        (Err(PerlError::Die(m)), d) => why.push(format!("died {m:?}, Perl {d:?}")),
        (Ok(v), None) => {
            let expected = decode(&resp["result"], blobs).expect("decodable result");
            if !same_value(v, &expected) {
                why.push(format!("result {v:?}, Perl {expected:?}"));
            }
        }
        (Ok(v), Some(d)) => why.push(format!("returned {v:?}, Perl died {d}")),
    }
    let perl_warnings: Vec<String> = resp["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| strip_location(w.as_str().unwrap()))
        .collect();
    if perl_warnings != reader.warnings {
        why.push(format!(
            "warnings {:?}, Perl {perl_warnings:?}",
            reader.warnings
        ));
    }
    let changed: Vec<String> = resp["reader_changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ch| ch["member"].as_str().unwrap().to_string())
        .collect();
    for ch in resp["reader_changes"].as_array().unwrap() {
        let name = ch["member"].as_str().unwrap();
        let after = &ch["after"];
        let actual = reader.get(&[name.as_bytes().to_vec()]);
        match (after.get("absent"), actual) {
            (Some(_), None) => {}
            (None, Some(a)) => match decode(after, blobs) {
                Ok(expected) if same_value(&a, &expected) => {}
                other => why.push(format!("member {name}: {a:?}, Perl {other:?}")),
            },
            (_, a) => why.push(format!("member {name}: {a:?}, Perl {after}")),
        }
    }
    for w in &reader.written {
        let w = String::from_utf8_lossy(w).into_owned();
        if !changed.contains(&w) {
            why.push(format!("wrote member {w}, Perl didn't change it"));
        }
    }
    if !resp["args_after"].as_array().unwrap().is_empty() {
        why.push(format!(
            "Perl changed its arguments: {}",
            resp["args_after"]
        ));
    }
    Ok((!why.is_empty()).then(|| why.join("; ")))
}
