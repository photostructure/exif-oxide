#!/usr/bin/env bash
# Record the expression goldens of the milestone-1 Canon slice: one trace per
# file of engine/tests/expr/canon-slice.txt, from vendored ExifTool under
# `-j -struct -G -all`, into .cache/perl-differential/canon-all/ (git ignores
# .cache). See docs/guides/PERL-DIFFERENTIAL.md for the trace format.
#
# Each line of canon-slice.txt is a SHA-256 and a path relative to the project
# root, or to $TEST_IMAGES2 for paths starting with @test-images2/ (default
# ~/src/test-images, the second corpus). A missing file or a different hash
# stops the run. The last step copies the slice list to `complete`, which the
# tests require to equal the current list, so an interrupted run or an old
# slice is never mistaken for a full set.
#
# With EXIFTOOL_DIR set to an unpacked ExifTool release, records that release
# instead, into .cache/perl-differential/canon-all-$EXIFTOOL_VERSION; the
# expression experiment uses 13.60:
#   git -C ~/src/exiftool archive 13.60 | tar -x -C /some/empty/dir
#   EXIFTOOL_DIR=/some/empty/dir EXIFTOOL_VERSION=13.60 record-goldens.sh
set -euo pipefail
PROJECT_ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
SLICE="$PROJECT_ROOT/engine/tests/expr/canon-slice.txt"
if [ -n "${EXIFTOOL_DIR:-}" ]; then
  OUT="$PROJECT_ROOT/.cache/perl-differential/canon-all-${EXIFTOOL_VERSION:?set EXIFTOOL_VERSION too}"
  RECORDER="$PROJECT_ROOT/engine/tests/expr/record-trace-release.pl"
else
  OUT="$PROJECT_ROOT/.cache/perl-differential/canon-all"
  RECORDER="$PROJECT_ROOT/tools/perl-differential/record-trace.pl"
fi
mkdir -p "$OUT"
rm -f "$OUT/complete" "$OUT"/*.jsonl "$OUT"/*.json "$OUT"/*.stderr
n=0
while read -r hash rel; do
  n=$((n + 1))
  case "$rel" in
    @test-images2/*) f="${TEST_IMAGES2:-$HOME/src/test-images}/${rel#@test-images2/}" ;;
    *) f="$PROJECT_ROOT/$rel" ;;
  esac
  [ -f "$f" ] || { echo "missing corpus file $f" >&2; exit 1; }
  actual=$(sha256sum "$f" | cut -d' ' -f1)
  [ "$actual" = "$hash" ] || { echo "$f has SHA-256 $actual, expected $hash" >&2; exit 1; }
  num=$(printf '%03d' "$n")
  b=$(basename "$f")
  EXIF_OXIDE_PERL_TRACE_BLOBS="$OUT/blobs" perl "$RECORDER" \
    "$OUT/$num-$b.jsonl" -j -struct -G -all "$f" < /dev/null > "$OUT/$num-$b.json" 2> "$OUT/$num-$b.stderr"
done < "$SLICE"
cp "$SLICE" "$OUT/complete"
echo "traces in $OUT: $(ls "$OUT"/*.jsonl | wc -l)"
