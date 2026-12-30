//! Test support: answer expression evaluations from a Perl trace.
//!
//! `tools/perl-differential/record-trace.pl` records every expression and
//! code reference vendored ExifTool evaluates while it reads a file, with the
//! inputs it saw and the result it got. With a trace loaded here, the ported
//! subs run on a file without the expression evaluator (task T4): each
//! evaluation they ask for must match a trace record of the same site, kind,
//! text (or code location), inputs and reader reads, and gets that record's
//! result, input changes and reader-member changes. An unused record is
//! taken first; a used one answers again only when it changed no reader
//! member, because whether a conversion is computed or found in
//! `$$self{BOTH}` depends on Perl's hash order. So a repeated evaluation
//! passes silently, while a request no record matches fails the test, and
//! the tests also require every record to be used (an unused record that
//! repeats a used one counts as used, the same hash-order effect the other
//! way round): the ports evaluate what Perl evaluates, with the values Perl
//! had.

use std::cell::RefCell;

use serde_json::Value;

use crate::expr::{EvalSite, Vars};
use crate::perl::{PerlError, PerlHash, Scalar};
use crate::reader::{Evaluated, ExifTool};

pub(crate) struct Replay {
    records: Vec<(Value, bool)>,
}

thread_local! {
    /// The directory holding the trace's blobs (`TRACE.blobs`).
    static BLOBS: RefCell<std::path::PathBuf> = const { RefCell::new(std::path::PathBuf::new()) };
}

thread_local! {
    static REPLAY: RefCell<Option<Replay>> = const { RefCell::new(None) };
}

/// Answer this thread's evaluations from the trace records in `jsonl`,
/// with large byte strings in `blobs`.
pub(crate) fn start(jsonl: &str, blobs: &std::path::Path) {
    BLOBS.with(|b| *b.borrow_mut() = blobs.to_path_buf());
    let records = jsonl
        .lines()
        .map(|l| (serde_json::from_str(l).expect("trace record"), false))
        .collect();
    REPLAY.with(|r| *r.borrow_mut() = Some(Replay { records }));
}

/// Stop replaying; the records no evaluation used (hash lookups excluded).
/// An unused record that repeats a used one (the same site, kind, text or
/// code, inputs and reader reads, and no reader change) is not counted: it
/// is the other side of the reuse rule in [`eval`], an evaluation Perl did
/// twice where the port found the value in `$$self{BOTH}`.
pub(crate) fn finish() -> Vec<Value> {
    let replay = REPLAY
        .with(|r| r.borrow_mut().take())
        .expect("replay started");
    let identity = |r: &Value| {
        let mut r = r.clone();
        let o = r.as_object_mut().expect("record object");
        for k in ["seq", "result", "warnings"] {
            o.remove(k);
        }
        r
    };
    let used: Vec<Value> = replay
        .records
        .iter()
        .filter(|(r, used)| *used && r.get("self_changes").is_none())
        .map(|(r, _)| identity(r))
        .collect();
    replay
        .records
        .into_iter()
        .filter(|(r, u)| !u && r["conv_type"] != "hash")
        .filter(|(r, _)| r.get("self_changes").is_some() || !used.contains(&identity(r)))
        .map(|(r, _)| r)
        .collect()
}

pub(crate) fn active() -> bool {
    REPLAY.with(|r| r.borrow().is_some())
}

pub(crate) fn site_name(site: EvalSite) -> &'static str {
    use EvalSite::*;
    match site {
        ValueConv | PrintConv | Other => "Image::ExifTool::GetValue",
        Condition => "Image::ExifTool::GetTagInfo",
        HandleTagRawConv | HandleTagStart => "Image::ExifTool::HandleTag",
        FoundTagRawConv => "Image::ExifTool::FoundTag",
        BinaryFormatSize | BinaryHook | BinaryBase | BinaryStart | BinaryIsOffset => {
            "Image::ExifTool::ProcessBinaryData"
        }
        ExifFixOffsets | ExifChangeBase | ExifStart | ExifBase | ExifOffsetPt | ExifValidate
        | ExifIsOffset | ExifWrongBase => "Image::ExifTool::Exif::ProcessExif",
        MakerNotesStart | MakerNotesBase | MakerNotesOffsetPt => {
            "Image::ExifTool::MakerNotes::LocateIFD"
        }
        CanonSerialFormat => "Image::ExifTool::Canon::ProcessSerialData",
        IccValidate => "Image::ExifTool::ICC_Profile::ProcessICC_Profile",
        RiffBase => "Image::ExifTool::RIFF::ProcessChunks",
        CanonRawValidate => "Image::ExifTool::CanonRaw::ProcessCanonRaw",
        Jpeg2000Start => "Image::ExifTool::Jpeg2000::ProcessJpeg2000Box",
    }
}

/// The site variables by their Perl spelling, as the trace records them.
pub(crate) fn named(vars: &Vars) -> Vec<(&'static str, Scalar)> {
    let arr = |v: &Vec<Scalar>| Scalar::new_array(v.clone());
    match vars {
        Vars::Conv {
            val,
            val_list,
            prt,
            raw,
            tag: _, // (not in the trace)
        } => {
            vec![
                ("$val", val.clone()),
                ("@val", arr(val_list)),
                ("@prt", arr(prt)),
                ("@raw", arr(raw)),
            ]
        }
        Vars::Other { val, .. } => vec![("$val", val.clone())],
        Vars::Condition {
            val_pt,
            format,
            count,
        } => {
            vec![
                ("$valPt", val_pt.clone()),
                ("$format", format.clone()),
                ("$count", count.clone()),
            ]
        }
        Vars::RawConv {
            val,
            tag,
            priority,
            grps,
            val_list,
            ..
        } => vec![
            ("$val", val.clone()),
            ("$tag", tag.clone()),
            ("$priority", priority.clone()),
            ("@grps", arr(grps)),
            ("@val", arr(val_list)),
        ],
        Vars::ValuePtr { value_ptr } => vec![("$valuePtr", value_ptr.clone())],
        Vars::ExifStart { value_ptr, val } => {
            vec![("$valuePtr", value_ptr.clone()), ("$val", val.clone())]
        }
        Vars::Base { start, base } => vec![("$start", start.clone()), ("$base", base.clone())],
        Vars::FormatSize {
            val,
            size,
            var_size,
        } => {
            vec![
                ("%val", val.clone()),
                ("$size", size.clone()),
                ("$varSize", var_size.clone()),
            ]
        }
        Vars::Hook {
            format,
            var_size,
            size,
            data_pt,
            pos,
        } => vec![
            ("$format", format.clone()),
            ("$varSize", var_size.clone()),
            ("$size", size.clone()),
            ("$dataPt", data_pt.clone()),
            ("$pos", pos.clone()),
        ],
        Vars::BinaryStart { val, dir_start } => {
            vec![("$val", val.clone()), ("$dirStart", dir_start.clone())]
        }
        Vars::IsOffset { val } => vec![("$val", val.clone())],
        Vars::FixOffsets {
            value_ptr,
            val_end,
            size,
            tag_id,
            w_flag,
        } => vec![
            ("$valuePtr", value_ptr.clone()),
            ("$valEnd", val_end.clone()),
            ("$size", size.clone()),
            ("$tagID", tag_id.clone()),
            ("$wFlag", w_flag.clone()),
        ],
        Vars::ChangeBase {
            dir_start,
            data_pos,
        } => {
            vec![
                ("$dirStart", dir_start.clone()),
                ("$dataPos", data_pos.clone()),
            ]
        }
        Vars::Validate {
            val,
            dir_data,
            subdir_start,
            size,
        } => vec![
            ("$val", val.clone()),
            ("$dirData", dir_data.clone()),
            ("$subdirStart", subdir_start.clone()),
            ("$size", size.clone()),
        ],
        Vars::SerialFormat { val, size } => vec![("%val", val.clone()), ("$size", size.clone())],
        Vars::IccValidate { type_ } => vec![("$type", type_.clone())],
        Vars::RiffBase { start } => vec![("$start", start.clone())],
        Vars::CanonRawValidate {
            dir_data,
            subdir_start,
            size,
        } => vec![
            ("$dirData", dir_data.clone()),
            ("$subdirStart", subdir_start.clone()),
            ("$size", size.clone()),
        ],
        Vars::Jpeg2000Start { value_ptr, data_pt } => vec![
            ("$valuePtr", value_ptr.clone()),
            ("$dataPt", data_pt.clone()),
        ],
        Vars::SelfOnly => vec![],
    }
}

