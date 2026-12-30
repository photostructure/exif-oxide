//! The ExifTool compatibility gate behind `test_exiftool_compatibility`
//! (`tests/exiftool_compatibility_tests.rs`).
//!
//! The fixture manifest (`config/compat_fixtures.json`) lists every corpus file
//! the gate exercises, with its SHA-256. Each file has a committed snapshot of
//! ExifTool's output that records the argv that produced it. The gate runs the
//! engine under test with that argv and compares every key either tool prints.
//! A fixture that is missing or changed, a snapshot without a manifest entry
//! (or the reverse), and an engine that fails all fail the gate: skipping any
//! of them would shrink the denominator and hide that file's divergences.

use crate::compat::{
    analyze_all_tag_differences, filter_to_custom_tags, load_supported_tags,
    normalize_for_comparison, parse_json_exact, run_engine, without_volatile_tags,
    CompatibilityReport, DifferenceType, KnownGaps, TagDifference,
};
use crate::hash::{ImageDataHasher, ImageHashType};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// The fixture manifest: `config/compat_fixtures.json`.
pub const FIXTURE_MANIFEST: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/config/compat_fixtures.json");

/// One corpus file in the fixture manifest.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    /// Path relative to the crate root, as ExifTool's `SourceFile` prints it.
    pub path: String,
    /// SHA-256 of the file's bytes, lowercase hex.
    pub sha256: String,
    /// ExifTool's FileType for the file.
    pub format: String,
}

/// Read the fixture manifest. Errors on invalid JSON and on a path listed twice.
pub fn load_manifest(path: &Path) -> Result<Vec<Fixture>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let fixtures: Vec<Fixture> = serde_json::from_str(&text)
        .map_err(|e| format!("{} is not a valid fixture manifest: {e}", path.display()))?;
    let mut seen = HashSet::new();
    for fixture in &fixtures {
        if !seen.insert(fixture.path.as_str()) {
            return Err(format!("{} lists {} twice", path.display(), fixture.path));
        }
    }
    Ok(fixtures)
}

/// One committed ExifTool snapshot.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The snapshot's `SourceFile`: the image path relative to the crate root.
    pub source_file: String,
    /// The options ExifTool ran with, before the file name.
    pub argv: Vec<String>,
    /// The ExifTool version that wrote the snapshot.
    pub exiftool_version: String,
    /// ExifTool's JSON object for that image (numbers kept as written).
    pub exiftool: Value,
}

/// Read every `*.json` snapshot in `dir`, sorted by source file.
///
/// A snapshot is `{"argv": [...], "exiftool_version": "...", "output": [object]}`
/// (`tools/generate_exiftool_json.sh`). Errors on an unreadable directory or
/// file, invalid JSON, a snapshot of another shape, and an empty directory.
pub fn load_snapshots(dir: &Path) -> Result<Vec<Snapshot>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| {
        format!(
            "cannot read {}: {e}; run `make compat-gen-force` to generate the ExifTool snapshots",
            dir.display()
        )
    })?;
    let mut snapshots = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot list {}: {e}", dir.display()))?
            .path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let snapshot = parse_json_exact(&content)
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?;
        let shape_error = || {
            format!(
                "{} is not {{\"argv\": [...], \"exiftool_version\": ..., \"output\": [object]}}",
                path.display()
            )
        };
        let argv = snapshot["argv"]
            .as_array()
            .ok_or_else(shape_error)?
            .iter()
            .map(|a| a.as_str().map(str::to_string).ok_or_else(shape_error))
            .collect::<Result<Vec<_>, _>>()?;
        let exiftool_version = snapshot["exiftool_version"]
            .as_str()
            .ok_or_else(shape_error)?
            .to_string();
        let exiftool = match snapshot["output"].as_array().map(Vec::as_slice) {
            Some([object]) if object.is_object() => object.clone(),
            _ => return Err(shape_error()),
        };
        let source_file = exiftool["SourceFile"]
            .as_str()
            .ok_or_else(|| format!("{} has no SourceFile string", path.display()))?
            .to_string();
        snapshots.push(Snapshot {
            source_file,
            argv,
            exiftool_version,
            exiftool,
        });
    }
    if snapshots.is_empty() {
        return Err(format!(
            "no snapshots in {}; run `make compat-gen-force`",
            dir.display()
        ));
    }
    snapshots.sort_by(|a, b| a.source_file.cmp(&b.source_file));
    Ok(snapshots)
}

