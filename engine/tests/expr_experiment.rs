//! Milestone 1, item 4: the expression-strategy experiments.
//!
//! The data is engine/tests/data/expr/expression-split.json (built by
//! engine/tests/expr/experiment/make-split.py): the single-expression
//! candidates reached on the Canon slice, split into the development set the
//! evaluator was written against and a held-out set (154 of 387, by the
//! first byte of each text's SHA-256), the candidates newly
//! reached by ExifTool 13.60, and 60 sampled candidates ported by hand
//! (tests/expr/experiment/hand_ports.rs).
//!
//! `expression_experiment` (ignored; run it explicitly) replays every
//! record of every candidate through the evaluator alone (the hand-port
//! registry bypassed, so a string with a hand port is still measured on
//! the evaluator), groups the candidates
//! into families by the operations they use, and writes the report to
//! `$EXPR_EXPERIMENT_REPORT` (default: stdout). It needs the 13.59 and 13.60
//! traces (engine/tests/expr/record-goldens.sh).
//!
//! `sampled_hand_ports_match_perl` runs the hand ports through the same
//! comparison.

#[path = "expr/experiment/hand_ports.rs"]
mod hand_ports;
#[path = "expr/support.rs"]
mod support;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use exif_oxide_engine::expr::parse::{self, Expr, Part};
use exif_oxide_engine::expr::{self, EvalSite};
use serde_json::Value;
use support::{argv_options, load_records, project_root, replay_with, site_from_trace, Outcome};

/// Builtins the evaluator knows; any other call is to an ExifTool sub.
const BUILTINS: &[&str] = &[
    "defined", "exp", "log", "sqrt", "abs", "int", "sin", "cos", "atan2", "length", "lc", "uc",
    "ucfirst", "ord", "chr", "hex", "ref", "substr", "index", "join", "sprintf", "unpack", "pack",
    "split",
];

#[derive(Default)]
struct Features {
    regex: bool,
    sub_call: bool,
    assign: bool,
    format: bool,
    interp: bool,
    math: bool,
    cond: bool,
    arith: bool,
    compare: bool,
}

fn walk(e: &Expr, f: &mut Features) {
    use Expr::*;
    match e {
        Num(_) | Str(_) | Undef | Scalar(_) | Array(_) | Hash(_) | Deref(_) => {}
        Interp(parts) => {
            f.interp = true;
            for p in parts {
                if let Part::Scalar(x) | Part::Array(x) = p {
                    walk(x, f);
                }
            }
        }
        Elem(_, i) | HashElem(_, i) => walk(i, f),
        Member(_, keys) => keys.iter().for_each(|k| walk(k, f)),
        Unary(_, x) | Not(x) => walk(x, f),
        Binary(op, l, r) => {
            use parse::BinOp::*;
            match op {
                Pow => f.math = true,
                NumEq | NumNe | NumLt | NumGt | NumLe | NumGe | NumCmp | StrEq | StrNe | StrLt
                | StrGt | StrLe | StrGe | StrCmp => f.compare = true,
                _ => f.arith = true,
            }
            walk(l, f);
            walk(r, f);
        }
        Logical(_, l, r) => {
            f.compare = true;
            walk(l, f);
            walk(r, f);
        }
        Cond(c, t, e2) => {
            f.cond = true;
            walk(c, f);
            walk(t, f);
            walk(e2, f);
        }
        Assign(_, t, v) => {
            f.assign = true;
            walk(t, f);
            walk(v, f);
        }
        Match { target, .. } => {
            f.regex = true;
            walk(target, f);
        }
        Call { name, args } => {
            if !BUILTINS.contains(&name.as_str()) {
                f.sub_call = true;
            }
            match name.as_str() {
                "sprintf" | "join" | "unpack" | "pack" | "split" | "substr" => f.format = true,
                "exp" | "log" | "sqrt" | "abs" | "int" | "sin" | "cos" | "atan2" => f.math = true,
                _ => {}
            }
            args.iter().for_each(|a| walk(a, f));
        }
        Method { args, .. } => {
            f.sub_call = true;
            args.iter().for_each(|a| walk(a, f));
        }
        List(items) => items.iter().for_each(|a| walk(a, f)),
    }
}