/// Write a changed variable back into the site variables.
fn set_named(vars: &mut Vars, name: &str, value: Scalar) {
    let list = |v: Scalar| crate::reader::aitems(&v);
    match (&mut *vars, name) {
        (Vars::Conv { val_list, .. }, "@val") | (Vars::RawConv { val_list, .. }, "@val") => {
            *val_list = list(value);
            return;
        }
        (Vars::Conv { prt, .. }, "@prt") => {
            *prt = list(value);
            return;
        }
        (Vars::Conv { raw, .. }, "@raw") => {
            *raw = list(value);
            return;
        }
        (Vars::RawConv { grps, .. }, "@grps") => {
            *grps = list(value);
            return;
        }
        _ => {}
    }
    let slot: &mut Scalar = match (vars, name) {
        (Vars::Conv { val, .. }, "$val") => val,
        (Vars::RawConv { val, .. }, "$val") => val,
        (Vars::RawConv { tag, .. }, "$tag") => tag,
        (Vars::RawConv { priority, .. }, "$priority") => priority,
        (Vars::Hook { format, .. }, "$format") => format,
        (Vars::Hook { var_size, .. }, "$varSize") => var_size,
        (Vars::Hook { size, .. }, "$size") => size,
        (Vars::FixOffsets { value_ptr, .. }, "$valuePtr") => value_ptr,
        (Vars::FixOffsets { w_flag, .. }, "$wFlag") => w_flag,
        (Vars::IsOffset { val }, "$val") => val,
        (Vars::ExifStart { val, .. }, "$val") => val,
        (Vars::BinaryStart { val, .. }, "$val") => val,
        (Vars::Validate { val, .. }, "$val") => val,
        (v, n) => panic!("replay: trace changed {n}, which {v:?} cannot take back"),
    };
    *slot = value;
}

/// A trace value as a Perl value (see the value encoding in
/// docs/guides/PERL-DIFFERENTIAL.md).
pub(crate) fn decode(v: &Value) -> Scalar {
    match v {
        Value::Null => Scalar::Undef,
        Value::String(s) => Scalar::Str(s.as_bytes().to_vec()),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Scalar::Int(i),
            None => Scalar::Float(n.as_f64().expect("number")),
        },
        Value::Object(o) => {
            if let Some(s) = o.get("str") {
                return decode(s);
            }
            if let Some(Value::String(i)) = o.get("iv") {
                return match i.parse::<i64>() {
                    Ok(i) => Scalar::Int(i),
                    Err(_) => Scalar::from_uv(i.parse().expect("integer")),
                };
            }
            if let Some(Value::String(f)) = o.get("nv") {
                return Scalar::Float(f.parse().expect("double"));
            }
            if let Some(Value::String(c)) = o.get("chars") {
                return Scalar::Str(c.as_bytes().to_vec());
            }
            if let Some(Value::String(h)) = o.get("bytes") {
                let bytes = (0..h.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
                    .collect();
                return Scalar::Str(bytes);
            }
            if let Some(Value::String(sha)) = o.get("blob").map(|b| &b["sha256"]) {
                let path = BLOBS.with(|b| b.borrow().join(sha));
                return Scalar::Str(
                    std::fs::read(&path).unwrap_or_else(|e| panic!("blob {path:?}: {e}")),
                );
            }
            if let Some(r) = o.get("scalar_ref") {
                return Scalar::new_scalar_ref(decode(r));
            }
            if let Some(Value::Array(items)) = o.get("array") {
                return Scalar::new_array(items.iter().map(decode).collect());
            }
            if let Some(Value::Array(pairs)) = o.get("hash") {
                let mut h = PerlHash::new();
                for p in pairs {
                    h.insert(decode(&p[0]).to_bytes().into_owned(), decode(&p[1]));
                }
                return Scalar::new_hash(h);
            }
            if let Some(code) = o.get("code") {
                return Scalar::CodeRef(code["name"].as_str().expect("code name").into());
            }
            panic!("replay: value {v} is not decoded")
        }
        other => panic!("replay: value {other} is not decoded"),
    }
}

/// Perl-level equality of two values: same definedness, same string form,
/// and for references the same contents.
fn same(a: &Scalar, b: &Scalar) -> bool {
    match (a, b) {
        (Scalar::ArrayRef(x), Scalar::ArrayRef(y)) => {
            let (x, y) = (x.borrow(), y.borrow());
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(a, b)| same(a, b))
        }
        (Scalar::HashRef(x), Scalar::HashRef(y)) => {
            let (x, y) = (x.borrow(), y.borrow());
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        (Scalar::ScalarRef(x), Scalar::ScalarRef(y)) => same(&x.borrow(), &y.borrow()),
        (Scalar::CodeRef(_), _) | (_, Scalar::CodeRef(_)) => true,
        _ => {
            a.is_defined() == b.is_defined()
                && a.ref_type() == b.ref_type()
                && a.to_bytes() == b.to_bytes()
        }
    }
}

