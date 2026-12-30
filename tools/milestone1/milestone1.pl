#!/usr/bin/env perl
#------------------------------------------------------------------------------
# File:         milestone1.pl
#
# Description:  Acceptance runner for milestone 1 of the read-engine rebuild
#               (_todo/20261124-P0-read-engine-rebuild.md): items 1, 2 and 5,
#               and the stay_open speed numbers it reports
#
# Usage:        milestone1.pl freeze PATHS.txt
#                   write fixtures.json and holdout.json from a list of
#                   manifest paths (repo-relative, or ~/src/test-images/...)
#               milestone1.pl expected
#                   run vendored ExifTool on every request and cache its
#                   output and Composite sources in .cache/expected.json
#               milestone1.pl compare BINARY [OUTDIR]
#                   run BINARY over every request in one stay_open process,
#                   forward then reverse, replay each order's Unsupported
#                   answers on vendored ExifTool, and write
#                   OUTDIR/report.json and OUTDIR/summary.txt (default
#                   OUTDIR: .cache/compare-NAME)
#               milestone1.pl speed BINARY [OUTDIR]
#                   median per-file stay_open time of BINARY and of vendored
#                   Perl ExifTool on the breadth requests BINARY answers
#                   natively (OUTDIR/speed.json)
#
# Notes:        compare exits 0 when items 1, 2 and 5 pass, 1 when any fails.
#               Any missing or changed fixture, or a stale cache, is an error.
#
#               Items 1, 2 and 5 judge BINARY's own responses. Item 5 also
#               reports the answers a caller publishes, with ExifTool's answer
#               in place of each Unsupported one.
#
#               BINARY runs with only the environment in CHILD_ENV
#               (lib/Milestone1/StayOpen.pm), so exporting
#               EXIF_OXIDE_TEST_NEW_ENGINE before running this script doesn't
#               select the new engine. Build with `--features test-helpers`
#               and pass a wrapper as BINARY (the report's binary_sha256 is
#               then the wrapper's):
#                   #!/bin/sh
#                   EXIF_OXIDE_TEST_NEW_ENGINE=1 exec /path/to/exif-oxide "$@"
#------------------------------------------------------------------------------

use strict;
use warnings;

use Cwd qw(abs_path);
use Digest::SHA ();
use File::Basename qw(basename);
use File::Path qw(make_path);
use FindBin;
use JSON::PP ();
use lib "$FindBin::RealBin/lib";

use Milestone1 qw(ParseResponse IsUnsupported UnsupportedCause CompositeEligibility
    BreadthDiff SelectorDiff Item1 Item2 Item5 Summary);
use Milestone1::Expected qw($VENDORED $CACHE $FIXTURES $HOLDOUT $REQUESTS
    ResolvePath ReadFile WriteFile ReadJson Sha256File LoadFixtures BuildRequests
    GenerateExpected LoadExpected);
use Milestone1::Router qw(AnswerBothOrders);
use Milestone1::StayOpen;

# held-out share of the fixture files (whole camera models)
use constant HOLDOUT_PERCENT => 20;

# Byte strings round-trip through latin1 JSON unchanged
my $json = JSON::PP->new->latin1->canonical->pretty;

my %commands = (
    freeze   => \&Freeze,
    expected => sub { GenerateExpected(); return 0 },
    compare  => \&Compare,
    speed    => \&Speed,
);
my $command = shift @ARGV // '';
my $handler = $commands{$command}
    or die "Usage: $0 freeze PATHS.txt | expected | compare BINARY [OUTDIR] | speed BINARY [OUTDIR]\n";
exit $handler->(@ARGV);

#------------------------------------------------------------------------------
# freeze: write fixtures.json and holdout.json

