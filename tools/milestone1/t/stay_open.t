# The stay_open driver against a CLI that answers everything Unsupported,
# and against vendored ExifTool
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/../lib";

use File::Temp qw(tempdir);
use Test::More;
use Milestone1 qw(IsUnsupported);
use Milestone1::Expected qw($VENDORED);
use Milestone1::StayOpen;

my $dir = tempdir('milestone1-test-XXXXXX', TMPDIR => 1, CLEANUP => 1);

{
    my $p = Milestone1::StayOpen->new([ "$FindBin::RealBin/bin/unsupported-everything" ], "$dir/stub.err");
    my $r1 = $p->Run([ '-j', '-G', 'a.jpg' ]);
    my $r2 = $p->Run([ '-j', 'b.jpg' ]);
    is($$r1{stdout}, "{unsupported}\n", 'stdout before {ready1}');
    ok(IsUnsupported($$r1{stdout}), 'detected as Unsupported');
    is($$r1{stderr}, "Error: Unsupported: no native engine\n", 'stderr of the first command');
    is($$r2{stderr}, "Error: Unsupported: no native engine\n", 'stderr of the second command only');
    is($p->Close, 0, 'exits 0 after -stay_open False');
}

{
    # vendored ExifTool 13.59, run the way exiftool-vendored runs it
    my $p = Milestone1::StayOpen->new([ $^X, "$VENDORED/exiftool" ], "$dir/perl.err");
    my $r = $p->Run([ '-ver' ]);
    is($$r{stdout}, "13.59\n", 'ExifTool -ver');
    $r = $p->Run([ '-j', '-G', '-EXIF:Make', "$VENDORED/t/images/Canon.jpg" ]);
    like($$r{stdout}, qr/^\[\{\n  "SourceFile": ".*Canon\.jpg",\n  "EXIF:Make": "Canon"\n\}\]\n\z/,
         'one JSON response');
    ok(!IsUnsupported($$r{stdout}), 'not Unsupported');
    $r = $p->Run([ '-j', "$dir/no-such-file.jpg" ]);
    like($$r{stderr}, qr/^Error: File not found - .*no-such-file\.jpg$/m, 'stderr belongs to its command');
    is($p->Close >> 8, 1, 'ExifTool exits 1 after a command with an error');
}

{
    # reads the command (so the write cannot fail) and exits without answering
    my $p = Milestone1::StayOpen->new([ $^X, '-e', 'my $line = <STDIN>; exit 0', '--' ], "$dir/quit.err");
    ok(!eval { $p->Run([ '-ver' ]); 1 }, 'a process that exits early dies');
    like($@, qr/exited before \{ready1\}/, 'with the reason') or diag($@);
}

done_testing();
