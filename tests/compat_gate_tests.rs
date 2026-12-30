//! Tests for the compatibility gate (`exif_oxide::compat::gate`) against the
//! exif-oxide binary. They use only files in git (the committed snapshots and
//! the ExifTool submodule's t/images), so they run in CI without test-images/.

use exif_oxide::compat::{gate, KnownGaps, ORACLE_ARGV};
use serde_json::Value;
use std::path::Path;

/// The binary under test.
const ENGINE: &str = env!("CARGO_BIN_EXE_exif-oxide");
const CANON_JPG: &str = "third-party/exiftool/t/images/Canon.jpg";

fn snapshot(source_file: &str, exiftool: Value) -> gate::Snapshot {
    gate::Snapshot {
        source_file: source_file.to_string(),
        argv: ORACLE_ARGV.iter().map(|a| a.to_string()).collect(),
        exiftool_version: "13.59".to_string(),
        exiftool,
    }
}

/// A manifest entry for `path`, with the file's real SHA-256 when it exists.
fn fixture(path: &str) -> gate::Fixture {
    gate::Fixture {
        path: path.to_string(),
        sha256: gate::sha256_of(path).unwrap_or_default(),
        format: "JPEG".to_string(),
    }
}

/// Run the gate on `snapshots`, with a manifest that lists exactly their files.
fn run_gate(snapshots: &[gate::Snapshot], tags_filter: Option<Vec<String>>) -> gate::GateRun {
    let manifest: Vec<_> = snapshots.iter().map(|s| fixture(&s.source_file)).collect();
    gate::run(ENGINE, &manifest, snapshots, tags_filter)
}

/// The committed snapshot for t/images/Canon.jpg (a git submodule file,
/// so it is present wherever the repo is checked out with submodules).
fn canon_snapshot() -> gate::Snapshot {
    let dir = Path::new("generated/exiftool-json");
    gate::load_snapshots(dir)
        .unwrap()
        .into_iter()
        .find(|s| s.source_file == CANON_JPG)
        .expect("Canon.jpg snapshot")
}

fn no_gaps() -> KnownGaps {
    KnownGaps::parse(r#"{"groups": []}"#).unwrap()
}

#[test]
fn missing_source_file_fails_the_gate() {
    let snapshots = [snapshot(
        "test-images/no-such-dir/missing.jpg",
        serde_json::json!({"SourceFile": "test-images/no-such-dir/missing.jpg"}),
    )];
    let run = run_gate(&snapshots, None);
    let err = run.check(&no_gaps()).unwrap_err();
    assert!(
        err.contains("test-images/no-such-dir/missing.jpg: source file missing"),
        "{err}"
    );
}

#[test]
fn engine_failure_fails_the_gate() {
    let run = gate::run(
        "target/no-such-engine",
        &[fixture(CANON_JPG)],
        &[canon_snapshot()],
        None,
    );
    assert_eq!(run.files_tested, 0);
    let err = run.check(&no_gaps()).unwrap_err();
    assert!(
        err.contains(&format!("{CANON_JPG}: engine failed")),
        "{err}"
    );
}

#[test]
fn divergence_outside_the_allowlist_fails_the_gate() {
    let mut canon = canon_snapshot();
    canon.exiftool["EXIF:Make"] = Value::String("Not Canon".to_string());
    let run = run_gate(&[canon], None);
    let err = run.check(&no_gaps()).unwrap_err();
    assert!(err.contains("EXIF:Make"), "{err}");
}

/// TAGS_FILTER still asserts: it limits the stale check to the filtered
/// tags instead of switching assertions off.
#[test]
fn tags_filter_limits_the_stale_check_to_its_tags() {
    let canon = canon_snapshot();
    assert_eq!(canon.exiftool["EXIF:Make"], "Canon");
    let gaps = KnownGaps::parse(
        r#"{"groups": [{"reason": "r", "reference": "ref",
            "observations": {"EXIF:Make": ["third-party/exiftool/t/images/Canon.jpg"]}}]}"#,
    )
    .unwrap();

    let make = run_gate(
        std::slice::from_ref(&canon),
        Some(vec!["EXIF:Make".to_string()]),
    );
    let err = make.check(&gaps).unwrap_err();
    assert!(
        err.contains("now MATCH") && err.contains("EXIF:Make"),
        "{err}"
    );

    let model = run_gate(&[canon], Some(vec!["EXIF:Model".to_string()]));
    assert_eq!(model.check(&gaps), Ok(()));
}