fn inputs_match(record: &Value, vars: &[(&'static str, Scalar)]) -> bool {
    let Some(inputs) = record["inputs"].as_object() else {
        return true;
    };
    inputs.iter().all(|(name, v)| {
        vars.iter()
            .find(|(n, _)| n == name)
            .is_some_and(|(_, mine)| same(mine, &decode(v)))
    })
}

/// Whether the reader members the expression reads (`self_reads`) hold
/// what they held in Perl: an absent member must be absent, a tag
/// information hash must be one with the same name, anything else must be
/// the same value. Members read through a computed subscript (`dynamic`)
/// aren't compared.
fn reads_match(record: &Value, et: &ExifTool) -> bool {
    record["self_reads"]
        .as_array()
        .into_iter()
        .flatten()
        .all(|read| {
            if read.get("dynamic").is_some() {
                return true;
            }
            let path = read["path"].as_array().expect("path");
            let mut cur = et
                .members
                .get(path[0].as_str().expect("member").as_bytes())
                .cloned();
            for key in &path[1..] {
                cur = cur.and_then(|c| match &c {
                    Scalar::HashRef(h) => h
                        .borrow()
                        .get(key.as_str().expect("key").as_bytes())
                        .cloned(),
                    _ => None,
                });
            }
            let value = &read["value"];
            if value.get("absent").is_some() {
                return cur.is_none();
            }
            let mine = cur.unwrap_or_default();
            if let Some(info) = value.get("tag_info") {
                let name = crate::reader::hget(&mine, b"Name");
                return matches!(mine, Scalar::HashRef(_))
                    && info["name"].as_str().map(str::as_bytes) == Some(&name.to_bytes());
            }
            same(&mine, &decode(value))
        })
}

/// A traced result that is a reference holding what one of the site's
/// variables holds is taken to be that variable's reference (an expression
/// returning `$val` itself), as Perl hands back the same hash or array; the
/// trace records only the contents.
fn same_reference(result: Scalar, vars: &Vars) -> Scalar {
    if result.ref_type().is_none() {
        return result;
    }
    named(vars)
        .into_iter()
        .map(|(_, v)| v)
        .find(|v| v.ref_type() == result.ref_type() && same(v, &result))
        .unwrap_or(result)
}

/// The anonymous-sub or named-sub identity a trace record's `code` has, as
/// the extracted tables name it.
pub(crate) fn code_matches(record: &Value, code: &str) -> bool {
    let c = &record["code"];
    match crate::reader::code_ref_of(code) {
        crate::tables::CodeRef::Named(name) => c["name"] == *name,
        crate::tables::CodeRef::Anon { file, line } => {
            c["file"]
                .as_str()
                .is_some_and(|f| f.strip_prefix("lib/").unwrap_or(f) == &*file)
                && c["line"].as_u64() == Some(u64::from(line))
        }
    }
}

/// Answer one evaluation from the trace. `what` is the code reference name
/// (`Ok`) or the expression text (`Err`).
pub(crate) fn eval(
    et: &mut ExifTool,
    site: EvalSite,
    what: Result<&str, &[u8]>,
    mut vars: Vars,
) -> Result<Evaluated, PerlError> {
    let mine = named(&vars);
    let record = REPLAY.with(|r| {
        let mut r = r.borrow_mut();
        let replay = r.as_mut().expect("replay active");
        let matches = |rec: &Value| {
            rec["site"] == site_name(site)
                && rec["kind"] == site.kind()
                && match what {
                    Err(text) => rec["expr"].as_str().map(str::as_bytes) == Some(text),
                    Ok(code) => rec["conv_type"] == "code" && code_matches(rec, code),
                }
                && inputs_match(rec, &mine)
                && reads_match(rec, et)
        };
        if let Some((rec, used)) = replay
            .records
            .iter_mut()
            .find(|(rec, used)| !used && matches(rec))
        {
            *used = true;
            return Some(rec.clone());
        }
        // An evaluation Perl did once and the port repeats (or the other
        // way round): which of two GetValue calls computes a conversion
        // and which finds it in $$self{BOTH} depends on Perl's hash order.
        // The same text with the same inputs and reader reads gives the
        // same result, so a used record answers again unless it changed
        // the reader.
        replay
            .records
            .iter()
            .find(|(rec, used)| *used && rec.get("self_changes").is_none() && matches(rec))
            .map(|(rec, _)| rec.clone())
    });
    let Some(record) = record else {
        let shown: Vec<String> = mine.iter().map(|(n, v)| format!("{n}={v:?}")).collect();
        panic!(
            "replay: no trace record for {site:?} {} with {}",
            match what {
                Ok(c) => c.to_owned(),
                Err(t) => String::from_utf8_lossy(t).into_owned(),
            },
            shown.join(", ")
        );
    };
    if record.get("abandoned").is_some()
        || record["found_tags"]
            .as_array()
            .is_some_and(|f| !f.is_empty())
    {
        // (the evaluator reaches the same expression through unported subs,
        //  such as MPF.pm's ExtractMPImages, and returns Unsupported)
        return Err(PerlError::Unsupported(format!(
            "replay: {} expression that found tags or died",
            site.kind()
        )));
    }
    if let Some(after) = record["inputs_after"].as_object() {
        for (name, v) in after {
            set_named(&mut vars, name, decode(v));
        }
    }
    for change in record["self_changes"].as_array().into_iter().flatten() {
        let (path, after) = if let Some(member) = change.get("member") {
            (vec![member.clone()], &change["after"])
        } else {
            (
                change["path"].as_array().expect("path").clone(),
                &change["after"],
            )
        };
        assert_eq!(path.len(), 1, "replay: nested member change {change}");
        let name = path[0].as_str().expect("member name").as_bytes();
        if after.get("absent").is_some() {
            et.delete_member(name);
        } else {
            et.set_member(name, decode(after));
        }
    }
    if let Some(w) = record["warnings"].as_array().and_then(|w| w.last()) {
        crate::exiftool::set_warning(et, w.as_str().expect("warning").as_bytes());
    }
    let result = match record.get("die") {
        Some(d) => Err(PerlError::Die(d.as_str().expect("die text").to_owned())),
        None => Ok(same_reference(decode(&record["result"]), &vars)),
    };
    crate::reader::finish(result, vars)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::*;

    pub(crate) fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("repo root")
            .to_path_buf()
    }

    /// Read `file` so that later reads leave its access time alone, and Perl
    /// and the engine see the same FileAccessDate. Linux's relatime moves the
    /// access time while it is no newer than the modification or change time.
    /// One read of a file just written can happen in the same clock tick as the
    /// write and leave the times equal, so this reads again after that tick (at
    /// most 10 ms long).
    pub(crate) fn settle_access_time(file: &Path) {
        for wait in [0, 20] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            std::fs::read(file).unwrap_or_else(|e| panic!("{file:?}: {e}"));
        }
    }

    /// Copy `src` into a new scratch directory, with a settled access time.
    pub(crate) fn scratch_copy(src: &Path) -> (tempdir::Dir, PathBuf) {
        scratch_copy_as(src, src.file_name().expect("file name"))
    }

    fn scratch_copy_as(src: &Path, name: &std::ffi::OsStr) -> (tempdir::Dir, PathBuf) {
        let dir = tempdir::Dir::new();
        let dst = dir.path().join(name);
        std::fs::copy(src, &dst).expect("copy");
        settle_access_time(&dst);
        (dir, dst)
    }

    pub(crate) mod tempdir {
        use std::path::{Path, PathBuf};
        pub struct Dir(PathBuf);
        impl Dir {
            pub fn new() -> Dir {
                let out = std::process::Command::new("mktemp")
                    .arg("-d")
                    .output()
                    .expect("mktemp");
                Dir(PathBuf::from(String::from_utf8(out.stdout).unwrap().trim()))
            }
            pub fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    /// Run vendored ExifTool under the trace recorder: its stdout, exit
    /// status and trace, and the trace's blob directory.
    pub(crate) fn perl_run(
        file: &Path,
        dir: &Path,
        args: &[&str],
    ) -> (Vec<u8>, i32, String, PathBuf) {
        let trace = dir.join("trace.jsonl");
        let out = Command::new("perl")
            .arg(repo().join("tools/perl-differential/record-trace.pl"))
            .arg(&trace)
            .args(args)
            .arg(file)
            .output()
            .expect("perl");
        let blobs = dir.join("trace.jsonl.blobs");
        (
            out.stdout,
            out.status.code().expect("exit status"),
            std::fs::read_to_string(trace).expect("trace"),
            blobs,
        )
    }

    /// What one native read of `src` gave next to vendored ExifTool's.
    struct Run {
        result: Result<crate::json::Output, PerlError>,
        perl_stdout: Vec<u8>,
        perl_status: i32,
        unused: Vec<Value>,
    }

    /// Read a scratch copy of `src` with vendored ExifTool under the trace
    /// recorder (`perl tools/perl-differential/record-trace.pl TRACE ARGS
    /// FILE`), then natively with the trace answering the expressions.
    fn run(src: &Path, args: &[&str]) -> Run {
        run_as(src, src.file_name().expect("file name"), args)
    }

    /// `run` on a copy of `src` named `name`.
    fn run_as(src: &Path, name: &std::ffi::OsStr, args: &[&str]) -> Run {
        let (tmp, file) = scratch_copy_as(src, name);
        let (perl_stdout, perl_status, trace, blobs) = perl_run(&file, tmp.path(), args);
        start(&trace, &blobs);
        let mut argv: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
        let name = file.to_str().unwrap().to_owned();
        argv.push(name.as_bytes());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::json::exiftool_main(&argv)
        }));
        let unused = finish();
        let result = result.unwrap_or_else(|p| std::panic::resume_unwind(p));
        Run {
            result,
            perl_stdout,
            perl_status,
            unused,
        }
    }

    pub(crate) const ALL: [&str; 4] = ["-j", "-struct", "-G", "-all"];

    /// The whole `-j -struct -G -all` read of `file` against vendored
    /// ExifTool: the same stdout and exit status, and every trace record
    /// used.
    fn check_file(src: &Path) {
        check_file_args(src, &ALL);
    }

    /// `check_file` with another argv.
    fn check_file_args(src: &Path, args: &[&str]) {
        let run = run(src, args);
        let output = run.result.expect("native read");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&run.perl_stdout),
            "stdout differs from vendored ExifTool"
        );
        assert_eq!(output.exit_status, run.perl_status);
        assert!(
            run.unused.is_empty(),
            "Perl evaluated {} expressions the port did not: {:#?}",
            run.unused.len(),
            run.unused
        );
    }

    /// A copy of a corpus JPEG in `dir` without its APP and COM segments,
    /// so the read gets to XMP that the file's other segments would
    /// otherwise send to real ExifTool first. `xmp` is the XMP packet to
    /// put in an APP1 segment after SOI; `None` keeps the file's own
    /// standard XMP segment.
    fn xmp_only(src: &Path, dir: &Path, xmp: Option<&[u8]>) -> PathBuf {
        let data = std::fs::read(src).expect("read");
        let xmp_header = b"http://ns.adobe.com/xap/1.0/\0";
        let mut out = data[..2].to_vec(); // SOI
        if let Some(packet) = xmp {
            let len = u16::try_from(2 + xmp_header.len() + packet.len()).expect("APP1 size");
            out.extend_from_slice(&[0xff, 0xe1]);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(xmp_header);
            out.extend_from_slice(packet);
        }
        let mut p = 2;
        loop {
            assert_eq!(data[p], 0xff, "JPEG marker at {p}");
            let marker = data[p + 1];
            if marker == 0xda {
                // SOS: the scan and everything after it
                out.extend_from_slice(&data[p..]);
                break;
            }
            let len = u16::from_be_bytes([data[p + 2], data[p + 3]]) as usize;
            let segment = &data[p..p + 2 + len];
            let app_or_com = (0xe0..=0xef).contains(&marker) || marker == 0xfe;
            let own_xmp = marker == 0xe1 && segment[4..].starts_with(xmp_header);
            if !app_or_com || (own_xmp && xmp.is_none()) {
                out.extend_from_slice(segment);
            }
            p += 2 + len;
        }
        let dst = dir.join(src.file_name().expect("file name"));
        std::fs::write(&dst, out).expect("write");
        dst
    }

    /// An XMP packet holding `body` in one rdf:RDF element.
    fn xmp_packet(body: &str) -> Vec<u8> {
        format!(
            "<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?>\n\
             <x:xmpmeta xmlns:x='adobe:ns:meta/'>\n\
             <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\n\
             {body}\n\
             </rdf:RDF>\n\
             </x:xmpmeta>\n\
             <?xpacket end='w'?>\n"
        )
        .into_bytes()
    }

    /// RestoreStruct gives a structure found under an existing tag key the
    /// file order of the key named after the structure, because Perl's
    /// `foreach $key (@keys)` restores `$key` after the loop. Here the empty
    /// first xmpMM:History item makes FoundTag move the list to
    /// "History (1)" when photoshop:History arrives, and vendored ExifTool
    /// (`exiftool -j -struct -G -XMP:all` on this file) prints
    /// "XMP:History": "ps text" before "XMP:Format".
    #[test]
    fn restore_struct_orders_the_structure_by_its_name_key() {
        let dir = tempdir::Dir::new();
        let xmp = xmp_packet(
            "<rdf:Description rdf:about='' \
             xmlns:xmpMM='http://ns.adobe.com/xap/1.0/mm/' \
             xmlns:stEvt='http://ns.adobe.com/xap/1.0/sType/ResourceEvent#' \
             xmlns:dc='http://purl.org/dc/elements/1.1/' \
             xmlns:photoshop='http://ns.adobe.com/photoshop/1.0/'>\n\
             <xmpMM:History><rdf:Seq><rdf:li rdf:parseType='Resource'/>\
             <rdf:li rdf:parseType='Resource'><stEvt:action>saved</stEvt:action></rdf:li>\
             </rdf:Seq></xmpMM:History>\n\
             <dc:format>image/jpeg</dc:format>\n\
             <photoshop:History>ps text</photoshop:History>\n\
             </rdf:Description>",
        );
        let src = repo().join("test-images/canon/eos_7d.jpg");
        check_file(&xmp_only(&src, dir.path(), Some(&xmp)));
    }

    /// Two dc:subject lists in one packet write the same list slots, and
    /// which one RestoreStruct keeps depends on Perl's hash order:
    /// `PERL_HASH_SEED=N PERL_PERTURB_KEYS=0 exiftool -j -struct
    /// -XMP:Subject` on this file prints ["alpha","beta"] for N = 1 and 3
    /// and ["gamma","delta"] for N = 2 and 4. The native read must hand the
    /// request to real ExifTool.
    #[test]
    fn colliding_xmp_list_items_are_unsupported() {
        let dir = tempdir::Dir::new();
        let description = |a: &str, b: &str| {
            format!(
                "<rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'>\
                 <dc:subject><rdf:Bag><rdf:li>{a}</rdf:li><rdf:li>{b}</rdf:li></rdf:Bag>\
                 </dc:subject></rdf:Description>"
            )
        };
        let xmp = xmp_packet(&(description("alpha", "beta") + &description("gamma", "delta")));
        let src = repo().join("test-images/canon/eos_7d.jpg");
        let run = run(&xmp_only(&src, dir.path(), Some(&xmp)), &ALL);
        assert!(
            matches!(run.result, Err(PerlError::Unsupported(_))),
            "native read returned {:?}",
            run.result
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        );
    }

    /// The same when the second list's item is a plain value that RestoreStruct
    /// would replace with the first list's nested list: vendored ExifTool
    /// prints "XMP:Subject": [0] with PERL_HASH_SEED 0, 2 and 4 and [["A"]]
    /// with 1 and 3 (and likewise for an empty item).
    #[test]
    fn xmp_list_item_replaced_by_a_nested_list_is_unsupported() {
        for item in ["0", ""] {
            let dir = tempdir::Dir::new();
            let xmp = xmp_packet(&format!(
                "<rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'>\
                 <dc:subject><rdf:Bag><rdf:li><rdf:Bag><rdf:li>A</rdf:li></rdf:Bag></rdf:li>\
                 </rdf:Bag></dc:subject>\
                 <dc:subject><rdf:Bag><rdf:li>{item}</rdf:li></rdf:Bag></dc:subject>\
                 </rdf:Description>"
            ));
            let src = repo().join("test-images/canon/eos_7d.jpg");
            let run = run(&xmp_only(&src, dir.path(), Some(&xmp)), &ALL);
            assert!(
                matches!(run.result, Err(PerlError::Unsupported(_))),
                "item {item:?}: native read returned {:?}",
                run.result
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            );
        }
    }

    /// A list inside a list. In RestoreStruct's loop over the inner levels
    /// Perl reads the next element with the outer index before it moves to
    /// the inner one, so the slot written is not the one just read. A valid
    /// inner list of three items reads natively; vendored ExifTool prints
    /// "XMP:Subject": [["a","b","c"]] for every PERL_HASH_SEED.
    #[test]
    fn xmp_nested_list_matches_vendored_exiftool() {
        let dir = tempdir::Dir::new();
        let xmp = xmp_packet(
            "<rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'>\
             <dc:subject><rdf:Bag><rdf:li><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li>\
             <rdf:li>c</rdf:li></rdf:Bag></rdf:li></rdf:Bag></dc:subject>\
             </rdf:Description>",
        );
        let src = repo().join("test-images/canon/eos_7d.jpg");
        check_file(&xmp_only(&src, dir.path(), Some(&xmp)));
    }

    /// Two nested lists whose inner item 1 collides while the slot at the
    /// outer index (0) is empty: vendored ExifTool prints [["","B"]] with
    /// PERL_HASH_SEED 0, 2 and 4 and [["","A"]] with 1 and 3.
    #[test]
    fn colliding_nested_list_items_are_unsupported() {
        let dir = tempdir::Dir::new();
        let subject = |v: &str| {
            format!(
                "<dc:subject><rdf:Bag><rdf:li><rdf:Bag>\
                 <rdf:li><rdf:type rdf:resource='urn:ignored'/></rdf:li>\
                 <rdf:li>{v}</rdf:li></rdf:Bag></rdf:li></rdf:Bag></dc:subject>"
            )
        };
        let xmp = xmp_packet(&format!(
            "<rdf:Description rdf:about='' xmlns:dc='http://purl.org/dc/elements/1.1/'>\
             {}{}</rdf:Description>",
            subject("A"),
            subject("B")
        ));
        let src = repo().join("test-images/canon/eos_7d.jpg");
        let run = run(&xmp_only(&src, dir.path(), Some(&xmp)), &ALL);
        assert!(
            matches!(run.result, Err(PerlError::Unsupported(_))),
            "native read returned {:?}",
            run.result
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        );
    }

    /// A list of lists of structures: after RestoreStruct's nested-list
    /// loop Perl may find another item's structure under the previous
    /// level's index and merge this item's fields into it, depending on
    /// which flattened tag its hash order visits first. Vendored ExifTool
    /// prints [[{"Action":"saved"},{"When":...}]] with PERL_HASH_SEED 0 and
    /// [[{"Action":"saved","When":...}]] with 14; with the two items swapped
    /// it prints the merged form with seed 0 and
    /// [[{"When":...},{"Action":"saved"}]] with 14.
    #[test]
    fn xmp_structures_merged_by_hash_order_are_unsupported() {
        let action = "<rdf:li rdf:parseType='Resource'><stEvt:action>saved</stEvt:action></rdf:li>";
        let when = "<rdf:li rdf:parseType='Resource'>\
                    <stEvt:when>2020-01-02T03:04:05Z</stEvt:when></rdf:li>";
        // both placements of the two items: the port's own visit order must
        // not decide whether the read is native
        for (first, second) in [(action, when), (when, action)] {
            let dir = tempdir::Dir::new();
            let xmp = xmp_packet(&format!(
                "<rdf:Description rdf:about='' \
                 xmlns:xmpMM='http://ns.adobe.com/xap/1.0/mm/' \
                 xmlns:stEvt='http://ns.adobe.com/xap/1.0/sType/ResourceEvent#'>\
                 <xmpMM:History><rdf:Seq><rdf:li><rdf:Seq>{first}{second}\
                 </rdf:Seq></rdf:li></rdf:Seq></xmpMM:History>\
                 </rdf:Description>"
            ));
            let src = repo().join("test-images/canon/eos_7d.jpg");
            let run = run(&xmp_only(&src, dir.path(), Some(&xmp)), &ALL);
            assert!(
                matches!(run.result, Err(PerlError::Unsupported(_))),
                "{first}{second}: native read returned {:?}",
                run.result
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            );
        }
    }

    /// One History item that is both a structure (Action) and a list of
    /// structures (Foo): Perl's nested-list loop stops (`last`) at the
    /// structure if Action was rebuilt first and merges Foo into it, or
    /// replaces Foo's list with Action's structure in the other order.
    /// Vendored ExifTool under the trace recorder prints
    /// "XMP:History": [{"Action":"saved"}].
    #[test]
    fn xmp_item_that_is_a_structure_and_a_list_is_unsupported() {
        let dir = tempdir::Dir::new();
        let xmp = xmp_packet(
            "<rdf:Description rdf:about='' \
             xmlns:xmpMM='http://ns.adobe.com/xap/1.0/mm/' \
             xmlns:stEvt='http://ns.adobe.com/xap/1.0/sType/ResourceEvent#'>\
             <xmpMM:History><rdf:Seq><rdf:li rdf:parseType='Resource'>\
             <stEvt:action>saved</stEvt:action>\
             <rdf:Seq><rdf:li rdf:parseType='Resource'><stEvt:foo>Example</stEvt:foo>\
             </rdf:li></rdf:Seq></rdf:li></rdf:Seq></xmpMM:History>\
             </rdf:Description>",
        );
        let src = repo().join("test-images/canon/eos_7d.jpg");
        let run = run(&xmp_only(&src, dir.path(), Some(&xmp)), &ALL);
        assert!(
            matches!(run.result, Err(PerlError::Unsupported(_))),
            "native read returned {:?}",
            run.result
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        );
    }

    /// A structure field named `_ordered_keys_` with a plain value: Perl's
    /// OrderedKeys dies ("Can't use string ("boom") as an ARRAY ref while
    /// "strict refs" in use") when ConvertStruct reads the structure, and
    /// vendored ExifTool exits 255 with nothing on stdout. The native read
    /// must hand the request to real ExifTool instead of panicking.
    #[test]
    fn xmp_field_named_ordered_keys_is_unsupported() {
        let dir = tempdir::Dir::new();
        let xmp = xmp_packet(
            "<rdf:Description rdf:about='' \
             xmlns:xmpMM='http://ns.adobe.com/xap/1.0/mm/' \
             xmlns:stEvt='http://ns.adobe.com/xap/1.0/sType/ResourceEvent#'>\
             <xmpMM:History><rdf:Seq><rdf:li rdf:parseType='Resource'>\
             <stEvt:action>saved</stEvt:action><stEvt:_ordered_keys_>boom</stEvt:_ordered_keys_>\
             </rdf:li></rdf:Seq></xmpMM:History>\
             </rdf:Description>",
        );
        let src = repo().join("test-images/canon/eos_7d.jpg");
        let run = run(&xmp_only(&src, dir.path(), Some(&xmp)), &ALL);
        assert!(
            matches!(run.result, Err(PerlError::Unsupported(_))),
            "native read returned {:?}",
            run.result
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        );
    }

    /// The whole read of the XMP of corpus files, without their other
    /// segments: eos_1ds_mark_ii's 49 XMP tags (the Flash and
    /// DerivedFrom structures, the ToneCurve and ISO lists, crs, aux, tiff
    /// and exif namespaces), eos_60d's and powershot_s110's History lists of
    /// structures, and eos_r5_mark_ii_10.
    #[test]
    fn xmp_structures_and_lists_match_vendored_exiftool() {
        let dir = tempdir::Dir::new();
        for name in [
            "eos_1ds_mark_ii.jpg",
            "eos_60d.jpg",
            "eos_r5_mark_ii_10.jpg",
            "powershot_s110.jpg",
        ] {
            let src = xmp_only(
                &repo().join("test-images/canon").join(name),
                dir.path(),
                None,
            );
            check_file(&src);
        }
    }

    /// XMP in Photo Mechanic's namespace, which loads PhotoMechanic.pm
    /// (GetTagTable of PhotoMechanic::XMP), read by the production
    /// evaluator. The first file has every PhotoMechanic::XMP tag and one
    /// the table doesn't define. The second binds the namespace to another
    /// prefix, `pm`: until the table is loaded its tags are unknown XMP
    /// ("XMP:ColorClass": 9, "XMP:Tagged": false); afterwards
    /// RegisterNamespace has added the namespace, for the rest of the Perl
    /// process, and they are PhotoMechanic's ("Unknown (9)", "No"). So the
    /// second file is read before and after the first, in one session:
    /// `exiftool -j -struct -G -all B -execute -j -struct -G -all A
    /// -execute -j -struct -G -all B`.
    #[test]
    fn photomechanic_xmp_matches_vendored_exiftool() {
        const URI: &str = "http://ns.camerabits.com/photomechanic/1.0/";
        let every_tag = xmp_packet(&format!(
            "<rdf:Description rdf:about='' xmlns:photomechanic='{URI}' \
             xmlns:Iptc4xmpCore='http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/'>\n\
             <photomechanic:ColorClass>2</photomechanic:ColorClass>\n\
             <photomechanic:CountryCode>CAN</photomechanic:CountryCode>\n\
             <Iptc4xmpCore:CountryCode>USA</Iptc4xmpCore:CountryCode>\n\
             <photomechanic:EditStatus>edited</photomechanic:EditStatus>\n\
             <photomechanic:PMVersion>PM6</photomechanic:PMVersion>\n\
             <photomechanic:Prefs>1:5:3:002345</photomechanic:Prefs>\n\
             <photomechanic:Tagged>True</photomechanic:Tagged>\n\
             <photomechanic:TimeCreated>103055-0500</photomechanic:TimeCreated>\n\
             <photomechanic:CreatorIdentity><rdf:Seq><rdf:li>one</rdf:li>\
             <rdf:li>two</rdf:li></rdf:Seq></photomechanic:CreatorIdentity>\n\
             <photomechanic:NewThing>x</photomechanic:NewThing>\n\
             </rdf:Description>"
        ));
        let other_prefix = xmp_packet(&format!(
            "<rdf:Description rdf:about='' xmlns:pm='{URI}'>\n\
             <pm:ColorClass>9</pm:ColorClass>\n\
             <pm:Tagged>False</pm:Tagged>\n\
             <pm:Prefs>none</pm:Prefs>\n\
             </rdf:Description>"
        ));
        let src = repo().join("test-images/canon/eos_7d.jpg");
        let dirs = [tempdir::Dir::new(), tempdir::Dir::new()];
        let a = xmp_only(&src, dirs[0].path(), Some(&every_tag));
        let b = xmp_only(&src, dirs[1].path(), Some(&other_prefix));
        for file in [&a, &b] {
            settle_access_time(file);
        }
        let session = [b.clone(), a, b];
        let mut perl = Command::new("perl");
        perl.arg(repo().join("third-party/exiftool/exiftool"));
        for (i, file) in session.iter().enumerate() {
            if i > 0 {
                perl.arg("-execute");
            }
            perl.args(ALL).arg(file);
        }
        let perl = perl.output().expect("perl");
        assert!(perl.status.success());
        // a new thread, whose tag tables and modules nothing has loaded yet
        let native = std::thread::spawn(move || {
            let mut stdout = Vec::new();
            for file in &session {
                let mut argv: Vec<&[u8]> = ALL.iter().map(|a| a.as_bytes()).collect();
                argv.push(file.to_str().expect("path").as_bytes());
                let output = crate::json::exiftool_main(&argv).expect("native read");
                assert_eq!(output.exit_status, 0);
                stdout.extend(output.stdout);
            }
            stdout
        });
        assert_eq!(
            String::from_utf8_lossy(&native.join().expect("native session")),
            String::from_utf8_lossy(&perl.stdout),
        );
    }

    /// The Canon JPEG and CR2 files that read natively today; a change that
    /// sends one of them to real ExifTool fails the corpus test.
    const NATIVE: &[&str] = &[
        "eos_1ds_mark_ii.jpg",
        "eos_500d.cr2",
        "eos_5d_mark_iii.cr2",
        "eos_5d_mark_iii.jpg",
        "eos_5d_mark_iv.cr2",
        "eos_5d_mark_iv.jpg",
        "eos_5d_mk_iv.cr2",
        "eos_5d_mk_iv.jpg",
        "eos_5d_mk_iv_01.cr2",
        "eos_5d_mk_iv_01.jpg",
        "eos_5d_mk_iv_02.cr2",
        "eos_5d_mk_iv_02.jpg",
        "eos_5d_mk_iv_03.cr2",
        "eos_5d_mk_iv_03.jpg",
        "eos_60d.jpg",
        "eos_7d.cr2",
        "eos_7d.jpg",
        "eos_d30.jpg",
        "eos_d30_01.jpg",
        "eos_d30_02.jpg",
        "eos_d30_03.jpg",
        "eos_d30_04.jpg",
        "eos_d30_05.jpg",
        "eos_d60.jpg",
        "eos_rebel_t3i.cr2",
        "eos_rebel_t3i.jpg",
        "eos_rebel_t7i.cr2",
        "eos_rebel_t7i.jpg",
        "eos_rebel_t7i_01.cr2",
        "eos_rebel_t7i_01.jpg",
        "eos_rebel_t7i_02.cr2",
        "eos_rebel_t7i_02.jpg",
        "eos_rebel_xti.cr2",
        "eos_rebel_xti.jpeg",
        "powershot_d20.jpg",
        "powershot_g11.jpg",
        "powershot_g3.jpg",
        "powershot_s45.jpg",
    ];

    /// Every Canon JPEG and CR2 in the corpus either matches vendored
    /// ExifTool byte for byte (stdout, exit status, every trace record used)
    /// or returns Unsupported, and the files in [`NATIVE`] match. Prints the
    /// native files and each Unsupported cause with its count.
    #[test]
    fn canon_corpus_matches_or_is_unsupported() {
        let dir = repo().join("test-images/canon");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("test-images/canon")
            .map(|e| e.expect("entry").path())
            .filter(|p| {
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                matches!(ext.as_str(), "jpg" | "jpeg" | "cr2")
            })
            .collect();
        files.sort();
        let mut native = Vec::new();
        let mut causes: std::collections::BTreeMap<String, usize> = Default::default();
        let mut failures = Vec::new();
        for src in &files {
            let name = src.file_name().unwrap().to_string_lossy().into_owned();
            // a new thread for each file, like Perl's new process: loading a
            // module adds Composite tags, which reorders later files' output
            let file = src.clone();
            let run = match std::thread::spawn(move || run(&file, &ALL)).join() {
                Ok(run) => run,
                Err(_) => {
                    failures.push(format!("{name}: panicked"));
                    continue;
                }
            };
            match run.result {
                Err(PerlError::Unsupported(why)) => *causes.entry(why).or_default() += 1,
                Err(e) => failures.push(format!("{name}: {e}")),
                Ok(out) => {
                    if out.stdout != run.perl_stdout {
                        failures.push(format!("{name}: stdout differs"));
                    } else if out.exit_status != run.perl_status {
                        failures.push(format!("{name}: exit status differs"));
                    } else if !run.unused.is_empty() {
                        failures.push(format!("{name}: {} unused trace records", run.unused.len()));
                    } else {
                        native.push(name);
                    }
                }
            }
        }
        eprintln!(
            "{} of {} files native: {native:?}",
            native.len(),
            files.len()
        );
        eprintln!("Unsupported causes:");
        for (why, n) in &causes {
            eprintln!("  {n:3} {why}");
        }
        for name in NATIVE {
            if !native.iter().any(|n| n == name) {
                failures.push(format!("{name}: no longer native"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// ExtractInfo stats the file before reading it, so FileAccessDate is
    /// the access time from before the read, as Perl reports it. (With an
    /// access time older than the modification time, Linux's relatime
    /// updates it on the first read.)
    #[test]
    fn file_access_date_is_from_before_the_read() {
        let src = repo().join("third-party/exiftool/t/images/Canon.jpg");
        let (tmp, file) = scratch_copy(&src);
        let set_old_atime = || {
            let ok = Command::new("touch")
                .args(["-a", "-d", "@946684800"])
                .arg(&file)
                .status()
                .expect("touch");
            assert!(ok.success());
        };
        set_old_atime();
        let (_, _, trace, blobs) = perl_run(&file, tmp.path(), &ALL);
        set_old_atime();
        start(&trace, &blobs);
        let mut et = crate::exiftool::new().unwrap();
        crate::exiftool::options_set(&mut et, "Struct", Scalar::Int(1)).unwrap();
        crate::exiftool::require_module("Image::ExifTool::XMP").unwrap();
        crate::exiftool::options_set(&mut et, "List", Scalar::Int(1)).unwrap();
        let name = file.to_str().unwrap().as_bytes().to_vec();
        crate::exiftool::parse_arguments(
            &mut et,
            &[
                Scalar::Str(name),
                Scalar::new_array(vec![Scalar::from("all")]),
            ],
        )
        .unwrap();
        let result = crate::exiftool::extract_info(&mut et);
        finish();
        result.expect("extract");
        let atime = crate::reader::hget(&et.member(b"VALUE"), b"FileAccessDate");
        assert_eq!(atime.to_iv(), 946684800);
    }

    /// A bare file name with no extension (`JPEG`): GetFileType takes the
    /// type from the whole name, and `$tiffType` (the extension) is undef.
    /// Both reads run with the scratch directory as the working directory
    /// and the bare name as the argument. (The test changes the process's
    /// working directory while it runs; the other tests in this crate use
    /// absolute paths only.)
    #[test]
    fn bare_extensionless_name_reads_like_perl() {
        let src = repo().join("third-party/exiftool/t/images/Canon.jpg");
        let (tmp, _file) = scratch_copy_as(&src, std::ffi::OsStr::new("JPEG"));
        let trace = tmp.path().join("trace.jsonl");
        let out = Command::new("perl")
            .current_dir(tmp.path())
            .arg(repo().join("tools/perl-differential/record-trace.pl"))
            .arg(&trace)
            .args(ALL)
            .arg("JPEG")
            .output()
            .expect("perl");
        start(
            &std::fs::read_to_string(&trace).expect("trace"),
            &tmp.path().join("trace.jsonl.blobs"),
        );
        let old_dir = std::env::current_dir().expect("cwd");
        std::env::set_current_dir(tmp.path()).expect("chdir");
        let mut argv: Vec<&[u8]> = ALL.iter().map(|a| a.as_bytes()).collect();
        argv.push(b"JPEG");
        let result = std::panic::catch_unwind(|| crate::json::exiftool_main(&argv));
        std::env::set_current_dir(old_dir).expect("chdir back");
        let unused = finish();
        let output = result
            .unwrap_or_else(|p| std::panic::resume_unwind(p))
            .expect("native read");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&out.stdout)
        );
        assert_eq!(output.exit_status, out.status.code().expect("exit status"));
        assert!(unused.is_empty(), "{unused:#?}");
    }

    /// `check_file` on `bytes` written to a scratch file named `name`.
    fn check_bytes(name: &str, bytes: &[u8]) {
        let tmp = tempdir::Dir::new();
        let file = tmp.path().join(name);
        std::fs::write(&file, bytes).expect("write");
        check_file(&file);
    }

    /// A JPEG COM segment becomes the Comment tag, with trailing NULs
    /// removed (`s/\0+$//`, which also takes NULs just before a final
    /// newline). The file is t/images/Canon.jpg with COM segments added after
    /// SOI.
    #[test]
    fn com_segments_read_like_perl() {
        let canon = std::fs::read(repo().join("third-party/exiftool/t/images/Canon.jpg"))
            .expect("Canon.jpg");
        let long_run = [vec![0u8; 60000], b"x".to_vec()].concat();
        for comment in [
            &b"hello\0\0"[..],
            b"two\0lines\0\n",
            b"\0\0",
            b"plain",
            b"x\0\n\0",
            &long_run,
        ] {
            let mut jpeg = canon[..2].to_vec();
            let len = (comment.len() + 2) as u16;
            jpeg.extend_from_slice(&[0xff, 0xfe]);
            jpeg.extend_from_slice(&len.to_be_bytes());
            jpeg.extend_from_slice(comment);
            jpeg.extend_from_slice(&canon[2..]);
            check_bytes("com.jpg", &jpeg);
        }
    }

    /// A RawConv that returns `$val` itself (Exif.pm's Composite LensID-2,
    /// `... return $val`) hands back the very hash BuildCompositeTags
    /// registered in COMP_KEYS, so a later FoundTag that renames one of its
    /// source keys rewrites that hash. Replay must return the input's
    /// reference, not a copy decoded from the trace.
    #[test]
    fn a_returned_input_reference_is_the_same_reference() {
        let record = r#"{"conv_type":"string","depth":0,"expr":"return $val","inputs":{"$priority":null,"$tag":"LensID","$val":{"hash":[["0","LensModel"],["2","LensID"]]},"@grps":{"array":[null,null]},"@val":{"array":[]}},"kind":"RawConv","result":{"hash":[["0","LensModel"],["2","LensID"]]},"seq":0,"site":"Image::ExifTool::FoundTag"}"#;
        start(record, Path::new("/nonexistent"));
        let mut et = crate::exiftool::new().unwrap();
        let mut keys = crate::perl::PerlHash::new();
        keys.insert(b"0".to_vec(), Scalar::from("LensModel"));
        keys.insert(b"2".to_vec(), Scalar::from("LensID"));
        let tag_key = Scalar::new_hash(keys);
        let vars = Vars::RawConv {
            val: tag_key.clone(),
            tag: Scalar::from("LensID"),
            tag_info: Scalar::Undef,
            priority: Scalar::Undef,
            grps: vec![Scalar::Undef, Scalar::Undef],
            val_list: Vec::new(),
        };
        let done = eval(
            &mut et,
            EvalSite::FoundTagRawConv,
            Err(b"return $val"),
            vars,
        )
        .unwrap();
        finish();
        let result = done.result.unwrap();
        assert!(
            crate::reader::same_ref(&result, &tag_key),
            "replay returned a copy: {result:?}"
        );
    }

    /// Milestone 1 item 1: `-j -struct -G` with every Canon::CameraSettings
    /// name as a `-MakerNotes:NAME` selector, printed and with `#`, on the
    /// selector files, against vendored ExifTool. The names and files come
    /// from the acceptance runner's own `SelectorNames` and requests.json
    /// (tools/milestone1/lib/Milestone1/Expected.pm). Files not in
    /// `unsupported` must read natively; the others must return
    /// Unsupported for the reason given (an XMP RawConv that the replay
    /// can't answer).
    #[test]
    fn selector_requests_match_perl() {
        let unsupported: &[(&str, &str)] = &[(
            "test-images/canon/powershot_s110.jpg",
            "replay: RawConv expression that found tags or died",
        )];
        let out = Command::new("perl")
            .arg(format!(
                "-I{}",
                repo().join("tools/milestone1/lib").display()
            ))
            .arg("-MMilestone1::Expected=SelectorNames,ReadJson,$REQUESTS")
            .arg("-e")
            .arg(
                r#"my $s = ReadJson($REQUESTS);
                   print join("\t", @{$$s{selector_files}}), "\n";
                   print join("\n", @{SelectorNames($$s{selector_table})}), "\n";"#,
            )
            .output()
            .expect("perl");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let out = String::from_utf8(out.stdout).unwrap();
        let mut lines = out.lines();
        let files: Vec<&str> = lines.next().expect("selector files").split('\t').collect();
        let names: Vec<&str> = lines.collect();
        assert_eq!(names.len(), 40, "CameraSettings selector names");
        for file in files {
            let reason = unsupported
                .iter()
                .find(|(f, _)| *f == file)
                .map(|(_, r)| *r);
            for suffix in ["", "#"] {
                let mut args: Vec<String> = vec!["-j".into(), "-struct".into(), "-G".into()];
                args.extend(names.iter().map(|n| format!("-MakerNotes:{n}{suffix}")));
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                // (a new thread for each request, like Perl's new process)
                let read = || run(&repo().join(file), &args);
                let run = std::thread::scope(|s| s.spawn(read).join().expect("read"));
                if let Some(reason) = reason {
                    match run.result {
                        Err(PerlError::Unsupported(why)) if why.contains(reason) => continue,
                        other => panic!("{file} {suffix:?}: {other:?}"),
                    }
                }
                let output = run
                    .result
                    .unwrap_or_else(|e| panic!("{file} {suffix:?}: {e}"));
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&run.perl_stdout),
                    "{file} {suffix:?}"
                );
                assert_eq!(output.exit_status, run.perl_status);
                assert!(
                    run.unused.is_empty(),
                    "{file} {suffix:?}: {:#?}",
                    run.unused
                );
            }
        }
    }

    /// `-j -struct -G FILE` with no tag argument: the script sets
    /// `Sort => 'Group0'`, so tags come out grouped by family 0 group in the
    /// order the groups first appear (vendored ExifTool prints the
    /// File:ImageWidth group among the other File tags for this argv, and
    /// after the EXIF tags with -all).
    #[test]
    fn no_tag_argv_matches_perl() {
        check_file_args(
            &repo().join("third-party/exiftool/t/images/Canon.jpg"),
            &["-j", "-struct", "-G"],
        );
    }

    /// Milestone 1 item 8: QuickTime's MovieHeader through ProcessBinaryData,
    /// version 0 (32-bit dates and duration) and version 1 (64-bit, chosen
    /// by each Hook from `$$self{MovieHeaderVersion}`), against the same
    /// ProcessBinaryData call in vendored ExifTool through
    /// tools/perl-differential/call-harness.pl: the same tag values (after
    /// RawConv) in the same order. The harness's `evals` answer the
    /// expressions (RawConv, Hook, Format size).
    #[test]
    fn quicktime_movie_header_matches_perl() {
        let be32 = |v: u32| v.to_be_bytes().to_vec();
        let matrix: Vec<u8> = [0x10000i32, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000]
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect();
        let v0 = [
            vec![0, 0, 0, 0],
            be32(3_700_000_000),
            be32(3_700_000_100),
            be32(600),
            be32(6000),
            be32(0x10000),
            0x100u16.to_be_bytes().to_vec(),
            vec![0; 10],
            matrix.clone(),
            [0u32, 0, 0, 0, 0, 0]
                .iter()
                .flat_map(|v| v.to_be_bytes())
                .collect(),
            be32(2),
        ]
        .concat();
        let v1 = [
            vec![1, 0, 0, 0],
            3_700_000_000u64.to_be_bytes().to_vec(),
            3_700_000_100u64.to_be_bytes().to_vec(),
            be32(1000),
            123_456_789_012u64.to_be_bytes().to_vec(),
            be32(0x18000),
            0x80u16.to_be_bytes().to_vec(),
            vec![0; 10],
            matrix,
            [1u32, 2, 3, 4, 5, 6]
                .iter()
                .flat_map(|v| v.to_be_bytes())
                .collect(),
            be32(3),
        ]
        .concat();
        for data in [v0, v1] {
            let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
            let request = serde_json::json!({
                "id": 1,
                "sub": "Image::ExifTool::ProcessBinaryData",
                "require": ["Image::ExifTool::QuickTime"],
                "args": [
                    {"object": "Image::ExifTool"},
                    {"hash": [["DataPt", {"scalar_ref": {"bytes": hex}}], ["DirStart", 0], ["DirLen", data.len()], ["DataPos", 0]]},
                    {"table": "Image::ExifTool::QuickTime::MovieHeader"}
                ]
            });
            let mut child = Command::new("perl")
                .arg(repo().join("tools/perl-differential/call-harness.pl"))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("call-harness.pl");
            {
                use std::io::Write;
                let mut stdin = child.stdin.take().unwrap();
                writeln!(stdin, "{request}").unwrap();
            }
            let out = child.wait_with_output().expect("harness");
            let response: Value = serde_json::from_slice(&out.stdout).expect("response");
            assert_eq!(decode(&response["result"]).to_iv(), 1, "{response}");
            let evals: Vec<String> = response["evals"]
                .as_array()
                .expect("evals")
                .iter()
                .map(|e| e.to_string())
                .collect();
            start(&evals.join("\n"), Path::new("/nonexistent"));
            let mut et = crate::exiftool::new().unwrap();
            let table = crate::exiftool::get_tag_table(b"Image::ExifTool::QuickTime::MovieHeader")
                .unwrap()
                .expect("MovieHeader table");
            let mut dir_info = crate::reader::DirInfo {
                data_pt: Some(crate::reader::new_data_pt(data.clone())),
                dir_start: Some(0),
                dir_len: Some(data.len() as i64),
                data_pos: Some(0),
                ..Default::default()
            };
            let result = crate::exiftool::process_binary_data(&mut et, &mut dir_info, &table);
            let unused = finish();
            assert_eq!(result.expect("ProcessBinaryData"), 1);
            assert!(unused.is_empty(), "{unused:#?}");
            // the VALUE hash Perl ended with, and the order it filled it in
            let perl_value = response["reader_changes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["member"] == "VALUE")
                .map(|c| decode(&c["after"]))
                .expect("VALUE changed");
            let mine = et.member(b"VALUE");
            assert!(
                same(&mine, &perl_value),
                "VALUE: {mine:?}\nPerl: {perl_value:?}"
            );
            let perl_order: Vec<String> = response["found_tags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["tag"]["tag_info"]["name"].as_str().unwrap().to_owned())
                .collect();
            let file_order = et.member(b"FILE_ORDER");
            let mut my_order = crate::reader::hkeys(&file_order);
            my_order.sort_by_key(|k| crate::reader::hget(&file_order, k).to_iv());
            let my_order: Vec<String> = my_order
                .iter()
                .map(|k| String::from_utf8_lossy(k).into_owned())
                .collect();
            assert_eq!(my_order, perl_order);
        }
    }

    #[test]
    fn canon_jpg_matches_vendored_exiftool() {
        check_file(&repo().join("third-party/exiftool/t/images/Canon.jpg"));
    }

    /// A copy of a corpus JPEG without its APP1 XMP segments (XMP is not
    /// ported yet), so a read reaches the APP2 and APP13 segments after it.
    fn without_xmp(src: &Path) -> (tempdir::Dir, PathBuf) {
        let data = std::fs::read(src).expect("corpus file");
        let mut out = data[..2].to_vec();
        let mut pos = 2;
        while data[pos + 1] != 0xda {
            let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
            let segment = &data[pos..pos + 2 + len];
            if !(segment[1] == 0xe1 && segment[4..].starts_with(b"http://ns.adobe.com/")) {
                out.extend_from_slice(segment);
            }
            pos += 2 + len;
        }
        out.extend_from_slice(&data[pos..]);
        let dir = tempdir::Dir::new();
        let file = dir.path().join(src.file_name().expect("file name"));
        std::fs::write(&file, out).expect("write");
        (dir, file)
    }

    /// ProcessJPEG's APP2 MPF branch: ProcessTIFF on MPF::Main. The
    /// MPImageList entry's tag ID is changed to one MPF::Main doesn't
    /// define, so the read finds no MP entries and no MPImage composite,
    /// whose RawConv (a statement list that calls ExtractMPImages) waits
    /// for the expression evaluator's hand ports.
    #[test]
    fn jpeg_mpf_segment_matches_vendored_exiftool() {
        let (dir, file) = without_xmp(&repo().join("test-images/canon/eos_r5.jpg"));
        let mut data = std::fs::read(&file).expect("copy");
        let mpf = data
            .windows(4)
            .position(|w| w == b"MPF\0")
            .expect("MPF segment")
            + 4;
        let little = &data[mpf..mpf + 2] == b"II";
        let list_id: [u8; 2] = if little { [0x02, 0xb0] } else { [0xb0, 0x02] };
        let entry = mpf
            + data[mpf..]
                .windows(4)
                .position(|w| {
                    w[..2] == list_id
                        && w[2..] == [if little { 7 } else { 0 }, if little { 0 } else { 7 }]
                })
                .expect("MPImageList entry");
        data[entry..entry + 2].copy_from_slice(if little { &[0xff, 0xb0] } else { &[0xb0, 0xff] });
        std::fs::write(&file, data).expect("write");
        check_file(&file);
        drop(dir);
    }

    /// ProcessJPEG's APP13 branch reaches ProcessPhotoshop and ProcessIPTC,
    /// whose standard JPEG-APP13-Photoshop-IPTC location computes
    /// CurrentIPTCDigest with MD5: the whole read (XMP removed) matches
    /// vendored ExifTool.
    #[test]
    fn jpeg_app13_segment_reaches_the_iptc_digest() {
        let (_dir, file) = without_xmp(&repo().join("test-images/canon/eos_5d_mark_iv.jpg"));
        check_file(&file);
    }
}