sub Freeze
{
    my $listPath = shift or die "Usage: $0 freeze PATHS.txt\n";
    my @paths = grep { length } split /\n/, ReadFile($listPath);
    my %seen;
    $seen{$_}++ and die "$listPath lists $_ twice\n" foreach @paths;
    @paths = sort @paths;
    make_path($CACHE);
    my $perl = Milestone1::StayOpen->new([ $^X, "$VENDORED/exiftool" ], "$CACHE/freeze.stderr");
    my (@fixtures, %model);
    foreach my $path (@paths) {
        my $file = ResolvePath($path);
        die "$path: missing ($file)\n" unless -f $file;
        my $out = $perl->Run([ '-j', '-FileType', '-Model', $file ]);
        my $info = JSON::PP->new->latin1->decode($$out{stdout})->[0];
        die "$path: ExifTool gave no FileType\n" unless $$info{FileType};
        die "$path: ExifTool gave no Model\n" unless defined $$info{Model};
        push @fixtures, { path => $path, sha256 => Sha256File($file), format => $$info{FileType} };
        $model{$path} = $$info{Model};
    }
    $perl->Close;
    my $string = JSON::PP->new->latin1->allow_nonref;
    WriteFile($FIXTURES, "[\n" . join(",\n", map {
        my $f = $_;
        "  {\n" . join(",\n", map { "    \"$_\": " . $string->encode($$f{$_}) } 'path', 'sha256', 'format') . "\n  }"
    } @fixtures) . "\n]\n");

    # hold out whole camera models, taken in SHA-256 order of the model name,
    # except the models of the item-1 selector files
    my $spec = ReadJson($REQUESTS);
    my %devModel = map { $model{$_} => 1 } @{$$spec{selector_files}};
    my %filesOf;
    push @{$filesOf{$model{$_}}}, $_ foreach @paths;
    my @order = sort { Digest::SHA::sha256_hex($a) cmp Digest::SHA::sha256_hex($b) or $a cmp $b }
                grep { not $devModel{$_} } keys %filesOf;
    my %format = map { $$_{path} => $$_{format} } @fixtures;
    my (%target, %heldCount);
    ++$target{$format{$_}} foreach @paths;
    $target{$_} = int((HOLDOUT_PERCENT * $target{$_} + 99) / 100) foreach keys %target;
    my (@heldModels, %held);
    foreach my $m (@order) {
        # take this model if one of its formats is still short of its target
        next unless grep { ($heldCount{$format{$_}} // 0) < $target{$format{$_}} } @{$filesOf{$m}};
        push @heldModels, $m;
        foreach (@{$filesOf{$m}}) {
            $held{$_} = 1;
            ++$heldCount{$format{$_}};
        }
    }
    my %sha = map { $$_{path} => $$_{sha256} } @fixtures;
    my %devSha = map { $sha{$_} => 1 } grep { not $held{$_} } @paths;
    foreach (sort keys %held) {
        die "held-out $_ has the same content as a development file\n" if $devSha{$sha{$_}};
    }
    WriteFile($HOLDOUT, $json->encode({
        rule => 'Whole camera models (ExifTool Model tag), taken in SHA-256 order of the model name ' .
                'while a format among the model\'s files has fewer than ' . HOLDOUT_PERCENT .
                '% of its fixture files held out; ' .
                'the models of the item-1 selector files are never held out, and no held-out ' .
                'file shares its content with a development file.',
        models => [ sort @heldModels ],
        files => [ sort keys %held ],
    }));
    printf "%d fixtures, %d held out (%d models; %s)\n", scalar(@fixtures), scalar(keys %held), scalar(@heldModels),
        join(', ', map { my $f = $_; "$f $heldCount{$f} of " . scalar(grep { $format{$_} eq $f } @paths) }
                   sort keys %heldCount);
    return 0;
}

#------------------------------------------------------------------------------
# compare: items 1, 2 and 5

sub Compare
{
    my ($binary, $outDir) = @_;
    die "Usage: $0 compare BINARY [OUTDIR]\n" unless $binary;
    $binary = abs_path($binary) // die "no such binary\n";
    die "$binary is not executable\n" unless -x $binary;
    LoadFixtures();     # dies on a missing or changed fixture
    my $expected = LoadExpected();
    my %heldOut = map { $_ => 1 } @{ReadJson($HOLDOUT)->{files}};
    $outDir //= "$CACHE/compare-" . basename($binary);
    make_path($outDir);

    my $requests = $$expected{requests};
    my $answers = AnswerBothOrders([ $binary ], $requests, $outDir);

    my @results;
    for my $i (0 .. $#$requests) {
        my $request = $$requests[$i];
        my $response = $$answers{forward}{raw}[$i];
        my $result = { id => $$request{id}, kind => $$request{kind}, path => $$request{path},
                       format => $$request{format}, held_out => ($heldOut{$$request{path}} ? 1 : 0),
                       seconds => $$response{seconds} };
        if ($$request{kind} =~ /^selector/) {
            $$result{perl_keys} = grep { $$_[0] ne 'SourceFile' } @{ParseResponse($$request{stdout})->[0]};
        }
        if (IsUnsupported($$response{stdout})) {
            $$result{unsupported} = 1;
            $$result{cause} = UnsupportedCause($$response{stderr});
        } else {
            $$result{unsupported} = 0;
            my $want = ParseResponse($$request{stdout});
            die "$$request{id}: Perl printed " . scalar(@$want) . " objects\n" unless @$want == 1;
            my $got = eval { ParseResponse($$response{stdout}) };
            if (not $got) {
                $$result{invalid_output} = $@;
                $got = [ [ ] ];
            } elsif (@$got != 1) {
                $$result{invalid_output} = scalar(@$got) . " JSON objects";
                $got = [ [ ] ];
            }
            if ($$request{kind} =~ /^selector/) {
                $$result{diff} = SelectorDiff($$want[0], $$got[0]);
            } else {
                $$result{diff} = BreadthDiff($$want[0], CompositeEligibility($$request{composite_sources}), $$got[0]);
            }
        }
        push @results, $result;
    }

    my $report = {
        binary => $binary,
        binary_sha256 => Sha256File($binary),
        stamp => $$expected{stamp},
        selector_names => $$expected{selector_names},
        argv => { map { ($_ => ReadJson($REQUESTS)->{"${_}_argv"}) } 'literal', 'photostructure' },
        stay_open_exit_status => $$answers{exit_status},
        item1 => Item1([ grep { $$_{kind} =~ /^selector/ } @results ]),
        item2 => {
            literal => Item2([ grep { $$_{kind} eq 'literal' } @results ], 1),
            photostructure => Item2([ grep { $$_{kind} eq 'photostructure' } @results ], 0),
        },
        item5 => Item5($requests, $answers),
        results => \@results,
    };
    $$report{pass} = ($$report{item1}{pass} and $$report{item2}{literal}{pass} and
                      $$report{item2}{photostructure}{pass} and $$report{item5}{pass}) ? 1 : 0;
    WriteFile("$outDir/report.json", $json->encode($report));
    my $summary = Summary($report);
    WriteFile("$outDir/summary.txt", $summary);
    print $summary, "Report: $outDir/report.json\n";
    return $$report{pass} ? 0 : 1;
}

#------------------------------------------------------------------------------
# speed: median per-file stay_open time, binary and Perl, same files

# Inputs: 0) array ref of seconds
# Returns: the median in milliseconds, as text with two decimals; undef for no values
sub Median
{
    my @s = sort { $a <=> $b } @{$_[0]};
    return undef unless @s;
    my $median = @s % 2 ? $s[$#s / 2] : ($s[@s / 2 - 1] + $s[@s / 2]) / 2;
    return sprintf('%.2f', 1000 * $median);
}

sub Speed
{
    my ($binary, $outDir) = @_;
    die "Usage: $0 speed BINARY [OUTDIR]\n" unless $binary;
    $binary = abs_path($binary) // die "no such binary\n";
    my $fixtures = LoadFixtures();
    my $spec = ReadJson($REQUESTS);
    my $requests = [ grep { $$_{kind} !~ /^selector/ } @{BuildRequests($fixtures, $spec, [ ])} ];
    $outDir //= "$CACHE/speed-" . basename($binary);
    make_path($outDir);
    my %out = (binary => $binary, binary_sha256 => Sha256File($binary), files => scalar(@$fixtures));
    my %responses;
    foreach my $engine ([ binary => [ $binary ] ], [ perl => [ $^X, "$VENDORED/exiftool" ] ]) {
        my $process = Milestone1::StayOpen->new($$engine[1], "$outDir/$$engine[0].stderr");
        $responses{$$engine[0]} = [ map { $process->Run($$_{argv}) } @$requests ];
        $process->Close;
    }
    # time only the requests the binary answered natively, on both engines:
    # an Unsupported reply is not a read
    foreach my $kind ('literal', 'photostructure') {
        my @native = grep { $$requests[$_]{kind} eq $kind and not IsUnsupported($responses{binary}[$_]{stdout}) }
                     0 .. $#$requests;
        my $count = grep { $$_{kind} eq $kind } @$requests;
        $out{$kind} = { files => $count, binary_unsupported => $count - @native, timed_files => scalar(@native) };
        foreach my $engine ('binary', 'perl') {
            $out{$kind}{"${engine}_median_ms"} = Median([ map { $responses{$engine}[$_]{seconds} } @native ]);
        }
        printf "%-15s median per file over the %d of %d files the binary answered natively: binary %s, Perl %s\n",
            $kind, scalar(@native), $count,
            map { my $ms = $out{$kind}{"${_}_median_ms"}; defined $ms ? "$ms ms" : 'n/a' } 'binary', 'perl';
    }
    WriteFile("$outDir/speed.json", $json->encode(\%out));
    print "Report: $outDir/speed.json\n";
    return 0;
}