/// A filtered run must compare something for every filtered tag: a
/// key absent from every exercised file would otherwise pass
/// with nothing compared.
#[test]
fn tags_filter_tag_with_no_observations_fails_the_gate() {
    let canon = canon_snapshot();
    assert!(canon.exiftool.get("QuickTime:Duration").is_none());
    let run = run_gate(&[canon], Some(vec!["QuickTime:Duration".to_string()]));
    let err = run.check(&no_gaps()).unwrap_err();
    assert!(
        err.contains("QuickTime:Duration") && err.contains("compared nothing"),
        "{err}"
    );
}

/// With inputs missing, an allowlisted tag that diverges only in those
/// inputs is not evidence of a fix, so the gate must not tell the reader
/// to delete it.
#[test]
fn unexercised_inputs_suppress_the_stale_check() {
    let snapshots = [snapshot(
        "test-images/no-such-dir/missing.jpg",
        serde_json::json!({"SourceFile": "test-images/no-such-dir/missing.jpg"}),
    )];
    let gaps = KnownGaps::parse(
        r#"{"groups": [{"reason": "r", "reference": "ref",
            "observations": {"EXIF:Make": ["third-party/exiftool/t/images/Canon.jpg"]}}]}"#,
    )
    .unwrap();
    let err = run_gate(&snapshots, None).check(&gaps).unwrap_err();
    assert!(err.contains("source file missing"), "{err}");
    assert!(!err.contains("now MATCH"), "{err}");
}

/// A divergence under a tag that is allowlisted because of some other
/// file must still fail: the per-tag allowlist hid Composite:Megapixels
/// on DNG.dng behind a QuickTime entry.
#[test]
fn allowlisted_tag_still_fails_in_another_file() {
    let mut canon = canon_snapshot();
    canon.exiftool["EXIF:Make"] = Value::String("Not Canon".to_string());
    let gaps = KnownGaps::parse(
        r#"{"groups": [{"reason": "Nikon.jpg diverges", "reference": "ref",
            "observations": {"EXIF:Make": ["third-party/exiftool/t/images/Nikon.jpg"]}}]}"#,
    )
    .unwrap();
    let err = run_gate(&[canon], None).check(&gaps).unwrap_err();
    assert!(
        err.contains("EXIF:Make in third-party/exiftool/t/images/Canon.jpg"),
        "{err}"
    );
}

#[test]
fn allowlisted_observation_passes() {
    let mut canon = canon_snapshot();
    canon.exiftool["EXIF:Make"] = Value::String("Not Canon".to_string());
    let gaps = KnownGaps::parse(
        r#"{"groups": [{"reason": "r", "reference": "ref",
            "observations": {"EXIF:Make": ["third-party/exiftool/t/images/Canon.jpg"]}}]}"#,
    )
    .unwrap();
    // Canon.jpg diverges in other tags too; compare EXIF:Make only.
    let run = run_gate(&[canon], Some(vec!["EXIF:Make".to_string()]));
    assert_eq!(run.check(&gaps), Ok(()));
}

