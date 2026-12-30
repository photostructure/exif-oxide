# TPP: Compatibility Oracle v2 — Common-Media Contract and Matrix

## Summary

The current compatibility gate is a useful conservative ratchet, but its
headline is easy to overread. The verified baseline is 23 of 191 configured
and observed tag names matching ExifTool in every exercised file. It is not
23 of all 272 configured tags, and it does not measure the rest of ExifTool.
One mismatch in any file makes the entire tag fail, while the report assigns
that tag to only the first failing file. Real improvements can therefore be
hidden or attributed to the wrong format.

Build an explicit common-media contract and a committed file x tag
observation matrix. Preserve the existing works-everywhere ratchet, add
format/manufacturer/required-tag views, make missing mandatory corpus inputs
fail, and use the pinned ExifTool 13.59 executable for every oracle path.

Success means each Tier 1 claim is supported by an exercised observation or
is explicitly delegated to real ExifTool. No percentage may silently shrink
its denominator when corpus files are absent.

## Current phase

- [x] Research & Planning
- [x] Design alternatives
- [x] Task breakdown
- [ ] Write breaking tests
- [ ] Implementation
- [ ] Review & Refinement
- [ ] Final Integration

## Required reading

- [AGENTS.md](../AGENTS.md)
- [TPP-GUIDE.md](../docs/TPP-GUIDE.md)
- [TRUST-EXIFTOOL.md](../docs/TRUST-EXIFTOOL.md)
- [TDD.md](../docs/TDD.md)
- [MILESTONES.md](../docs/MILESTONES.md)
- [snapshot oracle TPP](../_done/20260701-P1-snapshot-oracle-integrity.md)

## Ground truth

- Pinned oracle: `third-party/exiftool/exiftool`, version 13.59.
- Committed snapshots (main `10bbb321`): 381; six are hard-excluded
  (`EXCLUDED_FILES` in `tests/exiftool_compatibility_tests.rs`); 375 are
  exercised.
- Current aggregate (main `10bbb321`): 45/190 observed configured tags work in
  every exercised file; 145 tags are allowlisted.
- Configured supported tags: 272. Required tags: 120. Their overlap is 99;
  21 required tags are outside the supported list.
- Only 72 required keys occur in the snapshot set. Another 27 are configured
  as supported but unobserved.
- Corpus skew: 224 JPEG snapshots, 22 DNG, 21 NEF, 20 CR3, five MOV, four
  HEIC, and zero MP4, AVI, or standalone XMP snapshots. Local test assets do
  contain MP4 and AVI samples, but snapshot generation omits them.
- CI tracks no `test-images` files; the gate runs only with the
  `integration-tests` feature, which CI does not enable.
- The comprehensive binary extraction test is a dashboard: it does not fail
  for mismatched payloads, low success, or zero discovered binary tags.

## Contract

Track four disjoint claims:

1. Tier 1 common-media formats and required metadata.
2. Native supported and exercised observations.
3. Explicit fallback to real ExifTool.
4. Explicitly deferred behavior with a reason.

The initial common-media format set is JPEG, TIFF, PNG, GIF, WebP,
HEIC/HEIF, AVIF, MOV, MP4, AVI, and standalone XMP, plus the major RAW
families already represented. Group names must be canonical ExifTool `-G`
names; aliases belong in an explicit tested mapping, not in denominators.

## Design

### Observation record

Emit one deterministic record per expected observation containing:

- corpus item identifier and extension;
- manufacturer/model when applicable;
- canonical group and tag;
- required/supported/fallback/deferred classification;
- ExifTool value, exif-oxide value, and normalized comparison outcome;
- mismatch category and reviewed-gap identifier when non-matching;
- pinned ExifTool version and snapshot provenance.

Derive the legacy works-everywhere view, per-format view, per-manufacturer
view, required-tag coverage, and unexpected-difference report from the same
records. Do not maintain competing comparison implementations.

### Corpus manifest

Commit a manifest of mandatory and optional inputs with path, format, tier,
provenance/license, expected snapshot, exclusion reason, and ExifTool
version. Full mode fails when a mandatory item is absent. A small licensing-
safe PR corpus may coexist with a provisioned full corpus, but each mode has
an explicit denominator and must say which one it ran.