/// The family of a candidate: the first of these its operations include.
fn family(text: &str) -> &'static str {
    let Ok(e) = parse::parse(text.as_bytes()) else {
        return "not parsed by the evaluator";
    };
    let mut f = Features::default();
    walk(&e, &mut f);
    if f.regex {
        "regex match"
    } else if f.sub_call {
        "call to an ExifTool sub"
    } else if f.assign {
        "assignment (member or variable)"
    } else if f.format {
        "sprintf/join/unpack/split/substr"
    } else if f.interp {
        "string interpolation"
    } else if f.math {
        "math builtins and **"
    } else if f.cond {
        "conditional"
    } else if f.arith {
        "arithmetic, bit and string operators"
    } else if f.compare {
        "comparison and logic"
    } else {
        "literal or variable"
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Pass,
    Wrong(String),
    Unsupported(String),
    NotRecorded(String),
    NotReached,
}

/// What every record of one candidate gave: wrong beats unsupported beats
/// not recorded beats pass.
fn verdict(outcomes: &[Outcome]) -> Verdict {
    if outcomes.is_empty() {
        return Verdict::NotReached;
    }
    if let Some(Outcome::Wrong(w)) = outcomes.iter().find(|o| matches!(o, Outcome::Wrong(_))) {
        return Verdict::Wrong(w.clone());
    }
    if let Some(Outcome::Unsupported(w)) = outcomes
        .iter()
        .find(|o| matches!(o, Outcome::Unsupported(_)))
    {
        return Verdict::Unsupported(unsupported_class(w));
    }
    if let Some(Outcome::NotRecorded(w)) = outcomes
        .iter()
        .find(|o| matches!(o, Outcome::NotRecorded(_)))
    {
        return Verdict::NotRecorded(w.clone());
    }
    Verdict::Pass
}

fn unsupported_class(why: &str) -> String {
    if why.contains("no regex engine") {
        "waits on the regex engine".into()
    } else if why.contains("is not ported") || why.contains("(a T3 sub)") {
        "calls an unported sub".into()
    } else if why.contains("neither a single expression") {
        "not parsed".into()
    } else {
        why.to_string()
    }
}

type Key = (String, String, String);
type Records = HashMap<Key, Vec<Value>>;

fn records_by_key(dir: &Path) -> HashMap<Key, Vec<Value>> {
    let mut m: HashMap<Key, Vec<Value>> = HashMap::new();
    for (_, r) in load_records(dir) {
        if r["conv_type"] != "string" {
            continue;
        }
        let k = (
            r["kind"].as_str().unwrap().to_string(),
            r["site"].as_str().unwrap().to_string(),
            r["expr"].as_str().unwrap().to_string(),
        );
        m.entry(k).or_default().push(r);
    }
    m
}

