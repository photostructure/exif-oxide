# Shared helpers for the perl-differential tool tests
package PerlDiffTest;

use strict;
use warnings;

use Cwd qw(abs_path);
use Exporter qw(import);
use File::Basename qw(dirname);
use File::Temp qw(tempdir);
use JSON::PP ();

our @EXPORT_OK = qw($REPO $TOOLS $VENDORED Run ReadFile ReadJsonl CallHarness CorpusFile ScratchDir);

our $TOOLS = abs_path(dirname(__FILE__) . '/../..');
our $REPO = abs_path("$TOOLS/../..");
our $VENDORED = "$REPO/third-party/exiftool";

my $json = JSON::PP->new->utf8;

sub ScratchDir
{
    return tempdir('perl-diff-test-XXXXXX', TMPDIR => 1, CLEANUP => 1);
}

# Run a command with stdout and stderr captured to files
# Inputs: 0) command array ref, 1) hash ref of environment overrides,
#         2) optional file to use as stdin
# Returns: (stdout bytes, stderr bytes, exit status)
sub Run
{
    my ($cmd, $env, $stdin) = @_;
    my $dir = ScratchDir();
    my $pid = fork;
    die "fork: $!" unless defined $pid;
    unless ($pid) {
        $ENV{$_} = $$env{$_} foreach keys %{$env || { }};
        open(STDIN, '<', $stdin // '/dev/null') or die "stdin: $!";
        open(STDOUT, '>', "$dir/out") or die "stdout: $!";
        open(STDERR, '>', "$dir/err") or die "stderr: $!";
        exec(@$cmd) or die "exec $$cmd[0]: $!";
    }
    waitpid($pid, 0);
    my $status = $?;
    return (ReadFile("$dir/out"), ReadFile("$dir/err"), $status);
}

sub ReadFile
{
    my $path = shift;
    open(my $fh, '<', $path) or die "Can't read $path: $!";
    binmode $fh;
    local $/;
    my $data = <$fh>;
    return $data // '';
}

sub ReadJsonl
{
    my $path = shift;
    return map { $json->decode($_) } grep { /\S/ } split /\n/, ReadFile($path);
}

# Send requests (hash refs) to call-harness.pl and return its decoded responses
sub CallHarness
{
    my @requests = @_;
    my $dir = ScratchDir();
    open(my $fh, '>', "$dir/requests.jsonl") or die "requests: $!";
    print $fh $json->encode($_), "\n" foreach @requests;
    close $fh or die "requests: $!";
    my ($out, $err, $status) = Run([ $^X, "$TOOLS/call-harness.pl" ], { }, "$dir/requests.jsonl");
    die "call-harness.pl exited with status $status: $err" if $status;
    return map { $json->decode($_) } split /\n/, $out;
}

# Path of a corpus file under test-images/; a missing file fails the test run
sub CorpusFile
{
    my $rel = shift;
    my $path = "$REPO/test-images/$rel";
    die "Missing corpus file $path (test-images/ is the corpus checkout)\n" unless -f $path;
    return $path;
}

1;
