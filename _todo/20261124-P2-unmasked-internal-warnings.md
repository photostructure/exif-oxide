---
title: Internal parse diagnostics surface as ExifTool:Warning where ExifTool warns nothing
status: placeholder
priority: p2
---

# TPP: Internal parse diagnostics surface as ExifTool:Warning

## Summary

Removing the spurious "Processor EXIF::BinaryData failed" warning
(`_done/20260831-P2-spurious-binarydata-warning.md`) uncovered the warnings it
had been hiding: exif-oxide emits only the first warning as `ExifTool:Warning`,
and that one used to come first on every TIFF-based file. On the 522-file
corpus (`test-images/` plus `third-party/exiftool/t/images/`, compared with
vendored ExifTool 13.59 `-j -struct -G`), the first warning still differs
from ExifTool's on these files; on 103 of them ExifTool emits no warning at
all:

| Count | Our warning | Likely cause |
|---|---|---|
| 70 | `Short directory size for MakerNotes (missing N bytes)` | Apple, Google, Panasonic and other makernotes with a header are parsed as a bare IFD (audit item 2 in `_todo/20261124-P0-correctness-audit.md`) |
| 16 | `Error parsing MakerNotes entry N: Parse error: Invalid TIFF format type: N` | same as above |
| 32 | `Unimplemented format SLong/Float/Double for tag N (...)` | the `parse_ifd` entry reader handles only Ascii, Byte, Short, Long, Rational, SRational, Undefined and Ifd; ExifTool reads the signed, float and double formats silently (Sony_0x2004, DNG ProfileHueSatMapData, NoiseProfile, ModelTransform) |
| 2 | `Failed to parse EXIF: Parse error: Invalid TIFF byte order marker` | not traced |
| 1 | `Failed to parse Canon CRW RAW: ... failed validation` | not traced |

Each needs its own breaking test against vendored ExifTool, then a fix in the
owning stream (MakerNotes dispatch for the first two rows).
