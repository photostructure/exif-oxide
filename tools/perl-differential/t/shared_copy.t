# The tools share one staged copy of ExifTool (about 21 MB): concurrent first
# runs make it once, and a run leaves no other copy behind however it ends
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/lib";

use Test::More;
use Time::HiRes qw(sleep time);
use PerlDiffTest qw($TOOLS $VENDORED ReadFile ScratchDir);

my $request = '{"id":1,"sub":"Image::ExifTool::Exif::PrintExposureTime","args":[0.004]}';
my $deadline = 30;  # seconds for a condition that normally holds within one

# a checkout with no staged copy yet
my $checkout = ScratchDir();
mkdir "$checkout/$_" or die "mkdir $_: $!" foreach qw(tools third-party tmp);
system('cp', '-a', $TOOLS, "$checkout/tools/") == 0 or die "cp failed\n";
symlink($VENDORED, "$checkout/third-party/exiftool") or die "symlink: $!";
my $harness = "$checkout/tools/perl-differential/call-harness.pl";

# Wait for a condition
# Returns: true if it held before the deadline
sub Await
{
    my $condition = shift;
    my $end = time + $deadline;
    until (&$condition()) {
        return 0 if time > $end;
        sleep 0.02;
    }
    return 1;
}

# Start the harness and send it one request
# Returns: hash ref with pid, in (its stdin), out (file with its stdout)
my $runs = 0;
sub Start
{
    my $out = "$checkout/out" . ++$runs;
    pipe(my $read, my $write) or die "pipe: $!";
    my $pid = fork;
    die "fork: $!" unless defined $pid;
    unless ($pid) {
        setpgrp;    # so Kill also stops the cp that makes the copy
        $ENV{TMPDIR} = "$checkout/tmp";
        open(STDIN, '<&', $read) or die "stdin: $!";
        open(STDOUT, '>', $out) or die "stdout: $!";
        exec($^X, $harness) or die "exec: $!";
    }
    close $read;
    $write->autoflush(1);
    print $write "$request\n";
    return { pid => $pid, in => $write, out => $out };
}

sub Answers { my $run = shift; return Await(sub { -s $$run{out} and ReadFile($$run{out}) =~ /"1\/250"/ }) }

sub Kill
{
    my $run = shift;
    kill 'KILL', -$$run{pid};
    waitpid($$run{pid}, 0);
    Await(sub { not kill 0, -$$run{pid} }) or die "process group $$run{pid} is still running\n";
}

sub Finish
{
    my $run = shift;
    close $$run{in};
    waitpid($$run{pid}, 0);
    return $?;
}

# names in a directory, below the checkout
sub Names { return [ sort map { s{.*/}{}r } glob("$checkout/$_[0]/*") ] }
my $staged = '.cache/perl-differential/staged';

my @first = map { Start() } 1 .. 4;
ok(Answers($_), 'a concurrent first run answers') foreach @first;
Kill($_) foreach @first;
my $copies = Names($staged);
is(scalar(@$copies), 1, 'killed, they leave one copy');

{
    my $run = Start();
    ok(Answers($run), 'a later run answers');
    is(Finish($run), 0, 'and exits normally');
    is_deeply(Names($staged), $copies, 'and uses the same copy');
}

{
    open(my $fh, '>>', "$checkout/tools/perl-differential/lib/ExifOxide/PerlTrace.pm") or die "PerlTrace.pm: $!";
    print $fh "# changed\n";
    close $fh or die "PerlTrace.pm: $!";
    my $run = Start();
    ok(Await(sub { grep { /^new-/ } @{Names($staged)} }), 'a changed source gets its own copy');
    Kill($run);
    is(scalar(grep { !/^new-/ } @{Names($staged)}), 1, 'an unfinished copy is not used');
    $run = Start();
    ok(Answers($run), 'and the next run makes it');
    Kill($run);
    is(scalar(grep { !/^new-/ } @{Names($staged)}), 2, 'the old and the new copy');
}

is_deeply(Names('tmp'), [ ], 'nothing is left in the temporary directory');

done_testing;
