# The patched, tracing ExifTool must print exactly what vendored ExifTool
# prints: same stdout, stderr and exit status, byte for byte.
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/lib";

use Test::More;
use PerlDiffTest qw($TOOLS $VENDORED Run CorpusFile ScratchDir);

my %seededEnv = (PERL_HASH_SEED => 0, PERL_PERTURB_KEYS => 0);

sub CheckIdentical
{
    my ($name, @args) = @_;
    my $dir = ScratchDir();
    my @vendored = Run([ $^X, "$VENDORED/exiftool", @args ], \%seededEnv);
    my @patched = Run([ $^X, "$TOOLS/record-trace.pl", "$dir/trace.jsonl", @args ], { });
    ok(length $vendored[0], "$name: vendored ExifTool printed output");
    ok(-s "$dir/trace.jsonl", "$name: trace was recorded");
    is($patched[2], $vendored[2], "$name: exit status");
    ok($patched[0] eq $vendored[0], "$name: stdout is byte-identical");
    ok($patched[1] eq $vendored[1], "$name: stderr is byte-identical") or diag($patched[1]);
}

# every file in ExifTool's own test images, in one process (so state carried
# from file to file is compared too), under the oracle argv and an argv that
# also runs the Filter eval site
CheckIdentical('t/images -j -struct -G', '-j', '-struct', '-G', "$VENDORED/t/images");
CheckIdentical('t/images with -fast and Filter', '-j', '-struct', '-G', '-fast', '-api', 'Filter=s/ +$//',
    "$VENDORED/t/images");
# this Filter warns ("isn't numeric ... at (eval N) line 1.") on every string
# value, so stderr shows whether tracing moved Perl's eval counter
CheckIdentical('t/images with a warning Filter', '-j', '-struct', '-G', '-api', 'Filter=$_ = "x" if $_ > 1e9',
    "$VENDORED/t/images");

# corpus files, one format each
foreach my $file (qw(
    canon/powershot_s110.jpg
    canon/eos_5d_mark_iv.cr2
    canon/eos_r5.cr3
    canon/eos_60d.mov
    apple/IMG_9811.heic
    fujifilm/x100f_01.raf
    dji/fc3582.dng
    nikon/d7500_02.nef
    sony/a7r.arw
    olympus/om_5_01.orf
    panasonic/dc-s1m2.rw2
    google/pixel_7_pro.mp4
    example.png
    example.webp
)) {
    CheckIdentical($file, '-j', '-struct', '-G', CorpusFile($file));
}

done_testing();
