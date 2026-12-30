#------------------------------------------------------------------------------
# File:         Expected.pm
#
# Description:  The milestone 1 fixtures and requests, and Perl's expected
#               responses to them
#
# Notes:        The cache stamp hashes this file, StayOpen.pm,
#               composite-sources.pl, fixtures.json and requests.json, so a
#               change to anything that shapes the expected output makes the
#               cache stale.
#------------------------------------------------------------------------------
package Milestone1::Expected;

use strict;
use warnings;

use Cwd qw(abs_path);
use Digest::SHA ();
use Exporter qw(import);
use File::Basename qw(dirname);
use File::Path qw(make_path);
use JSON::PP ();

use Milestone1::StayOpen;

our @EXPORT_OK = qw($TOOLS $REPO $VENDORED $CACHE $FIXTURES $HOLDOUT $REQUESTS $EXPECTED
    ResolvePath ReadFile WriteFile ReadJson Sha256File LoadFixtures SelectorNames
    BuildRequests GenerateExpected LoadExpected);

our $TOOLS = abs_path(dirname(__FILE__) . '/../..');
our $REPO = abs_path("$TOOLS/../..");
our $VENDORED = "$REPO/third-party/exiftool";
our $CACHE = "$TOOLS/.cache";
our $FIXTURES = "$TOOLS/fixtures.json";
our $HOLDOUT = "$TOOLS/holdout.json";
our $REQUESTS = "$TOOLS/requests.json";
our $EXPECTED = "$CACHE/expected.json";

# Byte strings round-trip through latin1 JSON unchanged
my $json = JSON::PP->new->latin1->canonical->pretty;

#------------------------------------------------------------------------------
# Inputs: 0) manifest path (repo-relative, or starting with ~/)
sub ResolvePath
{
    my $path = shift;
    return $path =~ m{^~/(.*)} ? "$ENV{HOME}/$1" : "$REPO/$path";
}

sub ReadFile
{
    my $path = shift;
    open(my $fh, '<:raw', $path) or die "open $path: $!\n";
    local $/;
    return scalar readline($fh);
}

sub WriteFile
{
    my ($path, $bytes) = @_;
    open(my $fh, '>:raw', $path) or die "open $path: $!\n";
    print $fh $bytes or die "write $path: $!\n";
    close $fh or die "close $path: $!\n";
}

sub ReadJson
{
    return JSON::PP->new->latin1->decode(ReadFile(shift));
}

sub Sha256File
{
    my $path = shift;
    return Digest::SHA->new(256)->addfile($path, 'b')->hexdigest;
}

#------------------------------------------------------------------------------
# Read fixtures.json and check every file against it
# Returns: array ref of { path, sha256, format }; dies listing every missing
#          or changed fixture
sub LoadFixtures
{
    my $fixtures = ReadJson($FIXTURES);
    my (%seen, @problems);
    foreach my $fixture (@$fixtures) {
        die "$FIXTURES lists $$fixture{path} twice\n" if $seen{$$fixture{path}}++;
        my $file = ResolvePath($$fixture{path});
        if (not -f $file) {
            push @problems, "$$fixture{path}: missing ($file)";
        } elsif ((my $sha = Sha256File($file)) ne $$fixture{sha256}) {
            push @problems, "$$fixture{path}: SHA-256 is $sha, manifest says $$fixture{sha256}";
        }
    }
    die join("\n", "Fixture check failed:", @problems), "\n" if @problems;
    return $fixtures;
}

#------------------------------------------------------------------------------
# The selector names: every name GetTagInfoList gives for the table's
# non-directive keys, in key order (40 for Canon::CameraSettings in 13.59)
# Inputs: 0) table name
sub SelectorNames
{
    my $tableName = shift;
    unshift @INC, "$VENDORED/lib" unless grep { $_ eq "$VENDORED/lib" } @INC;
    require Image::ExifTool;
    my $table = Image::ExifTool::GetTagTable($tableName) or die "no table $tableName\n";
    my (%seen, @names);
    foreach my $key (sort { $a <=> $b } grep { /^\d+(\.\d+)?$/ } keys %$table) {
        foreach my $tagInfo (Image::ExifTool::GetTagInfoList($table, $key)) {
            push @names, $$tagInfo{Name} unless $seen{$$tagInfo{Name}}++;
        }
    }
    return \@names;
}

# Inputs: 0) argv template with one "{file}" element, 1) absolute file path
sub FillArgv
{
    my ($template, $file) = @_;
    die "argv template needs exactly one {file}\n" unless 1 == grep { $_ eq '{file}' } @$template;
    return [ map { $_ eq '{file}' ? $file : $_ } @$template ];
}

