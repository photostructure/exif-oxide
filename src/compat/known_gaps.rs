//! Known-gap allowlist for the ExifTool compatibility oracle.
//!
//! `test_exiftool_compatibility` (`tests/exiftool_compatibility_tests.rs`) is a
//! hard gate over observations. An observation is one key, printed by either
//! tool, in one snapshot file. Every observation whose value diverges from the committed
//! ExifTool snapshot must be listed here, in a group with a `reason` and a
//! `reference` (a `_todo/…` TPP path or an ExifTool source citation), or the
//! test fails. An allowlisted observation that matches ExifTool also fails the
//! test, so the entry gets removed. Entries name the file, so a tag that is
//! allowlisted for one file still fails the gate when it diverges in another.
//!
//! The backing data lives in `config/compat_known_gaps.json`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// One group of allowlisted observations sharing a root cause.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KnownGapGroup {
    /// Why these observations diverge from ExifTool. Must be non-empty.
    pub reason: String,
    /// Where the gap is tracked: a `_todo/…` TPP path or an ExifTool
    /// `file:line` citation. Must be non-empty.
    pub reference: String,
    /// `Group:Tag` -> the snapshot source files (relative to the crate root)
    /// in which that tag diverges.
    pub observations: BTreeMap<String, Vec<String>>,
}

/// The on-disk shape of `config/compat_known_gaps.json`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KnownGapsConfig {
    pub groups: Vec<KnownGapGroup>,
}

/// Parsed, validated allowlist plus a flattened `(file, tag) -> group` map.
#[derive(Debug, Clone)]
pub struct KnownGaps {
    observation_to_group: HashMap<(String, String), usize>,
}

impl KnownGaps {
    /// Parse and validate an allowlist from JSON text.
    ///
    /// Errors on an empty `reason` or `reference` (after trimming), a tag with
    /// no files, and any `(file, tag)` observation listed twice, in one group
    /// or across groups.
    pub fn parse(json: &str) -> Result<Self, String> {
        let config: KnownGapsConfig = serde_json::from_str(json)
            .map_err(|e| format!("failed to parse compat_known_gaps.json: {e}"))?;

        let mut observation_to_group = HashMap::new();
        for (idx, group) in config.groups.iter().enumerate() {
            if group.reason.trim().is_empty() {
                return Err(format!(
                    "known-gaps group #{idx} (reference {:?}) has an empty `reason`",
                    group.reference
                ));
            }
            if group.reference.trim().is_empty() {
                return Err(format!(
                    "known-gaps group #{idx} (reason {:?}) has an empty `reference`",
                    group.reason
                ));
            }
            for (tag, files) in &group.observations {
                if files.is_empty() {
                    return Err(format!(
                        "known-gaps group #{idx} lists tag {tag:?} with no files"
                    ));
                }
                for file in files {
                    let key = (file.clone(), tag.clone());
                    if let Some(prev) = observation_to_group.insert(key, idx) {
                        return Err(format!(
                            "observation {tag:?} in {file:?} is listed twice (groups #{prev} and #{idx}); \
                             each observation must appear exactly once"
                        ));
                    }
                }
            }
        }

        Ok(Self {
            observation_to_group,
        })
    }

    /// Load and validate `config/compat_known_gaps.json` from the crate root.
    pub fn load() -> Result<Self, String> {
        let json = std::fs::read_to_string(Self::PATH)
            .map_err(|e| format!("failed to read {}: {e}", Self::PATH))?;
        Self::parse(&json)
    }

    /// Absolute path of the backing JSON file.
    pub const PATH: &'static str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/config/compat_known_gaps.json");

    /// True if `tag` diverging in `file` is allowlisted.
    pub fn contains(&self, file: &str, tag: &str) -> bool {
        self.observation_to_group
            .contains_key(&(file.to_string(), tag.to_string()))
    }

    /// Every allowlisted `(file, tag)` observation.
    pub fn observations(&self) -> impl Iterator<Item = (&str, &str)> {
        self.observation_to_group
            .keys()
            .map(|(file, tag)| (file.as_str(), tag.as_str()))
    }
}

impl KnownGapsConfig {
    /// Read `config/compat_known_gaps.json` without validating it, so
    /// [`KnownGapsConfig::regenerate`] can rewrite a file that still holds an
    /// untriaged group.
    pub fn read() -> Result<Self, String> {
        let json = std::fs::read_to_string(KnownGaps::PATH)
            .map_err(|e| format!("failed to read {}: {e}", KnownGaps::PATH))?;
        serde_json::from_str(&json).map_err(|e| format!("failed to parse {}: {e}", KnownGaps::PATH))
    }