### Ratchets

- Preserve every currently working observation.
- Keep the works-everywhere tag ratchet for continuity.
- Fail on new file x tag mismatches even when the global tag was already red.
- Fail on stale reviewed gaps at the observation/category level.
- Keep no numeric tolerance or rendering exception: for a given argv,
  output must equal ExifTool's (Matthew's answer 56-11).
- Turn binary and MIME comparison into pinned-oracle ratchets with explicit
  minimum coverage.

## Step 6 design: unfiltered snapshots, fixture manifest, recorded argv

Requirements (read-engine rebuild TPP milestone 1; Matthew's answers 56-10 A
and 56-11 A): zero missing, extra and differing keys against Perl, so the
oracle compares every key either tool prints; snapshots are unfiltered; a
hashed fixture list makes a missing or changed fixture fail; each snapshot
records the exact argv that produced it; the gate can drive any engine
binary.

- Fixture manifest, `config/compat_fixtures.json`: one entry per corpus file
  the oracle exercises, with `path`, `sha256` and `format` (ExifTool's
  FileType). The six t/images files the gate used to skip
  (`EXCLUDED_FILES`: ExtendedXMP.jpg, PhotoMechanic.jpg, ExifTool.jpg,
  CasioQVCI.jpg, InfiRay.jpg, IPTC.jpg) are exercised: exif-oxide reads all
  of them, and their divergences are allowlisted per file like any other. `test-images/` is not in git, so the manifest is how CI and other
  machines learn what the corpus must contain. Discovery is explicit: the
  manifest, not a directory walk, defines the denominator. The existing
  extension list gains `mp4`, `avi` and `xmp`, so MP4, AVI and standalone
  XMP files enter the manifest.
- Snapshot format, one file per manifest entry in `generated/exiftool-json/`:
  `{"argv": ["-j", "-struct", "-G"], "exiftool_version": "13.59",
  "output": <ExifTool's stdout, verbatim>}`. The generator writes ExifTool's
  stdout into `output` byte for byte (no jq round trip), so number text
  survives. No supported-tag filter: every key ExifTool prints is kept.
  The literal argv is `-j -struct -G`; the old `-GPSLatitude#`-style
  selectors and `-FileSize#` are gone (56-11). A consumer-shaped set with
  `#` selectors can be added later as its own directory with its own argv.
- Generator (`tools/generate_exiftool_json.sh`): reads the manifest, checks
  each fixture's SHA-256 against it, runs the vendored ExifTool once per file
  with the recorded argv from the project root (so `SourceFile` is the
  relative path), and writes the wrapper. A manifest refresh mode scans the
  corpus with the extension list and rewrites the manifest.
- Gate (`compat::gate`): loads the manifest; fails when a fixture is
  missing, its SHA-256 differs, a manifest entry has no snapshot, or a
  snapshot has no manifest entry. It runs the engine with each snapshot's
  recorded argv and compares the union of keys both tools print (`File:`
  volatile tags excepted), so extra keys count as divergences. The legacy
  works-everywhere view stays, computed on `config/supported_tags.json`.
- Allowlist: regenerated per (file, tag) with `COMPAT_WRITE_GAPS=1`.
  Observations already allowlisted keep their reasons; new ones from the
  unfiltered comparison get reasons by cause where one is known (decimal
  GPS: "old engine: decimal GPS (56-11)") and otherwise a reason naming the
  kind of difference and that the cause is undiagnosed.
- Commits: the code (manifest, generator, gate) first, then the regenerated
  snapshots and allowlist as a data-only commit.

## Alternatives considered

### Keep only the aggregate

Rejected. It conceals format-local progress and attributes a multi-format
failure to one lexicographically first file.

### Replace the aggregate outright

Rejected. The 23/191 works-everywhere number is conservative and provides
continuity. The matrix should explain it, not erase it.

### Commit the entire current corpus

Not assumed. Licensing and repository size need evidence. A manifest plus a
small mandatory PR subset and provisioned full set can enforce honest modes.

## Landed