/// Parse a `TAGS_FILTER` value ("Composite:Lens,EXIF:Make") into tag names.
/// [`GateRun::check`] fails a filter tag that no exercised file emits, so a
/// filtered run never passes having compared nothing.
pub fn parse_tags_filter(value: &str) -> Result<Vec<String>, String> {
    let tags: Vec<String> = value
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if tags.is_empty() {
        return Err("TAGS_FILTER is set but names no tags".to_string());
    }
    Ok(tags)
}

/// SHA-256 of a file's bytes, lowercase hex.
pub fn sha256_of(path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut hasher = ImageDataHasher::new(ImageHashType::Sha256);
    hasher.update(&bytes);
    Ok(hasher.finalize_unchecked())
}

/// The result of comparing an engine against every snapshot.
#[derive(Debug)]
pub struct GateRun {
    /// One entry per (file, key) present in either tool's output.
    pub observations: Vec<TagDifference>,
    /// Inputs that could not be compared, each with its cause.
    pub unexercised: Vec<String>,
    /// Files whose observations were collected.
    pub files_tested: usize,
    /// The TAGS_FILTER subset this run compared, if any.
    pub tags_filter: Option<Vec<String>>,
}

/// Run `engine` (the binary under test) on every fixture in `manifest`, with the argv its snapshot records, and compare its output with
/// the snapshot, key by key. With `tags_filter`, only those keys are compared.
pub fn run(
    engine: &str,
    manifest: &[Fixture],
    snapshots: &[Snapshot],
    tags_filter: Option<Vec<String>>,
) -> GateRun {
    let mut observations = Vec::new();
    let mut unexercised = Vec::new();
    let mut files_tested = 0;

    let by_path: BTreeMap<&str, &Snapshot> = snapshots
        .iter()
        .map(|s| (s.source_file.as_str(), s))
        .collect();
    let listed: HashSet<&str> = manifest.iter().map(|f| f.path.as_str()).collect();
    for snapshot in snapshots {
        if !listed.contains(snapshot.source_file.as_str()) {
            unexercised.push(format!(
                "{}: snapshot has no fixture manifest entry",
                snapshot.source_file
            ));
        }
    }

    for fixture in manifest {
        let file = fixture.path.as_str();
        let Some(snapshot) = by_path.get(file) else {
            unexercised.push(format!("{file}: no snapshot (run `make compat-gen`)"));
            continue;
        };
        // test-images/ is B2-synced, not in git: run `make pull-test-images`.
        if !Path::new(file).exists() {
            unexercised.push(format!("{file}: source file missing"));
            continue;
        }
        match sha256_of(file) {
            Ok(sha) if sha == fixture.sha256 => {}
            Ok(sha) => {
                unexercised.push(format!(
                    "{file}: SHA-256 {sha} differs from the manifest's {}",
                    fixture.sha256
                ));
                continue;
            }
            Err(e) => {
                unexercised.push(format!("{file}: {e}"));
                continue;
            }
        }
        let argv: Vec<&str> = snapshot.argv.iter().map(String::as_str).collect();
        let ours = match run_engine(engine, &argv, file) {
            Ok(ours) => ours,
            Err(e) => {
                unexercised.push(format!("{file}: engine failed: {e}"));
                continue;
            }
        };
        files_tested += 1;

        let (expected, actual) = match &tags_filter {
            Some(tags) => {
                let tag_refs: Vec<&str> = tags.iter().map(String::as_str).collect();
                (
                    filter_to_custom_tags(&snapshot.exiftool, &tag_refs),
                    filter_to_custom_tags(&ours, &tag_refs),
                )
            }
            None => (
                without_volatile_tags(&snapshot.exiftool),
                without_volatile_tags(&ours),
            ),
        };
        observations.extend(analyze_all_tag_differences(
            file,
            &normalize_for_comparison(expected),
            &normalize_for_comparison(actual),
        ));
    }

    GateRun {
        observations,
        unexercised,
        files_tested,
        tags_filter,
    }
}