    /// Rewrite the allowlist to match `current`, the `(file, tag)` observations
    /// that diverge today. Observations already in a group stay there, entries
    /// that no longer diverge are dropped, and new observations go into a final
    /// group with an empty `reason` and `reference`. [`KnownGaps::parse`]
    /// rejects that group, so the gate keeps failing until someone triages it.
    pub fn regenerate(&self, current: &BTreeSet<(String, String)>) -> Self {
        let mut placed: BTreeSet<(String, String)> = BTreeSet::new();
        let mut groups: Vec<KnownGapGroup> = Vec::new();
        let mut untriaged: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for group in &self.groups {
            // Only the group this function writes counts as untriaged; a group
            // whose reason is filled in but whose reference is not keeps its
            // reason (parse() still rejects it until the reference is added).
            let is_untriaged = group.reason.trim().is_empty() && group.reference.trim().is_empty();
            let mut kept: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (tag, files) in &group.observations {
                for file in files {
                    let key = (file.clone(), tag.clone());
                    if current.contains(&key) && placed.insert(key) {
                        let target = if is_untriaged {
                            &mut untriaged
                        } else {
                            &mut kept
                        };
                        target.entry(tag.clone()).or_default().push(file.clone());
                    }
                }
            }
            if !is_untriaged && !kept.is_empty() {
                groups.push(KnownGapGroup {
                    reason: group.reason.clone(),
                    reference: group.reference.clone(),
                    observations: kept,
                });
            }
        }

        for (file, tag) in current {
            if !placed.contains(&(file.clone(), tag.clone())) {
                untriaged.entry(tag.clone()).or_default().push(file.clone());
            }
        }

        if !untriaged.is_empty() {
            groups.push(KnownGapGroup {
                reason: String::new(),
                reference: String::new(),
                observations: untriaged,
            });
        }
        for group in &mut groups {
            for files in group.observations.values_mut() {
                files.sort();
            }
        }
        Self { groups }
    }