/// The stale check works per observation: when a fix makes one file match
/// but another file still diverges in the same tag, only the matching
/// file's entry is stale.
#[test]
fn stale_check_names_only_the_file_that_now_matches() {
    let canon = canon_snapshot();
    // A second input with Canon.jpg's bytes whose snapshot disagrees on
    // EXIF:Make, so that file still diverges.
    let tmp = tempfile::tempdir().unwrap();
    let copy = tmp.path().join("Canon-copy.jpg");
    std::fs::copy(CANON_JPG, &copy).unwrap();
    let copy = copy.to_str().unwrap().to_string();
    let mut other = snapshot(&copy, canon.exiftool.clone());
    other.exiftool["EXIF:Make"] = Value::String("Not Canon".to_string());

    // json! escapes the native path (backslashes on Windows).
    let gaps_json = serde_json::json!({"groups": [{"reason": "r", "reference": "ref",
        "observations": {"EXIF:Make": [CANON_JPG, &copy]}}]})
    .to_string();
    let gaps = KnownGaps::parse(&gaps_json).unwrap();
    let run = run_gate(&[canon, other], Some(vec!["EXIF:Make".to_string()]));
    let err = run.check(&gaps).unwrap_err();
    assert!(err.contains("now MATCH"), "{err}");
    assert!(err.contains(&format!("EXIF:Make in {CANON_JPG}")), "{err}");
    assert!(!err.contains(&format!("EXIF:Make in {copy}")), "{err}");
}

/// Number tokens compare as written: a snapshot that spells exif-oxide's
/// value with an extra trailing zero (ExifTool's `0.820` against exif-oxide's
/// `0.82` on test-images/example.png) must fail, not parse to the same f64.
#[test]
fn number_text_difference_fails_the_gate() {
    let tag = "EXIF:ExifImageWidth";
    let canon = canon_snapshot();
    let filter = Some(vec![tag.to_string()]);
    assert_eq!(
        run_gate(std::slice::from_ref(&canon), filter.clone()).check(&no_gaps()),
        Ok(()),
        "{tag} must match on Canon.jpg before the respelling"
    );

    let mut respelled = canon;
    let text = respelled.exiftool[tag].as_str().unwrap().to_string();
    respelled.exiftool[tag] = Value::String(format!("{text}.0"));
    let err = run_gate(&[respelled], filter)
        .check(&no_gaps())
        .unwrap_err();
    assert!(err.contains(&format!("{tag} in {CANON_JPG}")), "{err}");
}

#[test]
fn changed_fixture_fails_the_gate() {
    let mut changed = fixture(CANON_JPG);
    changed.sha256 = "0".repeat(64);
    let run = gate::run(ENGINE, &[changed], &[canon_snapshot()], None);
    let err = run.check(&no_gaps()).unwrap_err();
    assert!(
        err.contains(&format!("{CANON_JPG}: SHA-256")) && err.contains("differs from the manifest"),
        "{err}"
    );
}

#[test]
fn snapshot_without_manifest_entry_fails_the_gate() {
    let run = gate::run(ENGINE, &[], &[canon_snapshot()], None);
    let err = run.check(&no_gaps()).unwrap_err();
    assert!(
        err.contains(&format!(
            "{CANON_JPG}: snapshot has no fixture manifest entry"
        )),
        "{err}"
    );
}

#[test]
fn manifest_entry_without_snapshot_fails_the_gate() {
    let run = gate::run(ENGINE, &[fixture(CANON_JPG)], &[], None);
    let err = run.check(&no_gaps()).unwrap_err();
    assert!(err.contains(&format!("{CANON_JPG}: no snapshot")), "{err}");
}

/// Keys outside config/supported_tags.json are compared too: an extra key in
/// exif-oxide's output is a divergence.
#[test]
fn unsupported_keys_are_compared() {
    let mut canon = canon_snapshot();
    let tag = "ExifTool:NotATag";
    canon.exiftool[tag] = Value::String("x".to_string());
    let err = run_gate(&[canon], Some(vec![tag.to_string()]))
        .check(&no_gaps())
        .unwrap_err();
    assert!(err.contains(&format!("{tag} in {CANON_JPG}")), "{err}");
}

/// SourceFile is compared like any other key: an engine that prints another
/// path for the file must fail.
#[test]
fn source_file_is_compared() {
    let mut canon = canon_snapshot();
    canon.exiftool["SourceFile"] = Value::String("wrong/path.jpg".to_string());
    let err = run_gate(&[canon], Some(vec!["SourceFile".to_string()]))
        .check(&no_gaps())
        .unwrap_err();
    assert!(err.contains(&format!("SourceFile in {CANON_JPG}")), "{err}");
}
