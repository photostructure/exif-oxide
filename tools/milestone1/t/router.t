# Publishing answers the way the router does: the stub's own answer when it is
# native, vendored ExifTool's when the stub says Unsupported
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/../lib";

use File::Temp qw(tempdir);
use Test::More;
use Milestone1 qw(Item5);
use Milestone1::Expected qw($VENDORED);
use Milestone1::Router qw(AnswerBothOrders);

my $dir = tempdir('milestone1-test-XXXXXX', TMPDIR => 1, CLEANUP => 1);
my $stub = "$FindBin::RealBin/bin/unsupported-after-module-load";

sub Texts
{
    my $responses = shift;
    return [ map { [ @$_{'stdout', 'stderr'} ] } @$responses ];
}

# The stub's raw answers depend on what ran before; the published ones don't,
# because each Unsupported answer is replaced by ExifTool's
{
    my $missing = "$dir/no-such-file.jpg";
    my $requests = [ { id => 'version', argv => [ '-ver' ] },
                     { id => 'load', argv => [ '-use', 'MWG', '-ver' ] },
                     { id => 'missing', argv => [ '-j', $missing ] } ];
    my $answers = AnswerBothOrders([ $stub ], $requests, $dir);

    my $loaded = [ "{unsupported}\n", "Error: Unsupported: module loaded earlier\n" ];
    is_deeply(Texts($$answers{forward}{raw}),
              [ [ "13.59\n", '' ], [ "{unsupported}\n", "Error: Unsupported: unported -use\n" ], $loaded ],
              'raw answers in forward order');
    is_deeply(Texts($$answers{reverse}{raw}), [ $loaded, $loaded, $loaded ],
              'raw answers in reverse order, from the same process');
    is($$answers{exit_status}, 0, "the stub's exit status");

    # vendored ExifTool 13.59 prints this for the same three commands:
    # printf '%s\n' -ver -execute1 -use MWG -ver -execute2 -j no-such-file.jpg \
    #     -execute3 -stay_open False | exiftool -stay_open True -@ -
    my $published = [ [ "13.59\n", '' ], [ "13.59\n", '' ], [ '', "Error: File not found - $missing\n" ] ];
    is_deeply(Texts($$answers{forward}{published}), $published, 'published answers in forward order');
    is_deeply(Texts($$answers{reverse}{published}), $published, 'published answers in reverse order');

    is_deeply(Item5($requests, $answers), {
        requests => 3,
        pass => 0,
        differing => [ { id => 'version', streams => [ 'stdout', 'stderr' ] },
                       { id => 'load', streams => [ 'stderr' ] } ],
        published_differing => [ ],
        replays => {
            forward => { count => 2, causes => { 'unported -use' => 1, 'module loaded earlier' => 1 } },
            reverse => { count => 3, causes => { 'module loaded earlier' => 3 } },
        },
    }, "item 5 fails on the binary's own answers, though the published ones match");
}

# One ExifTool session answers all of an order's replays, in that order's
# sequence, so a module loaded by one replayed command changes the next
# replay's answer. ExifTool prints Composite:Orientation only with the MWG
# module loaded:
# exiftool -j -G -Composite:Orientation Canon.jpg                 => no such key
# exiftool -use MWG -j -G -Composite:Orientation Canon.jpg        => "Horizontal (normal)"
{
    my $image = "$VENDORED/t/images/Canon.jpg";
    my $requests = [ { id => 'read', argv => [ '-j', '-G', '-Composite:Orientation', $image ] },
                     { id => 'load', argv => [ '-use', 'MWG' ] } ];
    my $answers = AnswerBothOrders([ $stub ], $requests, $dir);
    is($$answers{forward}{published}[0]{stdout}, qq([{\n  "Native:Answer": 1\n}]\n),
       'a native answer is published as is');
    is($$answers{reverse}{published}[0]{stdout},
       qq([{\n  "SourceFile": "$image",\n  "Composite:Orientation": "Horizontal (normal)"\n}]\n),
       'a replay sees the module an earlier replay loaded');

    is_deeply(Item5($requests, $answers)->{published_differing}, [ {
        id => 'read',
        streams => [ 'stdout' ],
        forward => { stdout => $$answers{forward}{published}[0]{stdout}, stderr => '' },
        reverse => { stdout => $$answers{reverse}{published}[0]{stdout}, stderr => '' },
    } ], 'item 5 gives both published answers when they depend on order');
}

# A replayed command's published answer can depend on order when the binary's
# own answers don't: the ExifTool session sees only the replayed commands, so
# it has loaded other modules than a session that ran every command
{
    my $unsupported = { stdout => "{unsupported}\n", stderr => "Error: Unsupported: x\n" };
    my $answers = {
        forward => { raw => [ $unsupported ], published => [ { stdout => "a\nb\n", stderr => '' } ] },
        reverse => { raw => [ $unsupported ], published => [ { stdout => "b\na\n", stderr => '' } ] },
    };
    my $item5 = Item5([ { id => 'replayed' } ], $answers);
    is($$item5{pass}, 1, "item 5 passes when only ExifTool's replays depend on order");
    is(scalar(@{$$item5{published_differing}}), 1, 'and still reports them');
}

done_testing();
