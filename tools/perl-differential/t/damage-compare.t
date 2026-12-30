# damage-compare.pl must make the same copies for the same seed, and must count
# every kind of wrong answer. The engine here is ExifTool behind a script that
# gives wrong answers for files of certain sizes, so each copy cut in the first
# 64 bytes shows one of them.
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/lib";

use JSON::PP ();
use Test::More;
use PerlDiffTest qw($REPO $TOOLS $VENDORED Run ReadJsonl ScratchDir);

my $tool = "$TOOLS/damage-compare.pl";
my $dir = ScratchDir();

sub WriteFile
{
    my ($path, $data) = @_;
    open(my $fh, '>:raw', $path) or die "$path: $!";
    print $fh $data;
    close $fh or die "$path: $!";
    return $path;
}

# --- the copies ---

my $gif = "$VENDORED/t/images/GIF.gif";
my @list = map { (Run([ $^X, $tool, '--list', '--copies', 80, '--seed', $_, $gif ]))[0] } 5, 5, 6;
is($list[1], $list[0], 'the same seed makes the same copies');
isnt($list[2], $list[0], 'another seed makes other copies');
my @edits = map { (split /\t/)[1] } split /\n/, $list[0];
is(scalar(@edits), 64 + 80, 'every copy is made');
is_deeply([ @edits[0 .. 63] ], [ map { "cut:$_" } 0 .. 63 ], 'a cut at each of the first 64 bytes');
is(scalar(grep { /^cut:/ } @edits), 64 + 20, 'other cuts');
is(scalar(grep { /^\d+:(..)=(?!\1)..$/ } @edits), 20, 'changed bytes');
is(scalar(grep { /^\d*[02468]:((?:..){2}|(?:..){4}|(?:..){8})=(..)+$/ and length($1) == length((split /=/)[1]) }
    @edits), 20, 'overwritten sizes and offsets');
is(scalar(grep { /^\d+:(?:(..){1,32}=|=(..){1,32})$/ } @edits), 20, 'removed or repeated bytes');

# --- the classes ---

my $source = <<'END';
#!PERL
use strict;
use warnings;
use lib 'REPO/tools/milestone1/lib';
use Milestone1::StayOpen;
$| = 1;
STDERR->autoflush(1);
my $isRelease = $0 =~ /release$/;
my $exiftool = Milestone1::StayOpen->new([ $^X, 'REPO/third-party/exiftool/exiftool' ], "$0.$$.stderr");
my ($commands, @args) = (0);
while (<STDIN>) {
    chomp;
    push(@args, $_), next unless /^-execute(\d+)$/;
    my $n = $1;
    my ($path) = grep { -f } @args;
    my $size = -s $path;
    my $answer = $exiftool->Run([ @args ]);
    my ($out, $err) = @$answer{qw(stdout stderr)};
    @args = ();
    ++$commands;
    if ($isRelease) {
        $out =~ s/LineCount": \d+/LineCount": 998/ if $size == 19;
    } elsif ($size == 10) {
        ($out, $err) = ("{unsupported}\n", "Error: Unsupported: a cause\n");
    } elsif ($size == 11 or $size == 20 && $commands > 1) {
        $out =~ s/LineCount": \d+/LineCount": 999/;
    } elsif ($size == 12) {
        $out =~ s/^(.*LineCount".*\n)(.*\n)/$2$1/m;
    } elsif ($size == 13) {
        kill 'SEGV', $$;
    } elsif ($size == 14) {
        ($out, $err) = ('', "\nthread 'main' panicked at engine/src/x.rs:1:2:\noops\nError: internal error: oops\n");
    } elsif ($size == 15) {
        sleep 60;
    } elsif ($size == 16) {
        my $large = 'x' x ($size * 20_000_000);
    } elsif ($size == 18 and $commands > 1) {
        ($out, $err) = ("{unsupported}\n",
            "Error: Unsupported: a tag, after a command that the engine didn't answer\n");
    }
    print STDERR $err;
    print "$out\{ready$n}\n";
}
END
$source =~ s/PERL/$^X/;
$source =~ s/REPO/$REPO/g;
my @engines = map { WriteFile("$dir/$_", $source) } 'debug', 'release';
chmod 0755, @engines;
my $text = WriteFile("$dir/lines.txt", "line\n" x 20);
my @run = ($^X, $tool, '--seconds', 3, '--megabytes', 200, map { ('--engine', $_) } @engines);
my ($out, $err, $status) = Run([ @run, '--copies', 0, '--out', "$dir/out", $text ]);
is($err, '', 'no errors');
is($status >> 8, 1, 'the exit status tells of findings');
my @tables = map { [ split /\t/ ] } grep { /^t(?:ype|xt|otal)\t/ } split /\n/, $out;
is(scalar(@tables), 6, 'a table for each engine') or diag($out);
foreach ([ debug => @tables[0, 1], { identical => 57, unsupported => 1, different => 1, order => 1,
        session => 1, crash => 2, slow => 1, large => 1 } ],
    [ release => @tables[3, 4], { identical => 64, different => 1, builds => 8 } ])
{
    my ($name, $head, $cells, $expected) = @$_;
    my %count;
    @count{@$head} = @$cells;
    delete @count{qw(type images)};
    delete @count{grep { !$count{$_} } keys %count};
    is_deeply(\%count, $expected, "counts of the $name engine") or diag($out);
}
my %found = map { ("$$_{n}$$_{m} $$_{class} $$_{edits}[-1]" => $_) } ReadJsonl("$dir/out/findings.jsonl");
is($found{'0-1 different cut:11'}{alike}, 'different: File:LineCount', 'the tag that differs');
is_deeply($found{'0-1 different cut:11'}{lines}, [ '<   "File:LineCount": 999', '>   "File:LineCount": 3' ],
    'the lines that differ');
is($found{'0-1 crash cut:14'}{alike}, 'crash: engine/src/x.rs:1:2', 'the place of a panic');
is($found{'0-1 crash cut:13'}{alike}, 'crash: exit status 0, signal 11', 'the signal');
is(scalar(@{ $found{'0-1 session cut:20'}{reduced} }), 2, 'one earlier file is enough');

# --- one edit ---

($out, $err, $status) = Run([ @run[0 .. $#run - 2], '--edit', 'none', '--edit', 'cut:20', $text ]);
like($out, qr/: different\n<   "File:LineCount": 999\n>   "File:LineCount": 4\n\z/, 'a session of edits');
is($status >> 8, 1, 'its exit status');
($out, $err, $status) = Run([ @run[0 .. $#run - 2], '--reduce', '--edit', '3:650a6c696e650a=0a', $text ]);
like($out, qr/: identical\n/, 'an edit that shows nothing isn\'t reduced');
($out, $err, $status) = Run([ @run[0 .. $#run - 2], '--edit', '3:ff=00', $text ]);
like($err, qr/^The image has other bytes at this offset: 3:ff=00$/m, 'an edit of another image');

# an edit's bytes that don't matter go: this engine is wrong if byte 20 is `X`
$source =~ s/\$size == 11/do { open my \$fh, '<', \$path; local \$\/; substr(<\$fh>, 20, 1) eq 'X' }/;
WriteFile($engines[0], $source);
($out, $err, $status) = Run([ @run[0 .. $#run - 2], '--reduce', '--edit', '18:65 0a 6c 69=41 42 58 43' =~ s/ //gr, $text ]);
like($out, qr/, 20:6c=58: different\n/, 'an edit is reduced') or diag($out, $err);

done_testing();
