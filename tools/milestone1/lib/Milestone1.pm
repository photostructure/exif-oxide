#------------------------------------------------------------------------------
# File:         Milestone1.pm
#
# Description:  Pure comparison logic for the read-engine rebuild's milestone 1
#               acceptance criteria (items 1, 2 and 5 of the "Milestone 1"
#               section of _todo/20261124-P0-read-engine-rebuild.md)
#
# Notes:        No I/O here; milestone1.pl runs the processes and writes the
#               reports. Values are compared as their exact JSON text.
#------------------------------------------------------------------------------
package Milestone1;

use strict;
use warnings;

use Exporter qw(import);
use JSON::PP ();

our @EXPORT_OK = qw(ParseResponse IsUnsupported UnsupportedCause CompositeEligibility
    BreadthDiff SelectorDiff FormatCompletion OrderDifference Item1 Item2 Item5
    Summary
    GATED_GROUPS COMPOSITE_SOURCE_GROUPS);

# Family 0 groups whose keys item 2 gates on (Composite keys only when eligible)
use constant GATED_GROUPS => qw(EXIF MakerNotes Composite);

# A Composite key is gated when its Require and Desire tags all come from these
use constant COMPOSITE_SOURCE_GROUPS => qw(EXIF MakerNotes File);

my $stringRe = qr/"(?:[^"\\]|\\.)*"/s;

#------------------------------------------------------------------------------
# Split ExifTool -j output into its objects, keeping each value's JSON text
# Inputs: 0) stdout of one command
# Returns: array ref of objects, each an array ref of [ key, raw JSON value ]
#          pairs in output order; dies on anything but a JSON array of objects
sub ParseResponse
{
    my $text = shift;
    return [ ] if $text eq '';
    # validate everything (numbers, escapes) with a real parser first
    JSON::PP->new->decode($text);
    my @objects;
    pos($text) = 0;
    $text =~ /\G\s*\[\s*/gc or die "response is not a JSON array\n";
    unless ($text =~ /\G\]/gc) {
        for (;;) {
            push @objects, ParseObjectPairs(\$text);
            last unless $text =~ /\G\s*,\s*/gc;
        }
        $text =~ /\G\s*\]/gc or die "unterminated JSON array\n";
    }
    $text =~ /\G\s*\z/gc or die "text after the JSON array\n";
    return \@objects;
}

# Inputs: 0) ref to the text, positioned at a '{'
# Returns: array ref of [ key, raw value ] pairs
sub ParseObjectPairs
{
    my $textRef = shift;
    my $keyDecoder = JSON::PP->new->allow_nonref;
    $$textRef =~ /\G\{\s*/gc or die "expected a JSON object\n";
    my @pairs;
    return \@pairs if $$textRef =~ /\G\}/gc;
    for (;;) {
        $$textRef =~ /\G($stringRe)\s*:\s*/gc or die "expected a key\n";
        my $key = $keyDecoder->decode($1);
        my $start = pos($$textRef);
        SkipValue($textRef);
        push @pairs, [ $key, substr($$textRef, $start, pos($$textRef) - $start) ];
        next if $$textRef =~ /\G\s*,\s*/gc;
        $$textRef =~ /\G\s*\}/gc or die "unterminated JSON object\n";
        return \@pairs;
    }
}

# Advance past one JSON value
sub SkipValue
{
    my $textRef = shift;
    return if $$textRef =~ /\G$stringRe/gc;
    return if $$textRef =~ /\G(?:true|false|null|-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?)/gc;
    if ($$textRef =~ /\G\{/gc) {
        pos($$textRef) -= 1;
        ParseObjectPairs($textRef);
        return;
    }
    if ($$textRef =~ /\G\[\s*/gc) {
        return if $$textRef =~ /\G\]/gc;
        for (;;) {
            SkipValue($textRef);
            next if $$textRef =~ /\G\s*,\s*/gc;
            $$textRef =~ /\G\s*\]/gc or die "unterminated JSON array\n";
            return;
        }
    }
    die "expected a JSON value\n";
}

#------------------------------------------------------------------------------
# Did the binary answer this command with the typed Unsupported response?
# Inputs: 0) the command's stdout (before the {readyN} line)
# Notes: the format is T5's (the CLI stream's); only this sub and
#        UnsupportedCause know it. Detection uses stdout only.
sub IsUnsupported
{
    return $_[0] eq "{unsupported}\n";
}

