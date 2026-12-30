# TPP: XMP duplicate property occurrences overwrite each other

## Summary

Placeholder, found 2026-11-24 while reviewing the XMP attribute-form fix. When
a property occurs twice in one XMP packet, exif-oxide keeps the last value
written, and a list or lang-alt that follows a simple value with the same name
is dropped. ExifTool keeps every occurrence and picks the winner by priority.

## Current phase
- [ ] Research & Planning
- [ ] Write breaking tests
- [ ] Design alternatives
- [ ] Task breakdown
- [ ] Implementation
- [ ] Review & Refinement
- [ ] Final Integration

## Required reading
- [TRUST-EXIFTOOL.md](../docs/TRUST-EXIFTOOL.md)
- [TDD.md](../docs/TDD.md)
- `src/xmp/processor.rs`: `store_property`, `flatten_xmp_structure`
- ExifTool `lib/Image/ExifTool.pm` FoundTag (priority resolution, 0-priority
  promotion); `lib/Image/ExifTool/XMP.pm` FoundXMP

## Description

`XmpProcessor::store_property` keeps one value per (namespace, tag name) in a
`HashMap`. A second simple value overwrites the first, and a later Bag/Seq/Alt
is discarded because `as_array_mut()` / `as_object_mut()` return `None` on the
stored string. `flatten_xmp_structure`'s priority logic only sees what survives
that map, so it never compares two occurrences of the same property.

Reproducers (vendored `third-party/exiftool/exiftool -j -G` vs exif-oxide):

- Two `rdf:Description` blocks, `<tiff:Make>First</tiff:Make>` then
  `<tiff:Make>Second</tiff:Make>`: ExifTool `XMP:Make` "First" (the tiff
  table's PRIORITY is 0, so the first occurrence keeps the name); exif-oxide
  "Second". With the second written as the attribute `tiff:Make="Second"`,
  exif-oxide printed the correct "First" before the attribute-form fix, only
  because attributes were ignored then.
- `<dc:creator>Old</dc:creator>` (or `dc:creator="Old"`) followed by a
  `dc:creator` Seq of Jane, John: ExifTool `["Jane","John"]`; exif-oxide "Old".

No file in `test-images/` or `third-party/exiftool/t/images/XMP*.xmp` triggers
either case.

## Solutions

### Option A (preferred)
Record each FoundXMP occurrence separately in document order and run the
existing priority resolution in `flatten_xmp_structure` over all of them,
instead of merging into the per-namespace map first.
