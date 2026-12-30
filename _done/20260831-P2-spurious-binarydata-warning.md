# TPP: Spurious "Processor EXIF::BinaryData failed" warning on healthy files

## Summary

Healthy files emitted `ExifTool:Warning: "Processor EXIF::BinaryData
failed: Parse error: Forcing fallback to existing processing"`. Vendored
ExifTool 13.59 emits no warning on those files, and on files where it does
warn (e.g. `t/images/ExifTool.jpg`, "IPTCDigest is not current") ours
replaced its warning, because only the first warning is emitted. The
always-emit behavior (decision 4 in `_todo/20260830-P1-stay-open-m1a.md`)
is correct; the spurious warning was the defect.

## Current phase

- [x] Research & Planning
- [x] Write breaking tests
- [x] Implementation
- [x] Review & Refinement
- [x] Final Integration

## Cause

`select_processor_with_conditions` (`src/exif/processors.rs`) returned
`"Exif"` only for ExifIFD and InteropIFD. IFD0, IFD1, GPS and MakerNotes fell
through to the processor registry, whose `find_best_processor` picked
`EXIF::BinaryData` (`StandardBinaryDataProcessor`), and its `process_data`
always returns `Err("Forcing fallback to existing processing")`.
`dispatch_processor_with_params` pushed that error as a warning, then ran
`fallback_to_existing_processing`, which parsed the directory correctly. No
manufacturer processor was ever selected for these directories in the corpus.

ExifTool processes Exif::Main (IFD0, IFD1, ExifIFD, InteropIFD) and GPS::Main
with ProcessExif, since neither table defines PROCESS_PROC
(`lib/Image/ExifTool.pm` ProcessDirectory:
`$$tagTablePtr{PROCESS_PROC} || \&Image::ExifTool::Exif::ProcessExif`).

## Fix

- IFD0, IFD1 and GPS now select the `"Exif"` processor, which calls
  `process_exif_ifd` directly.
- MakerNotes that reach `dispatch_processor_with_params` go straight to the
  Make-based routing in `fallback_to_existing_processing` instead of failing
  through the registry first.
- The registry itself is untouched; removing it is a separate design decision
  (audit item 3 and stream A in `_todo/20261124-P0-correctness-audit.md`).

Test: `no_spurious_processor_warning_across_formats` in
`tests/exif_walk_vendored_tests.rs` compares `ExifTool:Warning` with vendored
ExifTool on JPEG, CR2, NEF, ORF, RW2, DNG and TIFF files.

## Outcome

Corpus: 522 files from `test-images/` and `third-party/exiftool/t/images/`,
`-j -struct -G`, compared with vendored ExifTool 13.59.

| | Before | After |
|---|---|---|
| Files with the Processor warning | 322 | 0 |
| Files where we warn and ExifTool does not | 305 | 107 |
| Files whose `ExifTool:Warning` equals ExifTool's (incl. both absent) | 184 | 382 |

No other key changed on any corpus file. The 107 remaining files, and others
where ExifTool warns differently, show warnings the Processor warning had been
hiding; they are recorded in
`_todo/20261124-P2-unmasked-internal-warnings.md`.