# Inputs: 0) the stderr of a command answered Unsupported
# Returns: the cause it gives, or '' if it gives none
sub UnsupportedCause
{
    return $_[0] =~ /^Error: Unsupported: (.*)$/m ? $1 : '';
}

#------------------------------------------------------------------------------
# Decide which Composite keys item 2 gates on
# Inputs: 0) hash ref: "Composite:Name" => array ref of { key, group } for each
#            Require and Desire tag that was present when Perl built it
#            (key is the source tag name, group its family 0 group)
# Returns: hash ref: "Composite:Name" => 1 if every source is in EXIF,
#          MakerNotes or File, directly or through eligible Composite tags,
#          otherwise 0
sub CompositeEligibility
{
    my $sources = shift;
    my %allowed = map { $_ => 1 } COMPOSITE_SOURCE_GROUPS;
    my (%eligible, %visiting);
    my $decide;
    $decide = sub {
        my $name = shift;
        return $eligible{$name} if exists $eligible{$name};
        my $list = $$sources{$name} or die "no source record for $name\n";
        die "circular Composite sources at $name\n" if $visiting{$name}++;
        my $ok = 1;
        foreach my $src (@$list) {
            if ($$src{group} eq 'Composite') {
                $ok = 0 unless $decide->("Composite:$$src{key}");
            } elsif (not $allowed{$$src{group}}) {
                $ok = 0;
            }
        }
        delete $visiting{$name};
        return $eligible{$name} = $ok;
    };
    $decide->($_) foreach sort keys %$sources;
    return \%eligible;
}

#------------------------------------------------------------------------------
# Compare one breadth response with Perl's (item 2)
# Inputs: 0) Perl's pairs, 1) CompositeEligibility result for this response,
#         2) the binary's pairs
# Returns: { expected, exact, missing, extra, differing, duplicate }
sub BreadthDiff
{
    my ($expected, $eligible, $actual) = @_;
    my $gatedGroup = join '|', GATED_GROUPS;
    my (%inPerl, @gated);
    foreach my $pair (@$expected) {
        my ($key, $raw) = @$pair;
        $inPerl{$key} = 1;
        next unless $key =~ /^($gatedGroup):/;
        if ($1 eq 'Composite') {
            die "no source record for $key\n" unless exists $$eligible{$key};
            next unless $$eligible{$key};
        }
        push @gated, $pair;
    }
    my @extra = grep { /^($gatedGroup):/ and not $inPerl{$_} } map { $$_[0] } @$actual;
    return Diff(\@gated, $actual, \@extra);
}

#------------------------------------------------------------------------------
# Compare one selector response with Perl's (item 1): every key but SourceFile
# Inputs: 0) Perl's pairs, 1) the binary's pairs
# Returns: { expected, exact, missing, extra, differing, duplicate }
sub SelectorDiff
{
    my ($expected, $actual) = @_;
    my @want = grep { $$_[0] ne 'SourceFile' } @$expected;
    my %inPerl = map { $$_[0] => 1 } @want;
    my @extra = grep { $_ ne 'SourceFile' and not $inPerl{$_} } map { $$_[0] } @$actual;
    return Diff(\@want, $actual, \@extra);
}

# Inputs: 0) expected pairs to check, 1) actual pairs, 2) extra keys
sub Diff
{
    my ($want, $actual, $extra) = @_;
    my (%got, %count);
    foreach my $pair (@$actual) {
        $got{$$pair[0]} = $$pair[1] unless $count{$$pair[0]}++;
    }
    my (@missing, @differing);
    my $exact = 0;
    foreach my $pair (@$want) {
        my ($key, $raw) = @$pair;
        if (not exists $got{$key}) {
            push @missing, $key;
        } elsif ($got{$key} eq $raw) {
            ++$exact;
        } else {
            push @differing, { key => $key, expected => $raw, actual => $got{$key} };
        }
    }
    my %seenExtra;
    return {
        expected  => scalar(@$want),
        exact     => $exact,
        missing   => [ sort @missing ],
        extra     => [ sort grep { not $seenExtra{$_}++ } @$extra ],
        differing => [ sort { $$a{key} cmp $$b{key} } @differing ],
        duplicate => [ sort grep { $count{$_} > 1 } keys %count ],
    };
}

#------------------------------------------------------------------------------
# Native completion for one format: at least 95% of its files answered natively
# Inputs: 0) number of files, 1) number answered natively
sub FormatCompletion
{
    my ($files, $native) = @_;
    my $required = int((95 * $files + 99) / 100);
    return { files => $files, native => $native, required => $required,
             pass => ($native >= $required ? 1 : 0) };
}

