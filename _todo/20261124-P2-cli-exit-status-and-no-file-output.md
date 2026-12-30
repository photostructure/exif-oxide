---
title: CLI exit status and no-file output differ from ExifTool
status: placeholder
priority: p2
---

# TPP: CLI exit status and no-file output differ from ExifTool

Found while making `tests/cli_compatibility_tests.rs` assert ExifTool's
output (oracle-visibility stream). Probed against vendored ExifTool 13.59:

- `exif-oxide /tmp/test_nonexistent.jpg` prints the same stderr as
  `third-party/exiftool/exiftool /tmp/test_nonexistent.jpg`
  (`Error: File not found - /tmp/test_nonexistent.jpg`), but exits 0 where
  ExifTool exits 1.
- With no file (`exif-oxide`, or `exif-oxide -j -struct -G`), ExifTool
  prints `Syntax:  exiftool [OPTIONS] FILE`, a blank line and
  `Consult the exiftool documentation for a full list of options.` on
  stdout and exits 0. (It prints those lines when `perldoc $0` fails, as
  on a machine without perl-doc; where perldoc works it prints its manual.
  exif-oxide has no POD, so the faithful port takes the failure branch.)
  exif-oxide exits 2 with clap's "required arguments"
  error (no arguments) or exits 1 with `Error: No files specified`
  (`src/main.rs`, the `file_paths.is_empty()` branch).

`test_no_args_shows_error` and `test_only_compatibility_flags_shows_error`
assert ExifTool's behavior and are ignored as RED until this is fixed, as
is `test_missing_file_exit_status_matches_exiftool`. Under the read-engine rebuild
(`_todo/20261124-P0-read-engine-rebuild.md`) the CLI is kept, so this fix
applies to it.
