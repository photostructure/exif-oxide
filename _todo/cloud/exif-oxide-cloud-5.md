# exif-oxide: read MNG and JNG files, then six small image formats

Branch: `cloud/mng-small-images`.

## Task

Port these in order, with a commit for each part:

1. MNG and JNG. ProcessPNG in `PNG.pm` reads both: they have another signature, header
   and end chunk, and `MNG.pm` holds the tables for MNG's chunks. `engine/src/png.rs`
   reads only PNG today. MNG is a video type that photo libraries accept, so this part
   matters most. ExifTool has no MNG or JNG test image, so every file is synthetic. Build
   each chunk of `MNG.pm`'s tables in the tests, and JNG files with JPEG data chunks.
   PNG files must read as before.
2. Portable images: `PPM.pm` (`PPM.ppm`, with PGM and PBM) and `Other.pm`'s PFM reader
   (`PFM.pfm`). The check for PFM is in `engine/src/other.rs`, which stops at "Portable
   FloatMap image". The two share an extension with other file types, so read how
   ExtractInfo picks between them.
3. `Radiance.pm` (`Radiance.hdr`). It adds tags to its table while reading: see the rule
   on `AddTagToTable` below.
4. `ICO.pm` (`ICO.ico`, with CUR files) and `PCX.pm` (`PCX.pcx`).
5. `OpenEXR.pm` (`OpenEXR.exr`), only if parts 1 to 4 are finished. It also adds tags to
   its table, and uses `GPS.pm`. What only `-ee` reads stays `Unsupported`.

These readers are 140 to 400 lines each, much of it documentation. Watch text headers:
line endings, comments, a missing last newline, a very long line, numbers with signs or
decimals, and text that isn't UTF-8. The header is read with a line separator that Perl
code sets (`$/`), so match where each read stops.

A file that one reader refuses goes on to ExifTool's next type, and the engine follows
that order. When a type becomes readable, look at `rejected_file_tests.rs` for files whose
answer changes, and compare text files that start like a PPM or HDR file.

Your new files: `mng_tests.rs`, `ppm.rs`, `radiance.rs`, `ico.rs`, `pcx.rs`, `openexr.rs`
and their tests, and files of the same names in `ported/` if conversions need them. Yours
to edit: `png.rs` and `other.rs`. The six compressed or rare PNG chunks that stop today
stay as they are.

Done means: `PPM.ppm`, `PFM.pfm`, `Radiance.hdr`, `ICO.ico` and `PCX.pcx` are native and
byte-identical under both commands, synthetic MNG and JNG files too, or your report says
exactly what stops one; and the five checks under "Before you finish" pass.

## Background

exif-oxide is a Rust reader for photo and video metadata. Its new read engine is the
crate in `engine/`: a port of ExifTool 13.59's reading code, one Rust function per Perl
sub, with tag tables extracted from the Perl modules. The old engine (`src/`,
`src/generated/`, `codegen/`) is frozen: don't edit it, port from it or import from it.

An answer from the new engine is byte-identical to ExifTool's for the same command, or
the engine says it can't answer. In the second case it returns `Unsupported`, and the
CLI prints exactly `{unsupported}` on stdout, `Error: Unsupported: <cause>` on stderr,
and exits with status 3. Another program then runs real ExifTool. So stopping is always
safe and a wrong value never is.

ExifTool's Perl source is in the submodule `third-party/exiftool`, and its test images
are in `third-party/exiftool/t/images`. They are the only sample files you have.

## Set up

1. Start from the branch `cloud/read-engine-base`, not `main`, which has no engine.
   Fetch it from `origin` and create your branch, `cloud/mng-small-images`, at its commit. If this
   environment already put you on a branch of its own naming, keep that name, make sure
   it starts at the same commit before you change anything, and report the name.
2. The submodule's address is an SSH one. Fetch it over HTTPS without editing
   `.gitmodules`:

   ```bash
   git -c url."https://github.com/".insteadOf="git@github.com:" submodule update --init
   ```

   Its commit must be `dd7919c91535c2b5eefd43a0486b4b79c35ed285`. Never edit it.
3. You need stable Rust, a C compiler, and Perl 5.36 or later with only its core
   modules. Then set:

   ```bash
   export CARGO_BUILD_JOBS=4 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
   ```