#------------------------------------------------------------------------------
# Item 5: which parts of a request's response changed between the forward and
# reverse passes
# Inputs: 0) forward response, 1) reverse response ({ stdout, stderr })
# Returns: array ref of the differing streams, in the order stdout, stderr
sub OrderDifference
{
    my ($forward, $reverse) = @_;
    return [ grep { $$forward{$_} ne $$reverse{$_} } 'stdout', 'stderr' ];
}

#------------------------------------------------------------------------------
# Aggregating per-request results into the report

# A result with no difference of any kind
sub Clean
{
    my $r = shift;
    return 0 if $$r{invalid_output};
    my $d = $$r{diff};
    return !(@{$$d{missing}} or @{$$d{extra}} or @{$$d{differing}} or @{$$d{duplicate}});
}

# Item 1: all selector responses native, every value exact, no extra keys
# Inputs: 0) selector results; each has perl_keys, the number of keys other
#         than SourceFile in Perl's response
sub Item1
{
    my $results = shift;
    my %t = (responses => scalar(@$results), native => 0, expected_values => 0, exact_values => 0,
             missing => 0, extra => 0, differing => 0, duplicate => 0, invalid => 0);
    my @perFile;
    foreach my $r (@$results) {
        my $row = { id => $$r{id}, unsupported => $$r{unsupported}, expected => $$r{perl_keys} };
        $t{expected_values} += $$r{perl_keys};
        unless ($$r{unsupported}) {
            ++$t{native};
            ++$t{invalid} if $$r{invalid_output};
            my $d = $$r{diff};
            $t{exact_values} += $$d{exact};
            $t{$_} += @{$$d{$_}} foreach qw(missing extra differing duplicate);
            $$row{exact} = $$d{exact};
        }
        push @perFile, $row;
    }
    $t{per_response} = \@perFile;
    $t{pass} = ($t{native} == $t{responses} and $t{exact_values} == $t{expected_values} and
                not $t{extra} and not $t{duplicate} and not $t{invalid}) ? 1 : 0;
    return \%t;
}

# Item 2 for one breadth argv: every native file clean; with $gated, also at
# least 95% native completion per format
sub Item2
{
    my ($results, $gated) = @_;
    my $out = { completion_gated => $gated };
    my %subsets = (all => $results, development => [ grep { not $$_{held_out} } @$results ],
                   held_out => [ grep { $$_{held_out} } @$results ]);
    foreach my $name (sort keys %subsets) {
        my $set = $subsets{$name};
        my (%formats, %causes);
        foreach my $r (@$set) {
            my $f = $formats{$$r{format}} //= { files => 0, native => 0, native_clean => 0 };
            ++$$f{files};
            if ($$r{unsupported}) {
                ++$causes{$$r{cause}};
            } else {
                ++$$f{native};
                ++$$f{native_clean} if Clean($r);
            }
        }
        foreach my $format (sort keys %formats) {
            my $f = $formats{$format};
            $$f{completion} = FormatCompletion($$f{files}, $$f{native});
        }
        my @failing = map { $$_{path} } grep { not $$_{unsupported} and not Clean($_) } @$set;
        $$out{$name} = { formats => \%formats, unsupported_causes => \%causes,
                         failing_native_files => \@failing,
                         keys => KeyTotals($set) };
    }
    my $all = $$out{all};
    my $complete = 1;
    $complete &&= $$_{completion}{pass} foreach values %{$$all{formats}};
    $$out{pass} = (not @{$$all{failing_native_files}} and (not $gated or $complete)) ? 1 : 0;
    return $out;
}

sub KeyTotals
{
    my $set = shift;
    my %t = (expected => 0, exact => 0, missing => 0, extra => 0, differing => 0, duplicate => 0,
             invalid_output => 0);
    foreach my $r (grep { not $$_{unsupported} } @$set) {
        ++$t{invalid_output} if $$r{invalid_output};
        $t{expected} += $$r{diff}{expected};
        $t{exact} += $$r{diff}{exact};
        $t{$_} += @{$$r{diff}{$_}} foreach qw(missing extra differing duplicate);
    }
    return \%t;
}

