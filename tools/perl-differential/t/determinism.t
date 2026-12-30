# Two recordings of the same command give identical traces and blobs
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/lib";

use Test::More;
use PerlDiffTest qw($TOOLS $VENDORED Run ReadFile CorpusFile ScratchDir);

sub Record
{
    my ($trace, @args) = @_;
    my (undef, $err, $status) = Run([ $^X, "$TOOLS/record-trace.pl", $trace, @args ], { });
    is($status, 0, "record-trace.pl exit status for $trace") or diag($err);
}

sub BlobDir
{
    my $dir = shift;
    return { } unless -d $dir;
    opendir(my $dh, $dir) or die "Can't read $dir: $!";
    my %blobs = map { $_ => ReadFile("$dir/$_") } grep { !/^\./ } readdir $dh;
    return \%blobs;
}

# a file with no blobs, and one whose maker notes and preview are stored as blobs
foreach my $file ("$VENDORED/t/images/Canon.jpg", CorpusFile('canon/eos_r5.cr3')) {
    my ($a, $b) = (ScratchDir(), ScratchDir());
    Record("$a/trace.jsonl", '-j', '-struct', '-G', $file);
    Record("$b/trace.jsonl", '-j', '-struct', '-G', $file);
    my ($traceA, $traceB) = (ReadFile("$a/trace.jsonl"), ReadFile("$b/trace.jsonl"));
    ok(length $traceA, "$file: trace not empty");
    ok($traceA eq $traceB, "$file: traces are identical");
    unlike($traceA, qr{perl-differential/staged}, "$file: trace has no staging paths");
    is_deeply(BlobDir("$a/trace.jsonl.blobs"), BlobDir("$b/trace.jsonl.blobs"), "$file: blobs are identical");
}

done_testing();