4. Before changing anything, run these and keep the output as your baseline:

   ```bash
   cargo test -p exif-oxide-engine --no-fail-fast
   cargo build --bin exif-oxide --features test-helpers
   perl engine/extract/validate_tables.pl
   ```

   This base branch hasn't been built on its own; its engine code is the same as on a
   branch whose tests pass. Tests that open `test-images/...` fail here, because those
   photos aren't published. They are in `icc_profile_tests.rs`, `makernotes_tests.rs`,
   `replay.rs` and `segment_ports_tests.rs`. If any other test fails, find out why before
   you go on (Perl's version is the first suspect), and list it in your report.

If the submodule, the crates or the toolchain can't be fetched, stop and report that.
A build of the CLI needs several GB of memory (the limit elsewhere is 10 GB), so run one
cargo command at a time.

## Read first

- `docs/TRUST-EXIFTOOL.md`, `docs/TDD.md`, `docs/SIMPLE-DESIGN.md` and
  `docs/guides/PERL-DIFFERENTIAL.md`.
- `CLAUDE.md`, except where this brief differs: don't run `make verify`, `make codegen`
  or `make preflight`, and don't build the whole workspace. They need files you don't
  have.
- `engine/src/lib.rs`, then a recent port with its tests, such as `asf.rs` with
  `asf_tests.rs`, or `gif.rs` with `gif_tests.rs`.
- Comments name `_todo/20261124-P0-read-engine-rebuild.md`. That plan isn't published.
  This brief holds the parts of it you need.

## Rules for the code

- Port, don't invent. Each Rust function names its Perl file and sub, stays in the
  source's order and keeps its odd branches. Add no options, guards or fallbacks. What
  you don't port returns `Unsupported` with a cause that names it.
- Never special-case a file, and never print a guessed value.
- Tables come only from `engine/extract/`: add the module to `Slice.pm` (`@MODULES` and
  `@PACKAGES`, with a comment line), run `perl engine/extract/extract_tables.pl`, add
  the new file to `engine/src/tables/mod.rs`, update the counts in
  `engine/tests/tables.rs`, and run `validate_tables.pl`. Never type table data by hand
  and never edit `engine/data/tables` yourself.
- An expression in a table runs on the evaluator in `engine/src/expr`. One it can't run
  is a hand port in `engine/src/ported/<module>.rs`. Test those against Perl as
  `engine/tests/expr_*.rs` do.
- Load a module wherever the Perl has `require` (`require_module`), and nowhere else.
  Otherwise the Composite tags of later files in a session come out in another order.
- Where Perl warns on stderr or dies, return `Unsupported`: its text has line numbers.
  A `Warning` tag made with `$et->Warn` is ordinary output and must match.
- A size, count or offset in a file can be zero, odd, past the end or near 2**32. The
  result equals Perl's or is `Unsupported`. A declared size never sets an allocation,
  and arithmetic never wraps (a release build wraps without an error).
- Where the output depends on Perl's hash order, or on options such as `-v`, `-U`,
  `-ee` or `-htmlDump`, return `Unsupported`.
- If ported code calls `AddTagToTable` or changes a tag's information while reading, a
  later file in the same session can see the change. Read `needs_known_tables`,
  `start_file` and `file_is_read` in `engine/src/reader.rs`: after a file that the
  engine didn't answer, a result that depends on such a change must be `Unsupported`.
- Don't add a crate. If you need one, leave that part `Unsupported` and report it.
- Unpacking compressed data (deflate, Brotli) waits for the owner's decision: leave it
  `Unsupported`.

## Tests

Write the test first, see it fail, then port. Expected values come from vendored
ExifTool (`perl third-party/exiftool/exiftool`), never from another copy. Build small
synthetic files in the test for branches that no public image reaches: truncated data,
wrong sizes, both byte orders, empty and repeated entries. Use invented names and
values only. The helpers in `request_tests.rs` and `quicktime_tests.rs`
(`check_commands`, `literal`, `photostructure`) run ExifTool and the engine side by side.

Two commands must match, each file alone and in one session, in both orders:

- `-j -struct -G -all FILE`
- `photostructure_argv` in `tools/milestone1/requests.json`

## Comparing files

Save this script outside the repository as `/tmp/exact.pl` and use it after each part. It
compares the engine with ExifTool, file by file and in one long session, and only counts
the files that the engine leaves:

```perl
#!/usr/bin/env perl
# Compare every natively answered file with vendored ExifTool, byte for byte.
# usage: exact.pl WORKTREE BINARY LIST OUT all|ps
# Three stay_open sessions. `probe` is replaced after each unanswered file, so it
# says what the engine answers without an earlier unanswered command. `new` and
# `old` (ExifTool) both get every file, as in one long session; a file that only
# `probe` answers was left to ExifTool by the session rule. Every native answer
# of `new` is compared with `old`, and one of `probe` that `new` leaves is
# compared with ExifTool again, both in new processes.
use strict;
use warnings;
my ($wt, $bin, $list, $out, $argv) = @ARGV;
require lib;
lib->import("$wt/tools/milestone1/lib");
require Milestone1::StayOpen;
require JSON::PP;
my @et = ('perl', "$wt/third-party/exiftool/exiftool");
my $open_probe = sub { Milestone1::StayOpen->new([$bin], "$out.probe.stderr") };
my $probe = $open_probe->();
my $new = Milestone1::StayOpen->new([$bin], "$out.new.stderr");
my $old = Milestone1::StayOpen->new([@et], "$out.old.stderr");
my @template = (qw(-j -struct -G -all), '{file}');
if ($argv eq 'ps') {
    open my $r, '<', "$wt/tools/milestone1/requests.json" or die "requests.json: $!";
    local $/;
    @template = @{ JSON::PP::decode_json(<$r>)->{photostructure_argv} };
}
my $unsupported = sub { $_[0]{stdout} =~ /^\{unsupported\}/ };
my $fresh = sub {
    open my $p, '-|', @_ or die;
    local $/;
    my $text = <$p>;
    close $p;
    defined $text ? $text : '';
};
my $sorted = sub { join "\n", sort map { s/,$//r } split /\n/, shift };
my ($files, $alone, $stopped, $guarded, $same, $order, $diff, %ext, %cause) = (0) x 7;
open my $stops, '>', "$out.stops" or die;
open my $f, '<', $list or die "$list: $!";
while (my $path = <$f>) {
    chomp $path;
    ++$files;
    my @args = map { $_ eq '{file}' ? $path : $_ } @template;
    # read it first, so the access time is the same for every reader
    open my $in, '<:raw', $path or die "$path: $!";
    1 while read($in, my $buff, 1 << 20);
    close $in;
    my $p = $probe->Run([ @args ]);
    my $n = $new->Run([ @args ]);
    my $o = $old->Run([ @args ]);
    if ($unsupported->($p)) {
        ++$stopped;
        my ($why) = $$p{stderr} =~ /Unsupported: (.*)/;
        $why = 'no cause printed' unless defined $why;
        ++$cause{$why};
        print $stops "$why\t$path\n";
        $probe->Close;
        $probe = $open_probe->();
        # the rule must never make a file native
        print "BAD native only after others: $path\n" and ++$diff unless $unsupported->($n);
        next;
    }
    ++$alone;
    my ($e) = $path =~ /\.(\w+)$/;
    ++$ext{defined $e ? lc $e : 'none'};
    if ($unsupported->($n)) {
        ++$guarded;
        my ($why) = $$n{stderr} =~ /Unsupported: (.*)/;
        print $stops "RULE ", (defined $why ? $why : ''), "\t$path\n";
        next if $fresh->($bin, @args) eq $fresh->(@et, @args);
        ++$diff;
        print "DIFF alone: $path\n";
        next;
    }
    if ($$n{stdout} eq $$o{stdout} and $$n{stderr} eq $$o{stderr}) {
        ++$same;
        next;
    }
    if ($sorted->($$n{stdout}) eq $sorted->($$o{stdout}) and $$n{stderr} eq $$o{stderr}
        and $fresh->($bin, @args) eq $fresh->(@et, @args)) {
        ++$order;
        print $stops "ORDER\t$path\n";
        next;
    }
    ++$diff;
    print "DIFF in the session: $path\n";
    my %n = map { $_ => 1 } map { s/,$//r } split /\n/, $$n{stdout};
    my %o = map { $_ => 1 } map { s/,$//r } split /\n/, $$o{stdout};
    print "  new only: $_\n" foreach grep { !$o{$_} } sort keys %n;
    print "  ExifTool only: $_\n" foreach grep { !$n{$_} } sort keys %o;
    print "  stderr new: $$n{stderr}  stderr ExifTool: $$o{stderr}" if $$n{stderr} ne $$o{stderr};
}
$_->Close foreach $probe, $new, $old;
print "causes:\n";
printf "  %5d %s\n", $cause{$_}, $_ foreach sort { $cause{$b} <=> $cause{$a} || $a cmp $b } keys %cause;
print "native by extension: ", join(' ', map { "$_=$ext{$_}" } sort keys %ext), "\n";
print "$files files, $alone native alone, $stopped unsupported; in one session ",
    "$guarded left to ExifTool by the rule, $same byte-identical, $order in another order, $diff different\n";
```

Run it on all public images, under both commands:

```bash
find "$PWD/third-party/exiftool/t/images" -type f | sort > /tmp/public.list
printf '#!/bin/sh\nEXIF_OXIDE_TEST_NEW_ENGINE=1 exec "%s" "$@"\n' "$PWD/target/debug/exif-oxide" > /tmp/engine.sh
chmod +x /tmp/engine.sh
perl /tmp/exact.pl "$PWD" /tmp/engine.sh /tmp/public.list /tmp/all all
perl /tmp/exact.pl "$PWD" /tmp/engine.sh /tmp/public.list /tmp/ps ps
```

The wrapper is needed because the compare starts its programs with an almost empty
environment, and without that variable the old engine answers. The last line must end
with `0 different`. The causes above it, and `/tmp/all.stops`, show what the engine still
leaves to ExifTool. Run it on the base first, so you can say what changed.

## Before you finish

Run all of these on the final commit, and paste each result into your report:

```bash
cargo fmt -p exif-oxide-engine -- --check
cargo clippy -p exif-oxide-engine --all-targets -- -D warnings
cargo test -p exif-oxide-engine --no-fail-fast
cargo test --features test-helpers,integration-tests --test engine_replay
perl engine/extract/validate_tables.pl
```

No test may fail that passed in your baseline. Then read your whole diff once more as a
reviewer who distrusts it, sub by sub against the Perl. Two independent reviews follow
after you hand over, outside this session, and nothing lands without them.

## Git

- Work only on your own new branch. Leave `main`, `cloud/read-engine-base`, every tag
  and every other branch alone, and never rewrite published history. Don't open a pull
  request, an issue or a comment.
- Handing over: after each part, push your own new branch to `origin` with a plain
  `git push`. Never force a push, and push no other branch.
- Commit each part on its own. If you stop midway, commit the unfinished work with
  "unfinished" in the subject.
- Commit messages follow Conventional Commits with the main file as the scope
  (`feat(photoshop.rs): read PSD files`), and a body of one to three sentences that
  says why. No attribution lines: no `Co-Authored-By`, no "Generated with", no session
  links.
- The repository is public. Put nothing in it that isn't code, invented test data or
  ExifTool's own: no downloaded photos, names, places or credentials.
- Don't edit `README.md`, `CHANGELOG.md`, `docs/`, `.github/` or existing files in
  `_todo/`.

Other sessions work on this engine at the same time. All of them add lines to
`exiftool.rs`, `lib.rs`, `tables/mod.rs`, `Slice.pm` and the counts in
`engine/tests/tables.rs`; keep your edits there small and in source order. Leave alone
JSON, EXV, EXIF and MIE files (`json.rs`, `jsonpm.rs`, `import.rs`, `plist.rs`), and
what the other cloud sessions cover: JPEG segments and trailers, Photoshop files, Phase
One and Kyocera raw files, MNG and small image formats, and the damaged-file compare.
Only your own task, above, is yours.

## Final report

In at most 40 lines: the branch and its commits, and which part each belongs to; which
public images are native now, under both commands; each check's result; every public
image or branch that stays `Unsupported`, and why; choices you made and what you
rejected; anything in this brief that turned out wrong.