    /// Write this allowlist to `config/compat_known_gaps.json`.
    pub fn write(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).expect("KnownGapsConfig serializes");
        std::fs::write(KnownGaps::PATH, json + "\n")
            .map_err(|e| format!("failed to write {}: {e}", KnownGaps::PATH))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_GROUPS: &str = r#"{
        "groups": [
            {
                "reason": "video read support not implemented",
                "reference": "_todo/20260703-P1-quicktime-video-read.md",
                "observations": {
                    "QuickTime:Duration": ["a.mov", "b.mov"],
                    "Composite:Megapixels": ["a.mov"]
                }
            },
            {
                "reason": "binary extraction pending",
                "reference": "_todo/P1-BINARY-EXTRACTION-ALL-FORMATS.md",
                "observations": { "EXIF:JpgFromRaw": ["c.nef"] }
            }
        ]
    }"#;

    #[test]
    fn parses_happy_path_and_flattens_observations() {
        let gaps = KnownGaps::parse(TWO_GROUPS).expect("should parse");
        assert!(gaps.contains("a.mov", "QuickTime:Duration"));
        assert!(gaps.contains("b.mov", "QuickTime:Duration"));
        assert!(gaps.contains("c.nef", "EXIF:JpgFromRaw"));
        assert_eq!(gaps.observations().count(), 4);
    }

    /// The point of a per-file allowlist: a tag allowlisted for one file is not
    /// allowlisted for another (Composite:Megapixels on a .mov must not cover a .dng).
    #[test]
    fn allowlisted_tag_is_not_allowlisted_in_other_files() {
        let gaps = KnownGaps::parse(TWO_GROUPS).expect("should parse");
        assert!(gaps.contains("a.mov", "Composite:Megapixels"));
        assert!(!gaps.contains("DNG.dng", "Composite:Megapixels"));
        assert!(!gaps.contains("b.mov", "Composite:Megapixels"));
    }

    #[test]
    fn rejects_observation_listed_in_two_groups() {
        let json = r#"{
            "groups": [
                { "reason": "one", "reference": "ref", "observations": { "EXIF:PreviewImage": ["x.jpg"] } },
                { "reason": "two", "reference": "ref", "observations": { "EXIF:PreviewImage": ["x.jpg"] } }
            ]
        }"#;
        let err = KnownGaps::parse(json).expect_err("duplicate observation must be rejected");
        assert!(err.contains("listed twice"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_observation_listed_twice_in_one_group() {
        let json = r#"{
            "groups": [
                { "reason": "one", "reference": "ref", "observations": { "EXIF:Make": ["x.jpg", "x.jpg"] } }
            ]
        }"#;
        let err = KnownGaps::parse(json).expect_err("duplicate observation must be rejected");
        assert!(err.contains("listed twice"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_tag_with_no_files() {
        let json = r#"{
            "groups": [
                { "reason": "one", "reference": "ref", "observations": { "EXIF:Make": [] } }
            ]
        }"#;
        let err = KnownGaps::parse(json).expect_err("empty file list must be rejected");
        assert!(err.contains("no files"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_empty_reason() {
        let json = r#"{
            "groups": [
                { "reason": "   ", "reference": "some ref", "observations": { "EXIF:Foo": ["x.jpg"] } }
            ]
        }"#;
        let err = KnownGaps::parse(json).expect_err("empty reason must be rejected");
        assert!(err.contains("empty `reason`"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_empty_reference() {
        let json = r#"{
            "groups": [
                { "reason": "some reason", "reference": "", "observations": { "EXIF:Foo": ["x.jpg"] } }
            ]
        }"#;
        let err = KnownGaps::parse(json).expect_err("empty reference must be rejected");
        assert!(err.contains("empty `reference`"), "unexpected error: {err}");
    }

    /// The pre-2026-11 tag-level format must not parse as an empty allowlist.
    #[test]
    fn rejects_legacy_tag_level_format() {
        let json =
            r#"{ "groups": [ { "reason": "r", "reference": "ref", "tags": ["EXIF:Make"] } ] }"#;
        assert!(KnownGaps::parse(json).is_err());
    }

    fn obs(file: &str, tag: &str) -> (String, String) {
        (file.to_string(), tag.to_string())
    }

    #[test]
    fn regenerate_keeps_drops_and_appends_untriaged() {
        let config: KnownGapsConfig = serde_json::from_str(TWO_GROUPS).unwrap();
        // b.mov's Duration now matches; c.jpg's Make is a new divergence.
        let current: BTreeSet<_> = [
            obs("a.mov", "QuickTime:Duration"),
            obs("a.mov", "Composite:Megapixels"),
            obs("c.nef", "EXIF:JpgFromRaw"),
            obs("c.jpg", "EXIF:Make"),
        ]
        .into_iter()
        .collect();

        let regenerated = config.regenerate(&current);
        assert_eq!(regenerated.groups.len(), 3);
        assert_eq!(
            regenerated.groups[0].observations["QuickTime:Duration"],
            vec!["a.mov".to_string()]
        );
        assert_eq!(regenerated.groups[1].reason, "binary extraction pending");
        let untriaged = &regenerated.groups[2];
        assert_eq!(untriaged.reason, "");
        assert_eq!(
            untriaged.observations["EXIF:Make"],
            vec!["c.jpg".to_string()]
        );

        // The untriaged group keeps the gate failing until someone fills it in.
        let json = serde_json::to_string(&regenerated).unwrap();
        assert!(KnownGaps::parse(&json)
            .unwrap_err()
            .contains("empty `reason`"));
    }

    #[test]
    fn regenerate_drops_groups_with_no_remaining_observations() {
        let config: KnownGapsConfig = serde_json::from_str(TWO_GROUPS).unwrap();
        let current: BTreeSet<_> = [obs("c.nef", "EXIF:JpgFromRaw")].into_iter().collect();
        let regenerated = config.regenerate(&current);
        assert_eq!(regenerated.groups.len(), 1);
        assert_eq!(regenerated.groups[0].reason, "binary extraction pending");
    }

    #[test]
    fn regenerate_keeps_a_reason_whose_reference_is_still_empty() {
        let config: KnownGapsConfig = serde_json::from_str(
            r#"{"groups": [{"reason": "half-triaged", "reference": "",
                "observations": {"EXIF:Make": ["x.jpg"]}}]}"#,
        )
        .unwrap();
        let current: BTreeSet<_> = [obs("x.jpg", "EXIF:Make")].into_iter().collect();
        let regenerated = config.regenerate(&current);
        assert_eq!(regenerated.groups.len(), 1);
        assert_eq!(regenerated.groups[0].reason, "half-triaged");
    }
}