impl GateRun {
    /// The legacy per-tag view, over the tags in `config/supported_tags.json`:
    /// a tag works only if it matches ExifTool in every exercised file. A tag's sample is its first non-working file in
    /// sorted order, or its first file if it works everywhere.
    pub fn legacy_report(&self) -> CompatibilityReport {
        // SourceFile stays out, as it was before the gate compared it.
        let supported: HashSet<String> = load_supported_tags().into_iter().collect();
        let mut by_tag: HashMap<&str, &TagDifference> = HashMap::new();
        for diff in self
            .observations
            .iter()
            .filter(|d| d.tag != "SourceFile" && supported.contains(&d.tag))
        {
            let replace = match by_tag.get(diff.tag.as_str()) {
                None => true,
                Some(existing) => {
                    existing.difference_type == DifferenceType::Working
                        && diff.difference_type != DifferenceType::Working
                }
            };
            if replace {
                by_tag.insert(&diff.tag, diff);
            }
        }

        let mut report = CompatibilityReport::new();
        report.total_files_tested = self.files_tested;
        report.total_tags_tested = by_tag.len();
        for (tag, diff) in by_tag {
            let diff = diff.clone();
            match diff.difference_type {
                DifferenceType::Working => report.working_tags.push(tag.to_string()),
                DifferenceType::ValueFormatMismatch => report.value_format_mismatches.push(diff),
                DifferenceType::Missing => report.missing_tags.push(diff),
                DifferenceType::DependencyFailure => report.dependency_failures.push(diff),
                DifferenceType::TypeMismatch => report.type_mismatches.push(diff),
                DifferenceType::OnlyInOurs => report.only_in_ours.push(diff),
            }
        }
        report
    }

    /// The `(file, tag)` observations that diverge from ExifTool.
    pub fn diverging(&self) -> BTreeSet<(String, String)> {
        self.observations
            .iter()
            .filter(|d| d.difference_type != DifferenceType::Working)
            .map(|d| (d.sample_file.clone(), d.tag.clone()))
            .collect()
    }