fn candidates(split: &Value, set: &str) -> Vec<Key> {
    split[set]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c[0].as_str().unwrap().to_string(),
                c[1].as_str().unwrap().to_string(),
                c[2].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn load_split() -> Value {
    let path = project_root().join("engine/tests/data/expr/expression-split.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn evaluate(
    keys: &[Key],
    records: &HashMap<Key, Vec<Value>>,
    blobs: &Path,
    run: support::Runner,
) -> Vec<Verdict> {
    let options = argv_options();
    keys.iter()
        .map(|k| {
            let outcomes: Vec<Outcome> = records
                .get(k)
                .map(|rs| {
                    rs.iter()
                        .map(|r| replay_with(r, blobs, &options, run))
                        .collect()
                })
                .unwrap_or_default();
            verdict(&outcomes)
        })
        .collect()
}

fn evaluator(
    site: EvalSite,
    text: &[u8],
    env: &mut expr::EvalEnv,
) -> Result<exif_oxide_engine::perl::Scalar, exif_oxide_engine::perl::PerlError> {
    expr::eval_expression(site, text, env)
}

/// Non-blank, non-comment lines of Rust source.
fn code_lines(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//"))
        .count()
}

fn tally(out: &mut String, title: &str, keys: &[Key], verdicts: &[Verdict]) {
    let mut fam: BTreeMap<&str, BTreeMap<String, usize>> = BTreeMap::new();
    for (k, v) in keys.iter().zip(verdicts) {
        let label = match v {
            Verdict::Pass => "pass".to_string(),
            Verdict::Wrong(_) => "WRONG".to_string(),
            Verdict::Unsupported(c) => format!("unsupported: {c}"),
            Verdict::NotRecorded(c) => format!("input not recorded: {c}"),
            Verdict::NotReached => "not reached".to_string(),
        };
        *fam.entry(family(&k.2))
            .or_default()
            .entry(label)
            .or_default() += 1;
    }
    writeln!(out, "\n### {title} ({} candidates)\n", keys.len()).unwrap();
    for (f, counts) in &fam {
        let total: usize = counts.values().sum();
        let parts: Vec<String> = counts.iter().map(|(l, n)| format!("{n} {l}")).collect();
        writeln!(out, "- {f} ({total}): {}", parts.join(", ")).unwrap();
    }
    for (k, v) in keys.iter().zip(verdicts) {
        if let Verdict::Wrong(w) = v {
            writeln!(out, "  - WRONG {} {:?}: {w}", k.0, k.2).unwrap();
        }
    }
}

#[test]
#[ignore = "the experiment report; needs the 13.59 and 13.60 traces"]
fn expression_experiment() {
    let split = load_split();
    let root = project_root();
    let dir59 = root.join(".cache/perl-differential/canon-all");
    let dir60 = root.join(".cache/perl-differential/canon-all-13.60");
    let rec59 = records_by_key(&dir59);
    let rec60 = records_by_key(&dir60);
    let sets: [(&str, &Records, &Path); 3] = [
        ("dev", &rec59, &dir59),
        ("held_out", &rec59, &dir59),
        ("new_in_13.60", &rec60, &dir60),
    ];
    let mut out = String::new();
    writeln!(out, "\n## Evaluator alone (hand ports bypassed)").unwrap();
    for (set, recs, dir) in &sets {
        let keys = candidates(&split, set);
        let verdicts = evaluate(&keys, recs, &dir.join("blobs"), &evaluator);
        tally(&mut out, set, &keys, &verdicts);
    }
    // size and pass rate: evaluator against the 60 hand ports
    let sample = candidates(&split, "hand_port_sample");
    let ports: HashMap<(&str, &str), &hand_ports::SamplePort> = hand_ports::SAMPLE_PORTS
        .iter()
        .map(|p| ((p.kind, p.text), p))
        .collect();
    let blobs = dir59.join("blobs");
    let eval_verdicts = evaluate(&sample, &rec59, &blobs, &evaluator);
    let hand_run = |site: EvalSite, text: &[u8], env: &mut expr::EvalEnv| {
        let text = std::str::from_utf8(text).unwrap();
        match ports.get(&(site.kind(), text)) {
            Some(p) => expr::at_site(site, || (p.port)(env)),
            None => Err(exif_oxide_engine::perl::PerlError::Unsupported(
                "no sample hand port".into(),
            )),
        }
    };
    let hand_verdicts = evaluate(&sample, &rec59, &blobs, &hand_run);
    writeln!(
        out,
        "\n## 60 sampled candidates: evaluator against hand ports"
    )
    .unwrap();
    tally(&mut out, "evaluator", &sample, &eval_verdicts);
    tally(&mut out, "hand ports", &sample, &hand_verdicts);
    let src = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
    let evaluator_lines: usize = [
        "engine/src/expr/parse.rs",
        "engine/src/expr/eval.rs",
        "engine/src/expr/binding.rs",
    ]
    .iter()
    .map(|p| code_lines(&src(p)))
    .sum();
    // the shared helpers at the top of hand_ports.rs count once, the ports
    // themselves (after the "the ports" marker) per port
    let hand_src = src("engine/tests/expr/experiment/hand_ports.rs");
    let marker = hand_src
        .find("// ----- the ports")
        .expect("hand_ports.rs marks where the ports start");
    let shared_lines = code_lines(&hand_src[..marker]);
    let port_lines = code_lines(&hand_src[marker..]);
    let per_port = port_lines as f64 / ports.len().max(1) as f64;
    writeln!(
        out,
        "\nEvaluator: {evaluator_lines} code lines (parse.rs, eval.rs, binding.rs). Hand ports of the sample: {port_lines} code lines for {} ports ({per_port:.1} per port) plus {shared_lines} shared lines; extrapolated to 2,160 strings: {:.0} lines.",
        ports.len(),
        per_port * 2160.0 + shared_lines as f64
    )
    .unwrap();
    // which evaluator these numbers describe, and what was seen before the
    // held-out run
    let blob_ids: Vec<String> = ["parse.rs", "eval.rs", "binding.rs"]
        .iter()
        .map(|f| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .arg("hash-object")
                .arg(format!("engine/src/expr/{f}"))
                .output()
                .expect("git hash-object");
            assert!(out.status.success(), "git hash-object {f} failed");
            format!("{f} {}", String::from_utf8_lossy(&out.stdout).trim())
        })
        .collect();
    let held: Vec<Key> = candidates(&split, "held_out");
    let sampled_held = sample.iter().filter(|k| held.contains(k)).count();
    writeln!(
        out,
        "\nEvaluator sources (git blob ids): {}. Caveats: the full list of reached strings was read before the split; {sampled_held} of the 60 hand-ported samples are held-out strings; the evaluator was developed against the goldens test, which requires zero wrong results on every 13.59 record (held-out strings included), and the synthetic tests quote some held-out strings. Only the new_in_13.60 candidates were in no development test. The pass rates also depend on expr/mod.rs, perl/ and regex.rs, which the blob ids don't cover.",
        blob_ids.join(", ")
    )
    .unwrap();
    // cost of interpreting at run time: parsing every candidate's text
    let all: Vec<Key> = ["dev", "held_out"]
        .iter()
        .flat_map(|s| candidates(&split, s))
        .collect();
    let rounds = 200;
    let start = std::time::Instant::now();
    for _ in 0..rounds {
        for k in &all {
            std::hint::black_box(parse::parse(std::hint::black_box(k.2.as_bytes())).is_ok());
        }
    }
    let attempts = rounds * all.len();
    let per_parse = start.elapsed().as_secs_f64() / attempts as f64;
    let records: usize = all.iter().map(|k| rec59.get(k).map_or(0, Vec::len)).sum();
    writeln!(
        out,
        "\nParsing: {:.2} µs per candidate text (mean over {} parse attempts, this build's profile); the slice evaluates these candidates {} times on 259 files, so parsing every evaluation would cost about {:.0} µs per file.",
        per_parse * 1e6,
        attempts,
        records,
        per_parse * 1e6 * records as f64 / 259.0
    )
    .unwrap();
    match std::env::var("EXPR_EXPERIMENT_REPORT") {
        Ok(path) => std::fs::write(path, &out).unwrap(),
        Err(_) => println!("{out}"),
    }
}

/// No sampled hand port gives a result that differs from Perl on any record
/// of its string (an Unsupported or not-recorded record is not a failure).
#[test]
#[ignore = "needs the traces from engine/tests/expr/record-goldens.sh"]
fn sampled_hand_ports_match_perl() {
    let dir = project_root().join(".cache/perl-differential/canon-all");
    let recs = records_by_key(&dir);
    let options = argv_options();
    let blobs = dir.join("blobs");
    let mut failures = Vec::new();
    for p in hand_ports::SAMPLE_PORTS {
        let key = recs
            .keys()
            .find(|(k, _, t)| k == p.kind && t == p.text)
            .unwrap_or_else(|| panic!("sample port for an unreached string {:?}", p.text));
        let site = site_from_trace(&key.0, &key.1).unwrap();
        let run =
            |_: EvalSite, _: &[u8], env: &mut expr::EvalEnv| expr::at_site(site, || (p.port)(env));
        for r in &recs[key] {
            if let Outcome::Wrong(w) = replay_with(r, &blobs, &options, &run) {
                failures.push(format!("{} {:?}: {w}", p.kind, p.text));
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
