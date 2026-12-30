#!/bin/bash
# Generate the ExifTool reference snapshots for the compatibility gate
# (`test_exiftool_compatibility`, `exif_oxide::compat::gate`).
#
# Usage:
#   tools/generate_exiftool_json.sh             # write snapshots missing for manifest entries
#   tools/generate_exiftool_json.sh --force     # rewrite every snapshot
#   tools/generate_exiftool_json.sh --manifest  # rescan the corpus and rewrite the manifest
#
# The fixture manifest, config/compat_fixtures.json, lists every corpus file the
# gate exercises with its SHA-256 and ExifTool FileType. test-images/ is not in
# git, so the manifest is
# how CI and other machines know which files the corpus must contain.
#
# Each snapshot is {"argv": [...], "exiftool_version": "...", "output": ...},
# where "output" is ExifTool's stdout byte for byte, so number text such as
# 1.00 survives, and no key is filtered out. These snapshots are never written
# by our code: they are ExifTool's output.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
SNAPSHOTS_DIR="$PROJECT_ROOT/generated/exiftool-json"
MANIFEST="$PROJECT_ROOT/config/compat_fixtures.json"

# The argv every snapshot records: the literal `exiftool -j -struct -G` that
# docs/TRUST-EXIFTOOL.md names as the output contract. compat::ORACLE_ARGV in
# src/compat/mod.rs must stay equal to it (test_snapshots_record_the_oracle_argv
# checks every snapshot).
ORACLE_ARGV=(-j -struct -G)

# File types the corpus scan picks up, by ExifTool's FileTypeExtension.
SUPPORTED_EXTENSIONS=("3fr" "arw" "avi" "avif" "cr2" "cr3" "dng" "gif" "heic" "heif" "jpeg" "jpg" "jxl" "mov" "mp4" "mrw" "nef" "orf" "pef" "png" "raf" "raw" "rw2" "sr2" "srf" "tif" "tiff" "webp" "x3f" "xmp")

# Use the vendored ExifTool from the git submodule as the single oracle version.
# Never use `command -v exiftool` here: whatever's on $PATH is often another
# release, and generating even one snapshot with it silently poisons the oracle.
EXIFTOOL="$PROJECT_ROOT/third-party/exiftool/exiftool"
if [ ! -x "$EXIFTOOL" ]; then
  echo "Error: vendored ExifTool not found (or not executable) at: $EXIFTOOL"
  echo "The git submodule is not initialized. Run: git submodule update --init --recursive"
  exit 1
fi
VENDORED_VERSION="$("$EXIFTOOL" -ver)"
echo "ExifTool version: $VENDORED_VERSION (vendored: $EXIFTOOL)"

# Paths in the manifest and in each snapshot's SourceFile are relative to the
# project root, so run everything from there.
cd "$PROJECT_ROOT"

sha256_of() {
  sha256sum "$1" | cut -d' ' -f1
}

if [ "${1:-}" = "--manifest" ]; then
  CONDITION=""
  for ext in "${SUPPORTED_EXTENSIONS[@]}"; do
    [ -n "$CONDITION" ] && CONDITION="$CONDITION or "
    CONDITION="$CONDITION\$FileTypeExtension eq \"$ext\""
  done
  LISTING=$(mktemp)
  trap 'rm -f "$LISTING"' EXIT
  "$EXIFTOOL" -r -q -if "$CONDITION" -p '$Directory/$FileName	$FileType' \
    test-images third-party/exiftool/t/images | LC_ALL=C sort >"$LISTING"
  while IFS=$'\t' read -r path format; do
    jq -n -c --arg path "$path" --arg sha "$(sha256_of "$path")" --arg format "$format" \
      '{path: $path, sha256: $sha, format: $format}'
  done <"$LISTING" | jq -s '.' >"$MANIFEST"
  echo "Wrote $MANIFEST ($(jq length "$MANIFEST") fixtures)"
  exit 0
fi

# Read the manifest (a malformed one stops the script here) and check every
# fixture's SHA-256 before touching any snapshot.
ENTRIES=$(jq -r '.[] | [.path, .sha256] | @tsv' "$MANIFEST")
while IFS=$'\t' read -r path sha; do
  actual=$(sha256_of "$path")
  if [ "$actual" != "$sha" ]; then
    echo "Error: $path has SHA-256 $actual, the manifest says $sha"
    echo "Run: tools/generate_exiftool_json.sh --manifest (after checking why it changed)"
    exit 1
  fi
done <<<"$ENTRIES"

FORCE_REGENERATE=false
if [ "${1:-}" = "--force" ]; then
  FORCE_REGENERATE=true
  # Drop every snapshot, including any whose file left the manifest.
  rm -f "$SNAPSHOTS_DIR"/*.json
fi

# The committed .exiftool-version marker records which ExifTool generated the
# snapshots. Only a full --force run rewrites it; an incremental run must not
# mix oracle versions.
MARKER_FILE="$SNAPSHOTS_DIR/.exiftool-version"
mkdir -p "$SNAPSHOTS_DIR"
if [ "$FORCE_REGENERATE" = false ]; then
  MARKER_VERSION="$(cat "$MARKER_FILE" 2>/dev/null || true)"
  if [ "$MARKER_VERSION" != "$VENDORED_VERSION" ]; then
    echo "Error: snapshot/ExifTool version skew detected."
    echo "  snapshots were generated with: ${MARKER_VERSION:-<no marker file>}"
    echo "  vendored submodule ExifTool is: $VENDORED_VERSION"
    echo "Incremental generation would mix oracle versions. Run: make compat-gen-force"
    exit 1
  fi
fi

ARGV_JSON=$(printf '%s\n' "${ORACLE_ARGV[@]}" | jq -R . | jq -s -c .)
STDOUT_FILE=$(mktemp)
trap 'rm -f "$STDOUT_FILE"' EXIT
WRITTEN=0
while IFS=$'\t' read -r path _sha; do
  # Same snapshot name as before: the path with each run of
  # non-alphanumerics replaced by one underscore.
  snapshot="$SNAPSHOTS_DIR/$(echo "$path" | sed 's/[^a-zA-Z0-9]\+/_/g').json"
  if [ "$FORCE_REGENERATE" = false ] && [ -f "$snapshot" ]; then
    continue
  fi
  "$EXIFTOOL" "${ORACLE_ARGV[@]}" "$path" >"$STDOUT_FILE"
  {
    printf '{"argv":%s,"exiftool_version":"%s","output":' "$ARGV_JSON" "$VENDORED_VERSION"
    cat "$STDOUT_FILE"
    printf '}\n'
  } >"$snapshot"
  WRITTEN=$((WRITTEN + 1))
done <<<"$ENTRIES"

if [ "$FORCE_REGENERATE" = true ]; then
  echo "$VENDORED_VERSION" >"$MARKER_FILE"
fi
echo "Wrote $WRITTEN snapshot(s) in $SNAPSHOTS_DIR for $(jq length "$MANIFEST") manifest entries"
