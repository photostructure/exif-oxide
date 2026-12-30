# Perl differential tools

Two tools record what vendored ExifTool (13.59, `third-party/exiftool`)
computes, so Rust code that ports ExifTool's Perl can be checked against Perl
value by value:

- `tools/perl-differential/record-trace.pl` runs ExifTool on files and writes
  one JSON record for every table expression and conversion it evaluates.
- `tools/perl-differential/call-harness.pl` calls one ExifTool sub per request
  and returns what it returned and changed, as JSON lines over stdin/stdout.

Both run a staged copy of ExifTool in `.cache/perl-differential/staged/`, built
by `ExifOxide::StageExifTool`: `exiftool` and `lib/` copied, the eval sites listed
in `@PATCHES` patched to call `ExifOxide::PerlTrace`, and
`lib/ExifOxide/PerlTrace.pm` added. `third-party/exiftool` is never written to.
Runs share the copy, about 21 MB. It is named by a digest of its sources, so a new
ExifTool version or patch gets a new copy; old ones can be deleted when no run
uses them.
Every patch keeps its lines on the same line numbers, so file:line citations
and warning text match the vendored copy. The tracer runs no string evals in
the traced process (it deparses code refs in a forked child), so the
`(eval N)` numbers in warnings ExifTool prints match too. Both tools run Perl with
`PERL_HASH_SEED=0 PERL_PERTURB_KEYS=0`, so output is reproducible.

Perl 5 core modules only (`B`, `B::Deparse`, `Digest::SHA`, `JSON::PP`,
`Scalar::Util`, `File::Temp`); nothing from CPAN.

## Recording a trace

```bash
PROJECT_ROOT=$(git rev-parse --show-toplevel)
perl "$PROJECT_ROOT/tools/perl-differential/record-trace.pl" /path/to/trace.jsonl \
  -j -struct -G "$PROJECT_ROOT/third-party/exiftool/t/images/Canon.jpg"
```

Everything after the trace path is passed to `exiftool` unchanged, and
ExifTool's stdout, stderr and exit status pass through unchanged; the patched
copy's output is byte-identical to vendored ExifTool's (`t/identical.t`),
stdout and stderr each on its own. The child process that deparses a code ref
makes Perl flush stdout early, so when both streams go to one file their
interleaving can differ.
Byte strings of 4096 bytes or more (preview images, whole maker-note blocks)
are written once each to `trace.jsonl.blobs/<sha256>` and referenced from the
records; set `EXIF_OXIDE_PERL_TRACE_BLOBS=dir` to share one blob directory
across traces.

Corpus traces are not committed. Regenerate them on demand into `.cache/`,
which git ignores:

```bash
PROJECT_ROOT=$(git rev-parse --show-toplevel)
OUT="$PROJECT_ROOT/.cache/perl-differential"
mkdir -p "$OUT"
find -L "$PROJECT_ROOT/test-images/canon" -type f -iname '*.jpg' -print0 |
  while IFS= read -r -d '' f; do
    EXIF_OXIDE_PERL_TRACE_BLOBS="$OUT/blobs" perl "$PROJECT_ROOT/tools/perl-differential/record-trace.pl" \
      "$OUT/$(basename "$f").jsonl" -j -struct -G "$f" > /dev/null
  done
```

Measured on 2026-11-24: Canon.jpg gives 306 records (189 KB);
all 184 files of `t/images` in one run give 15,848 records (7.7 MB) in 7.6 s
against 1.6 s untraced; `canon/eos_r5.cr3` gives 494 KB plus 5.5 MB of blobs (10 files).

### What is recorded

| `kind`                     | Site (`site`)                                                       | `conv_type`            |
| -------------------------- | ------------------------------------------------------------------- | ---------------------- |
| `PrintConv`, `ValueConv`   | `Image::ExifTool::GetValue`                                         | `string`, `code`, `hash` |
| `OTHER`                    | `GetValue`, a conversion hash's `OTHER` sub on a lookup miss        | `code`                 |
| `Filter`                   | `Image::ExifTool::Filter` (`-api Filter=...`)                       | `string`               |
| `Condition`                | `Image::ExifTool::GetTagInfo`                                       | `string`               |
| `RawConv`                  | `Image::ExifTool::HandleTag` (SubDirectory tags), `FoundTag`        | `string`, `code`       |
| `Start`, `Base`, `OffsetPt`, `Validate`, `IsOffset`, `WrongBase`, `ChangeBase`, `FixOffsets` | `HandleTag`, `ProcessBinaryData`, `Exif::ProcessExif`, `MakerNotes::LocateIFD`, `RIFF::ProcessChunks`, `Jpeg2000::ProcessJpeg2000Box`, `CanonRaw::ProcessCanonRaw`, `ICC_Profile::ProcessICC_Profile`, `QuickTime::ProcessMOV`, `Validate::ValidateRaw` | `string` |
| `Format size`, `Hook`      | `Image::ExifTool::ProcessBinaryData`                                | `string`               |
| `Format`                   | `Image::ExifTool::Canon::ProcessSerialData`                         | `string`               |