# Item 5: the binary's own (raw) responses are the same in forward and
# reverse order. The answers a caller publishes are reported but not judged:
# the ExifTool session that answers the replays sees only those commands, so
# it can print Composite tags in another order than a session that ran them all.
# Inputs: 0) requests, 1) Milestone1::Router::AnswerBothOrders result
# Returns: { requests, pass, differing, published_differing, replays };
#          published_differing has both published answers to each request
#          whose answers differ
sub Item5
{
    my ($requests, $answers) = @_;
    my ($forward, $reverse) = @$answers{'forward', 'reverse'};
    my (@differing, @publishedDiffering, %replays);
    foreach my $i (0 .. $#$requests) {
        my $id = $$requests[$i]{id};
        my $streams = OrderDifference($$forward{raw}[$i], $$reverse{raw}[$i]);
        push @differing, { id => $id, streams => $streams } if @$streams;
        my ($f, $r) = map { { stdout => $$_{stdout}, stderr => $$_{stderr} } }
                      $$forward{published}[$i], $$reverse{published}[$i];
        $streams = OrderDifference($f, $r);
        push @publishedDiffering, { id => $id, streams => $streams, forward => $f, reverse => $r }
            if @$streams;
    }
    foreach my $order ('forward', 'reverse') {
        my @unsupported = grep { IsUnsupported($$_{stdout}) } @{$$answers{$order}{raw}};
        my %causes;
        ++$causes{UnsupportedCause($$_{stderr})} foreach @unsupported;
        $replays{$order} = { count => scalar(@unsupported), causes => \%causes };
    }
    return { requests => scalar(@$requests), pass => (@differing ? 0 : 1), differing => \@differing,
             published_differing => \@publishedDiffering, replays => \%replays };
}

sub PassText
{
    return $_[0] ? 'PASS' : 'FAIL';
}

# Inputs: 0) hash ref: Unsupported cause => count
# Returns: one summary line per cause, most frequent first
sub CauseLines
{
    my $causes = shift;
    return map { sprintf("  Unsupported: %d x %s", $$causes{$_}, length($_) ? $_ : '(no cause on stderr)') }
           sort { $$causes{$b} <=> $$causes{$a} or $a cmp $b } keys %$causes;
}

sub Summary
{
    my $report = shift;
    my $i1 = $$report{item1};
    my @lines = ("Milestone 1 acceptance: " . PassText($$report{pass}),
                 "Binary: $$report{binary} (sha256 $$report{binary_sha256})",
                 "Expected: vendored ExifTool $$report{stamp}{exiftool_version}",
                 '',
                 sprintf("Item 1 (CameraSettings selectors): %s. %d of %d responses native; " .
                         "%d of %d values exact; %d missing, %d extra, %d differing, %d duplicate keys.",
                         PassText($$i1{pass}), $$i1{native}, $$i1{responses}, $$i1{exact_values},
                         $$i1{expected_values}, @$i1{qw(missing extra differing duplicate)}));
    foreach my $kind ('literal', 'photostructure') {
        my $i2 = $$report{item2}{$kind};
        push @lines, '', sprintf("Item 2, %s argv: %s%s", $kind, PassText($$i2{pass}),
            $$i2{completion_gated} ? '' : ' (completion reported, not gated)');
        foreach my $subset ('all', 'development', 'held_out') {
            my $s = $$i2{$subset};
            my @formats = map {
                my $f = $$s{formats}{$_};
                sprintf("%s %d/%d native (need %d), %d clean", $_, $$f{native}, $$f{files},
                        $$f{completion}{required}, $$f{native_clean})
            } sort keys %{$$s{formats}};
            my $k = $$s{keys};
            push @lines, sprintf("  %-11s %s; keys on native files: %d of %d exact, %d missing, " .
                                 "%d extra, %d differing, %d duplicate, %d invalid outputs",
                                 "$subset:", join('; ', @formats), @$k{qw(exact expected missing extra
                                 differing duplicate invalid_output)});
        }
        push @lines, CauseLines($$i2{all}{unsupported_causes});
    }
    my $i5 = $$report{item5};
    push @lines, '', sprintf("Item 5 (forward and reverse order in one stay_open process): %s. " .
                             "%d of %d responses (stdout or stderr) differ.",
                             PassText($$i5{pass}), scalar(@{$$i5{differing}}), $$i5{requests}),
        sprintf("  Published answers that differ, after replay on vendored ExifTool: %d (reported, not judged).",
                scalar(@{$$i5{published_differing}}));
    foreach my $order ('forward', 'reverse') {
        my $replays = $$i5{replays}{$order};
        push @lines, "  $order order: $$replays{count} replayed on vendored ExifTool",
                     map { "  $_" } CauseLines($$replays{causes});
    }
    return join("\n", @lines) . "\n";
}

1;