    /// Check this run against the allowlist. Errors, with one line per
    /// problem, when an input could not be exercised, an observation diverges
    /// without an allowlist entry for its file, a TAGS_FILTER tag compared
    /// nothing, or (only when every input was exercised) an allowlisted
    /// observation within TAGS_FILTER, when set, no longer diverges.
    pub fn check(&self, gaps: &KnownGaps) -> Result<(), String> {
        let mut failure = String::new();

        if !self.unexercised.is_empty() {
            let mut lines = self.unexercised.clone();
            lines.sort();
            failure.push_str(&format!(
                "\n❌ {} snapshot input(s) could not be exercised:\n",
                lines.len()
            ));
            for line in &lines {
                failure.push_str(&format!("  {line}\n"));
            }
        }

        let mut unexpected: Vec<&TagDifference> = self
            .observations
            .iter()
            .filter(|d| d.difference_type != DifferenceType::Working)
            .filter(|d| !gaps.contains(&d.sample_file, &d.tag))
            .collect();
        unexpected.sort_by(|a, b| (&a.tag, &a.sample_file).cmp(&(&b.tag, &b.sample_file)));
        if !unexpected.is_empty() {
            failure.push_str(&format!(
                "\n❌ {} observation(s) diverge from ExifTool but are NOT in the allowlist:\n",
                unexpected.len()
            ));
            for d in &unexpected {
                failure.push_str(&format!(
                    "  {} in {} [{:?}] expected={} got={}\n",
                    d.tag,
                    d.sample_file,
                    d.difference_type,
                    TagDifference::format_value_truncated(&d.expected),
                    TagDifference::format_value_truncated(&d.actual),
                ));
            }
            failure.push_str(
                "\n→ Fix each one, or allowlist it in config/compat_known_gaps.json with a reason \
                 and reference (COMPAT_WRITE_GAPS=1 adds new ones to an untriaged group to fill in).\n",
            );
        }

        if let Some(filter) = &self.tags_filter {
            let observed: HashSet<&str> =
                self.observations.iter().map(|d| d.tag.as_str()).collect();
            for tag in filter.iter().filter(|t| !observed.contains(t.as_str())) {
                failure.push_str(&format!(
                    "\n❌ TAGS_FILTER tag {tag} compared nothing: neither ExifTool nor exif-oxide \
                     emits it in any exercised file\n"
                ));
            }
        }

        // An allowlisted observation that no longer diverges is stale only if
        // every input was exercised: one in an unexercised file would be
        // listed here wrongly, and the unexercised section above already
        // fails the gate.
        if !self.unexercised.is_empty() {
            return Err(failure);
        }
        let diverging = self.diverging();
        let mut stale: Vec<(&str, &str)> = gaps
            .observations()
            .filter(|(_, tag)| {
                self.tags_filter
                    .as_ref()
                    .is_none_or(|f| f.iter().any(|x| x == tag))
            })
            .filter(|(file, tag)| !diverging.contains(&(file.to_string(), tag.to_string())))
            .collect();
        stale.sort_by(|a, b| (a.1, a.0).cmp(&(b.1, b.0)));
        if !stale.is_empty() {
            failure.push_str(&format!(
                "\n❌ {} allowlisted observation(s) now MATCH ExifTool and must be removed from \
                 config/compat_known_gaps.json (ratchet; COMPAT_WRITE_GAPS=1 removes them):\n",
                stale.len()
            ));
            for (file, tag) in &stale {
                failure.push_str(&format!("  {tag} in {file}\n"));
            }
        }

        if failure.is_empty() {
            Ok(())
        } else {
            Err(failure)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_snapshots_rejects_bad_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(load_snapshots(&dir.join("absent"))
            .unwrap_err()
            .contains("cannot read"));
        assert!(load_snapshots(dir).unwrap_err().contains("no snapshots"));

        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{not json").unwrap();
        assert!(load_snapshots(dir)
            .unwrap_err()
            .contains("is not valid JSON"));

        // The pre-manifest shape: ExifTool's object, not wrapped with its argv.
        std::fs::write(&bad, r#"{"SourceFile": "x.jpg", "EXIF:Make": "Canon"}"#).unwrap();
        assert!(load_snapshots(dir).unwrap_err().contains("is not {"));

        std::fs::write(
            &bad,
            r#"{"argv": ["-j"], "exiftool_version": "13.59", "output": [{}, {}]}"#,
        )
        .unwrap();
        assert!(load_snapshots(dir).unwrap_err().contains("is not {"));

        std::fs::write(
            &bad,
            r#"{"argv": ["-j"], "exiftool_version": "13.59", "output": [{"EXIF:Make": "Canon"}]}"#,
        )
        .unwrap();
        assert!(load_snapshots(dir)
            .unwrap_err()
            .contains("has no SourceFile"));
    }

    #[test]
    fn load_snapshots_reads_argv_and_output() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("x.json"),
            r#"{"argv": ["-j", "-struct", "-G"], "exiftool_version": "13.59",
                "output": [{"SourceFile": "x.jpg", "EXIF:Software": 1.00}]}"#,
        )
        .unwrap();
        let snapshots = load_snapshots(tmp.path()).unwrap();
        assert_eq!(snapshots[0].source_file, "x.jpg");
        assert_eq!(snapshots[0].argv, ["-j", "-struct", "-G"]);
        assert_eq!(
            crate::compat::number_text(&snapshots[0].exiftool["EXIF:Software"]),
            Some("1.00")
        );
    }

    #[test]
    fn load_manifest_rejects_duplicates_and_unknown_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("m.json");
        let entry = r#"{"path": "x.jpg", "sha256": "ab", "format": "JPEG"}"#;
        std::fs::write(&path, format!("[{entry}, {entry}]")).unwrap();
        assert!(load_manifest(&path).unwrap_err().contains("twice"));
        std::fs::write(
            &path,
            r#"[{"path": "x.jpg", "sha256": "ab", "format": "JPEG", "size": 1}]"#,
        )
        .unwrap();
        assert!(load_manifest(&path)
            .unwrap_err()
            .contains("not a valid fixture manifest"));
        std::fs::write(&path, format!("[{entry}]")).unwrap();
        assert_eq!(load_manifest(&path).unwrap()[0].format, "JPEG");
    }

    #[test]
    fn tags_filter_rejects_an_empty_filter() {
        assert!(parse_tags_filter(" , ")
            .unwrap_err()
            .contains("names no tags"));
        assert_eq!(
            parse_tags_filter("EXIF:Make, ExifTool:Warning").unwrap(),
            vec!["EXIF:Make".to_string(), "ExifTool:Warning".to_string()]
        );
    }
}