Not traced: the write path (`Writer.pl`, `Write*.pl`, `DNG.pm`'s writer, `Shift.pl`),
the `exiftool -if` condition, `Geotag.pm`'s `GeoHPosErr`, `Validate.pm`'s
`%validValue` strings, `PICT.pm`'s internal struct formats, and config files.

Each line is one JSON object with sorted keys:

| Field          | Meaning                                                                                       |
| -------------- | --------------------------------------------------------------------------------------------- |
| `seq`          | Start order within the run. Records are written when they finish, so a nested evaluation's record comes before its parent's. |
| `depth`        | Number of evaluations already running when this one started.                                  |
| `kind`, `site` | Eval kind (the `#### eval` comment, or the conversion type) and the sub containing the site.  |
| `conv_type`    | `string` (expression text in `expr`), `code` (sub in `code`), or `hash` (a lookup).           |
| `expr`         | Exact expression text.                                                                        |
| `code`         | `{"name", "file", "line"}`: sub name (`Pkg::__ANON__` for anonymous subs) and the file and line of its first statement. |
| `tag`          | `{"tag_info": {"table", "id", "name"}}` for the tag being evaluated, when the site has one. When the ID has several conditional entries, `index` is the entry's position in the table's list. |
| `inputs`       | Values, before evaluation, of the variables the site's `#### eval` comment lists (`$val`, `@val`, `%val`, `$valPt`, `$dataPt`, `$format`, `$varSize`, ...), keyed by the Perl spelling. `FoundTag`'s RawConv also records `@val`, the values of a Composite tag's required tags. |
| `inputs_after` | The inputs whose values changed (a Hook setting `$format`, an expression editing `$val`).     |
| `result`       | The value the site used, in the site's context. Void sites (`Filter`, `Hook`, `FixOffsets`) have `"context":"void"` instead. |
| `die`          | `$@` after a string eval that died (raw Perl text).                                          |
| `warnings`     | Every warning raised during the evaluation, raw Perl text. ExifTool reports these through `CleanWarning`, which keeps the text before the first `" at "`. |
| `self_reads`   | `{"path", "value"}` for each `$$self{X}`, `$$self{X}{Y}`, `$self->{X}`, `$$et{X}` and `$self->Options('X')` in the text (or in the deparsed body of a code ref), read before evaluation. `{"absent":true}` marks a missing key. For a member followed by a computed subscript (`$$et{ItemInfo}{$id}`) the path stops at the member, marked `"dynamic":true`, and the whole member is recorded. |
| `self_changes` | Reader members changed by the evaluation: read paths with `before`/`after` (any change inside them), and other top-level members (`member`) whose scalar value, or whose reference, type or element count changed. A change nested inside a member the expression doesn't name (for example made by a sub it calls) is not seen unless it changes that member's element count. |
| `found_tags`   | `{"tag", "value"}` for each `FoundTag` call made during the evaluation (including warnings from `$self->Warn`). |
| `hit`, `bitmask`, `other` | Hash lookups only: whether the hash had the value, whether it has `BITMASK`, and its `OTHER` sub. |
| `abandoned`    | The evaluation never finished: a `die` left it, and an enclosing eval caught it.             |

Members read inside subs an expression calls (for example
`Image::ExifTool::Canon::PrintLensID`) aren't in `self_reads`; test those subs
through the function harness.

### Value encoding

Values keep Perl's distinctions between undef, strings, integers and doubles:

| JSON                                   | Perl value                                                        |
| -------------------------------------- | ----------------------------------------------------------------- |
| `null`                                 | undef                                                             |
| `"text"`                               | string, all bytes below 0x80                                      |
| `{"chars":"..."}`                      | character string with code points of 0x80 or more                 |
| `{"bytes":"hex"}`                      | byte string with bytes of 0x80 or more                            |
| `{"blob":{"length":N,"sha256":"..."}}` | byte string of 4096 bytes or more, stored in the blob directory  |
| `{"iv":"-12"}`                         | integer                                                           |
| `{"nv":"0.1"}`                         | double, shortest of `%.15g`/`%.16g`/`%.17g` that round-trips      |
| `{"str":..., "iv"/"nv":...}`           | a string whose numeric value differs from what the string numifies to |
| `{"scalar_ref":v}`, `{"array":[...]}`, `{"hash":[[k,v],...]}` | references; hash pairs sorted by their encoded text |
| `{"tag_info":{...}}`, `{"table":"Image::ExifTool::..."}` | a tag information hash, a tag table; also a hash key that is a stringified tag information hash (`LIST_TAGS` keys) |
| `{"unknown_ref":"HASH"}`               | a hash key that is some other stringified reference               |
| `{"code":{...}}`, `{"object":"Class"}` | a code ref; a blessed object (contents not recorded)             |
| `{"cycle":true}`                       | a reference to a structure already being encoded                  |

A scalar with a string slot encodes as a string even when Perl has also cached
a number for it. Hash pairs are sorted by their encoded text.

## Function harness

```bash
PROJECT_ROOT=$(git rev-parse --show-toplevel)
echo '{"id":1,"sub":"Image::ExifTool::Exif::PrintExposureTime","args":[0.004]}' |
  perl "$PROJECT_ROOT/tools/perl-differential/call-harness.pl"
```

prints

```json
{"args_after":[],"evals":[],"found_tags":[],"id":1,"reader_changes":[],"result":"1/250","warnings":[]}
```

A test starts the harness once as a subprocess, writes one request per line
and reads one response per line. Requests use the value encoding above; plain
JSON numbers are accepted as integers or doubles. `{"blob":...}` values from a
trace must be expanded to `{"bytes":"hex"}`, and `{"unknown_ref":...}`,
`{"cycle":true}` and anonymous `{"code":...}` values can't be passed.

| Request field | Meaning                                                                                     |
| ------------- | ------------------------------------------------------------------------------------------- |
| `sub`         | Fully qualified sub name. Its package's module is loaded first.                             |
| `args`        | Arguments. `{"object":"Image::ExifTool"}` is the reader; `{"tag_info":{"table","id","name","index"}}` (`index` picks one of several conditional entries) and `{"table":...}` are looked up in the loaded tables; `{"code":"Pkg::name"}` is a named sub. |
| `context`     | `scalar` (default), `list` or `void`.                                                       |
| `options`     | Reader options, applied with `$et->Options(name => value)` in key order.                    |
| `members`     | Reader members set directly after the options (`{"absent":true}` deletes one).              |
| `byte_order`  | `II` or `MM`, set with `SetByteOrder`. Every request starts from the byte order ExifTool had when the harness started. |
| `require`     | More modules to load, such as `Image::ExifTool::Canon` for its tag tables.                  |
| `id`          | Echoed in the response.                                                                     |

Each request gets a new reader (`Image::ExifTool->new`). Module-level Perl
state, such as caches in `my` variables of ExifTool modules, persists between
requests; start a new harness process when a test needs a cold one.

| Response field   | Meaning                                                                            |
| ---------------- | ---------------------------------------------------------------------------------- |
| `result`         | Scalar context: the value. List context: a JSON array of values. Absent for void.  |
| `die`            | The sub died with this message (no `result`).                                      |
| `warnings`       | Warnings raised during the call, with `$^W` set as the `exiftool` script sets it.  |
| `args_after`     | `{"index", "after"}` for arguments the sub changed in place through `@_`.           |
| `reader_changes` | `{"member", "before", "after"}` for each top-level reader member that changed.     |
| `found_tags`     | Every `FoundTag` call, in order.                                                   |
| `evals`          | Trace records for the expressions the call evaluated.                              |
| `error`          | The request was malformed; nothing was called.                                     |

Anything ExifTool prints goes to stderr, never into the response stream. The
staging directory is removed from paths in messages (`at lib/Image/ExifTool.pm
line 9880.`).

## Tests

```bash
PROJECT_ROOT=$(git rev-parse --show-toplevel)
prove "$PROJECT_ROOT/tools/perl-differential/t/"
```

They take about 50 s and need the `test-images/` corpus; a missing corpus file
fails the run. `identical.t` compares patched and vendored ExifTool output on
all of `t/images` (three argvs, one with a Filter that warns) and on 14 corpus files of different formats;
`determinism.t` records twice and compares traces and blobs; `known.t` and
`harness.t` check hand-verified values.

## After an ExifTool upgrade

Staging fails with "Patch site in ... found 0 times" when an upgrade changes a
patched line. Read the new eval site, update its entry in `@PATCHES` in
`tools/perl-differential/lib/ExifOxide/StageExifTool.pm`, and list any new
`#### eval` site with `grep -rn '#### eval' third-party/exiftool/lib`.
