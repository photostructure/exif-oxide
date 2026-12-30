//! Replays every table expression and code reference vendored ExifTool
//! evaluated on the milestone-1 Canon slice (259 files, `-j -struct -G
//! -all`) through `exif_oxide_engine::expr`, and requires each evaluation the
//! engine runs to reproduce Perl's result, die, warnings and state changes.
//!
//! The traces are not committed: `engine/tests/expr/record-goldens.sh`
//! writes them to `.cache/perl-differential/canon-all/` (it needs the second
//! corpus in ~/src/test-images). The tests are ignored by default so `make
//! verify` passes in a checkout without them; run them with
//! `cargo test -p exif-oxide-engine --test expr_goldens -- --ignored`. With
//! `--ignored`, missing or incomplete traces fail.
//!
//! An evaluation the engine doesn't run (Unsupported) is counted, not
//! failed: the request it belongs to replays on real ExifTool.

#[path = "expr/support.rs"]
mod support;

use std::collections::BTreeMap;

use support::{argv_options, golden_dir, load_records, record_key, replay, Outcome};

#[derive(Default)]
struct Tally {
    pass: usize,
    wrong: Vec<String>,
    unsupported: BTreeMap<String, usize>,
    not_recorded: BTreeMap<String, usize>,
}

fn run(label: &str) -> BTreeMap<String, Tally> {
    let dir = golden_dir();
    let blobs = dir.join("blobs");
    let options = argv_options();
    let mut by_key: BTreeMap<String, Tally> = BTreeMap::new();
    for (file, r) in load_records(&dir) {
        let (site, text) = record_key(&r).unwrap();
        let t = by_key.entry(format!("{site:?} {text:?}")).or_default();
        match replay(&r, &blobs, &options) {
            Outcome::Pass => t.pass += 1,
            Outcome::Wrong(why) => t.wrong.push(format!("{file} seq {}: {why}", r["seq"])),
            Outcome::Unsupported(why) => *t.unsupported.entry(why).or_default() += 1,
            Outcome::NotRecorded(why) => *t.not_recorded.entry(why).or_default() += 1,
        }
    }
    let n = by_key.len();
    let all_pass = by_key
        .values()
        .filter(|t| t.wrong.is_empty() && t.unsupported.is_empty() && t.not_recorded.is_empty())
        .count();
    let wrong = by_key.values().filter(|t| !t.wrong.is_empty()).count();
    let unsupported = by_key
        .values()
        .filter(|t| t.wrong.is_empty() && !t.unsupported.is_empty())
        .count();
    if let Ok(path) = std::env::var("EXPR_GOLDENS_REPORT") {
        let mut out = String::new();
        for (key, t) in &by_key {
            out.push_str(&format!(
                "{key}\tpass={}\twrong={}\tunsupported={:?}\tnot_recorded={:?}\t{}\n",
                t.pass,
                t.wrong.len(),
                t.unsupported,
                t.not_recorded,
                t.wrong.first().map(String::as_str).unwrap_or("")
            ));
        }
        std::fs::write(format!("{path}.{}", label.replace(' ', "-")), out).unwrap();
    }
    println!("{label}: {n} distinct table code items; {all_pass} pass on every record, {wrong} wrong, {unsupported} unsupported on some record");
    by_key
}

fn assert_none_wrong(by_key: &BTreeMap<String, Tally>) {
    let mut failures = Vec::new();
    for (key, t) in by_key {
        if !t.wrong.is_empty() {
            failures.push(format!(
                "{key}: {} wrong, first: {}",
                t.wrong.len(),
                t.wrong[0]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} items differ from Perl:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Every evaluation the engine runs matches Perl.
#[test]
#[ignore = "needs the traces from engine/tests/expr/record-goldens.sh"]
fn table_code_matches_perl() {
    let by_key = run("goldens");
    assert_none_wrong(&by_key);
}
