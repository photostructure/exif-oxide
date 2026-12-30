# TPP: XMP properties in unknown namespaces are dropped

## Summary

Placeholder, found 2026-11-24 while reviewing the XMP attribute-form fix. XMP
properties whose namespace URI is not in exif-oxide's generated namespace table
produce no tag. ExifTool emits them under the document's prefix with a
`ucfirst` tag name.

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
- `src/xmp/processor.rs`: `get_namespace_prefix`, `build_flattened_tag_id`,
  `map_property_to_tag_name`
- ExifTool `lib/Image/ExifTool/XMP.pm`: ParseXMPElement's `xmlns` handling
  (`$$et{curNS}`, `$$et{curURI}`, `tmpN` prefixes), FoundXMP's
  `Image::ExifTool::XMP::other` fallback

## Description

`XmpProcessor::get_namespace_prefix` returns `None` for a URI missing from the
generated `NS_URI` table, and `build_flattened_tag_id` then skips the property
unless a known-namespace ancestor comes first. ExifTool keeps the document's
prefix for an unknown URI (renaming it `tmpN` on a prefix conflict), and
FoundXMP stores the property in `Image::ExifTool::XMP::other` under `ucfirst`
of the tag ID.

Reproducer: `<rdf:Description xmlns:photo="https://example.org/photo/1.0/">`
with `<photo:label>Holiday</photo:label>`, or with the attribute
`photo:label="Holiday"`. Vendored `third-party/exiftool/exiftool -j -G` prints
`"XMP:Label": "Holiday"`; exif-oxide prints nothing for either form.

## Solutions

### Option A (preferred)
Translate the `curNS`/`curURI` prefix assignment and the XMP-other fallback for
both elements and attributes. Then check `map_property_to_tag_name`'s
namespace-named entries (`CatalogSets`, `PersonInImage`, ...) against what
ExifTool emits once unknown namespaces reach it.