- Every oracle subprocess (`run_exiftool`, the MIME, group, binary-extraction
  and structure tests) runs `compat::VENDORED_EXIFTOOL`; a missing or failing
  ExifTool panics. `test_run_exiftool_uses_pinned_exiftool` fails against
  PATH ExifTool 13.64.
- The gate (`exif_oxide::compat::gate`) fails on any snapshot it cannot
  exercise: a missing source file, an unreadable or invalid snapshot, a
  `SourceFile` outside `test-images/` or `third-party/`, an exif-oxide error,
  or an empty snapshot directory.
  `TAGS_FILTER` now compares and asserts the named tags (stale checks limited
  to them), rejects tags outside `config/supported_tags.json`, and fails when
  a filtered tag compares nothing; before, it switched every assertion off,
  so `TAGS_FILTER=Bogus:Tag` passed with 0 tags compared. The stale check is
  skipped while any input is unexercised, so a missing file never produces
  advice to delete a valid entry.
- `config/compat_known_gaps.json` lists (file, tag) observations, not tags, so
  a tag allowlisted for one file fails the gate when it diverges in another
  (`allowlisted_tag_still_fails_in_another_file`). At main `10bbb321`: 17,837
  observations compared, 12,510 match, 5,327 diverge and are allowlisted in
  29 groups; the legacy view (45/190 tags match in every file) is still
  printed. The migration kept each observation under its tag's old reason
  unless that reason contradicts it, and moved 2,080 observations to groups
  marked undiagnosed: 1,552 whose file is not the format the reason names
  (604 under the video/QuickTime reason, 941 under the HEIC reason), and 528
  whose kind of difference the reason does not describe: 525 under reasons
  that say the tag is missing or not extracted while exif-oxide emits it
  with a different value or emits a tag ExifTool does not (335
  `Composite:SubSec*` dates, 62 wrong RAW `EXIF:ImageWidth`/`ImageHeight`),
  and 3 omissions or over-emissions under the value-mismatch group.
  `COMPAT_WRITE_GAPS=1` (which replaced `COMPAT_DUMP_GAPS`) regenerates the
  file; new divergences land in a group with an empty reason and reference
  that the gate rejects until triaged.
- The comparison is exact (Matthew's answer 56-11 retired TRUST-EXIFTOOL
  §5's deviations). The gate now runs the engine binary (`COMPAT_ENGINE`,
  default this crate's `exif-oxide`; `compare-with-exiftool --engine`) with
  the snapshots' argv (`compat::ORACLE_ARGV`) instead of calling the library,
  and `parse_json_exact` keeps each number token's text, so `1.00` vs `1.0`
  differs. Removed: the 0.001 numeric and 0.0001 GPS tolerances
  (`values_match_with_tolerance`), GPS rounding to 1e-10 degrees and 0.1 m,
  the FocalLength/FNumber/ExposureTime/GIF PixelAspectRatio rewrites,
  Make/Model/ImageDescription trimming, LensSerialNumber stringification,
  the drops of ExifToolVersion and FileSize, and the checkout-path
  rewriting (no caller passed an absolute path). `File:FileModifyDate`
  joined `VOLATILE_TAGS` (its value is the checkout time). Kept: sorting
  `Composite:LensID` alternatives, because ExifTool 13.59 orders them
  differently between runs (d3500.jpg: one order in 4 of 6 runs). At main
  `10bbb321` this exposed 195 diverging observations, allowlisted with their
  causes: 99 integer-vs-float renderings (Composite:Aperture 8 vs 8.0), 85
  GPS values differing in low-order digits, 11 number-text differences
  (EXIF:Software 1.0 vs 1.00), and 2 wrong Composite:Aperture values. 750
  more observations (FileSize, ExifToolVersion) are compared and all match.
  Totals: 18,587 compared, 5,522 diverge; legacy view 47/192. The snapshots
  still come from an argv with `-GPSLatitude#`-style selectors; step 6
  regenerates them from the literal `-j -struct -G`.
- Tests that could not fail now fail on missing fixtures, swallowed errors
  and wrong values: fixtures point at files in the corpus (the image-hash
  tests read `../test-images/…`, outside the worktree, and passed by
  skipping); `if exists`, skip-and-return and print-on-error paths panic;
  RAW, Nikon lens and file-type tests compare named tags with vendored
  ExifTool (`common::assert_tags_match_exiftool`); `cli_compatibility_tests`
  assert ExifTool's exact `-ver` and "File not found" output instead of
  always-true disjunctions; the multi-manufacturer ExifIFD tests assert
  group assignment unconditionally; the MIME test's `<1 ms` timing assertion
  and the assertion-free multipass composite and synthetic-ID tests are
  gone; two ignored tests that pass now run. Tests that now assert
  ExifTool's behavior and fail are ignored as RED with the reason: Canon
  CameraSettings (exif-oxide emits none of those tags) and the CLI's exit
  status and no-file output
  (`_todo/20261124-P2-cli-exit-status-and-no-file-output.md`).
- Step 6 landed as designed above. `config/compat_fixtures.json` lists 396
  fixtures (path, SHA-256, FileType): the 381 earlier inputs (now including
  the six formerly excluded t/images files) and 2 MP4, 3 AVI and 10
  standalone XMP files. The snapshots are unfiltered ExifTool output under the literal
  `-j -struct -G`, each recording its argv; the gate runs the engine with
  that argv and compares the union of keys, SourceFile included. At main
  `10bbb321`: 91,686 observations, 24,133 match, 67,553 diverge, all
  allowlisted; legacy view 45/202. Of the 62,031 observations the unfiltered comparison added, 179
  are the old engine's decimal GPS ("old engine: decimal GPS (56-11)", which
  also absorbed the step-4 low-order-digit GPS group), 396 are File:FileSize
  printed in bytes, and the rest are grouped as undiagnosed by kind
  (missing, extra, different) and group0; 45,129 of them are MakerNotes.
  `tools/generate_exiftool_json.sh --manifest` (`make compat-manifest`)
  rescans the corpus.