#------------------------------------------------------------------------------
# Every request the runner sends, in forward order: the selector requests
# (printed, then numeric, per selector file), then the literal argv on every
# fixture, then the PhotoStructure argv on every fixture
# Inputs: 0) fixtures, 1) requests.json contents, 2) selector names
# Returns: array ref of { id, kind, path, format, argv }
sub BuildRequests
{
    my ($fixtures, $spec, $names) = @_;
    my %format = map { $$_{path} => $$_{format} } @$fixtures;
    my @requests;
    foreach my $path (@{$$spec{selector_files}}) {
        die "selector file $path is not in $FIXTURES\n" unless $format{$path};
        foreach my $mode ([ 'selector-printed', '' ], [ 'selector-numeric', '#' ]) {
            my $template = [ '-j', '-struct', '-G', (map { "-MakerNotes:$_$$mode[1]" } @$names), '{file}' ];
            push @requests, { id => "$$mode[0] $path", kind => $$mode[0], path => $path,
                              format => $format{$path}, argv => FillArgv($template, ResolvePath($path)) };
        }
    }
    foreach my $kind ('literal', 'photostructure') {
        foreach my $fixture (@$fixtures) {
            push @requests, { id => "$kind $$fixture{path}", kind => $kind, path => $$fixture{path},
                              format => $$fixture{format},
                              argv => FillArgv($$spec{"${kind}_argv"}, ResolvePath($$fixture{path})) };
        }
    }
    return \@requests;
}

# What the cached expected output depends on
sub Stamp
{
    my $version = `$^X $VENDORED/exiftool -ver`;
    die "vendored ExifTool did not run\n" if $?;
    chomp $version;
    my %stamp = (exiftool_version => $version);
    foreach my $file ('fixtures.json', 'requests.json', 'composite-sources.pl',
                      'lib/Milestone1/Expected.pm', 'lib/Milestone1/StayOpen.pm') {
        $stamp{"$file sha256"} = Sha256File("$TOOLS/$file");
    }
    return \%stamp;
}

#------------------------------------------------------------------------------
# Run vendored ExifTool on every request and cache its responses, plus the
# sources of every Composite tag in the breadth responses
sub GenerateExpected
{
    my $fixtures = LoadFixtures();
    my $spec = ReadJson($REQUESTS);
    my $names = SelectorNames($$spec{selector_table});
    my $requests = BuildRequests($fixtures, $spec, $names);
    make_path($CACHE);

    my $plain = Milestone1::StayOpen->new([ $^X, "$VENDORED/exiftool" ], "$CACHE/expected-plain.stderr");
    foreach my $request (@$requests) {
        my $r = $plain->Run($$request{argv});
        @$request{'stdout', 'stderr'} = @$r{'stdout', 'stderr'};
    }
    my $exitStatus = $plain->Close;

    # Composite sources, from a second run with BuildCompositeTags wrapped.
    # It sends every request in the same order as the first run, since an
    # ExifTool stay_open process's output can depend on the commands before
    # it (the first command in a fresh process can print Composite tags in
    # a different order).
    my $sourcesPath = "$CACHE/composite-sources.jsonl";
    unlink $sourcesPath;
    my $hooked = Milestone1::StayOpen->new([ $^X, "$TOOLS/composite-sources.pl", $sourcesPath ],
                                           "$CACHE/expected-hooked.stderr");
    my $read = 0;
    foreach my $request (@$requests) {
        my $r = $hooked->Run($$request{argv});
        # the hooked run must print what the plain run printed (except the
        # access time, which the plain run's read may have updated)
        my ($hookedOut, $plainOut) = map { join '', grep { !/"File:FileAccessDate"/ } split /^/, $_ }
                                     $$r{stdout}, $$request{stdout};
        die "$$request{id}: the hooked ExifTool printed something else\n" unless $hookedOut eq $plainOut;
        my $lines = -e $sourcesPath ? ReadFile($sourcesPath) : '';
        my $new = substr($lines, $read);
        $read = length $lines;
        next if $$request{kind} =~ /^selector/;
        my $file = ResolvePath($$request{path});
        my %sources;
        foreach my $line (split /\n/, $new) {
            my $record = JSON::PP->new->latin1->decode($line);
            die "$$request{id}: sources recorded for $$record{file}\n" unless $$record{file} eq $file;
            my $text = JSON::PP->new->canonical->encode($$record{sources});
            die "$$request{id}: $$record{name} built twice from different sources\n"
                if exists $sources{$$record{name}} and
                   JSON::PP->new->canonical->encode($sources{$$record{name}}) ne $text;
            $sources{$$record{name}} = $$record{sources};
        }
        $$request{composite_sources} = \%sources;
    }
    die "hooked ExifTool exited with status $?, the first run with $exitStatus\n"
        unless $hooked->Close == $exitStatus;

    WriteFile($EXPECTED, $json->encode({ stamp => Stamp(), selector_names => $names, stay_open_exit_status => $exitStatus,
                                   requests => $requests }));
    printf "%d requests (%d selector names) cached in %s\n", scalar(@$requests), scalar(@$names), $EXPECTED;
}

# Returns: the cached expected output; dies if it is missing or stale
sub LoadExpected
{
    die "$EXPECTED is missing: run `milestone1.pl expected`\n" unless -f $EXPECTED;
    my $expected = ReadJson($EXPECTED);
    my $want = JSON::PP->new->canonical->encode(Stamp());
    my $have = JSON::PP->new->canonical->encode($$expected{stamp});
    die "$EXPECTED is stale (made for $have, now $want): run `milestone1.pl expected`\n" unless $want eq $have;
    return $expected;
}

1;