## Tasks

1. [ ] Write failing tests for missing mandatory corpus items, canonical group
   aliases, a format-local improvement hidden by a global failure, and a new
   observation mismatch under an already-allowlisted tag.
2. [ ] Reconcile `docs/required-tags.json` and
   `config/supported_tags.json`; classify every Tier 1 requirement as native,
   fallback, or deferred.
3. [ ] Add the corpus manifest and include existing MP4/AVI assets plus the
   standalone XMP suite in snapshot discovery. Record every exclusion.
4. [ ] Refactor comparison into one pinned-oracle observation pipeline and
   derive JSON and human reports from it.
5. [ ] Add file x tag, format, manufacturer, required-tag, and legacy
   works-everywhere ratchets.
6. [ ] Pin MIME and binary paths to vendored ExifTool; make their assertions
   meaningful and require minimum exercised counts.
7. [ ] Provision the mandatory corpus in CI or add a licensing-safe committed
   subset. Make the selected mode and denominator visible in CI output.
8. [ ] Regenerate the baseline once, review every classification change, run
   `make verify`, and update only claims supported by the new reports.

## Acceptance gates

- All oracle subprocesses use `third-party/exiftool/exiftool` 13.59.
- Missing mandatory data fails rather than shrinking coverage.
- MP4, AVI, and standalone XMP have exercised observations.
- Every Tier 1 required tag has exactly one native/fallback/deferred class.
- The old 23/191 metric is reproducible from the matrix.
- Reports show per-format and per-manufacturer denominators.
- A new mismatch under an existing red tag fails the gate.
- `make verify` passes with the declared corpus mode.

## Out of scope

- Implementing the missing format parsers themselves.
- Expanding Tier 1 based only on available fixtures.
- Replacing the permanent real-ExifTool fallback.
- Claiming full ExifTool parity from configured-tag percentages.

## Files likely involved

- `tests/exiftool_compatibility_tests.rs`
- `src/compat/`
- `tools/generate_exiftool_json.sh`
- `config/supported_tags.json`
- `config/compat_known_gaps.json`
- `docs/required-tags.json`
- new corpus manifest and generated observation report
- CI workflow and Make targets that select the explicit corpus mode
