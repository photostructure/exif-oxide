# Aggregating per-request results into the item 1 and item 2 verdicts
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/../lib";

use Test::More;
use Milestone1 qw(Item1 Item2 Summary);

sub Diff
{
    my %d = (expected => 3, exact => 3, missing => [ ], extra => [ ], differing => [ ], duplicate => [ ], @_);
    return \%d;
}

sub Unsupported
{
    my ($format, %more) = @_;
    return { format => $format, held_out => 0, unsupported => 1, cause => 'no native engine', perl_keys => 3,
             %more };
}

sub Native
{
    my ($format, $diff, %more) = @_;
    return { format => $format, held_out => 0, unsupported => 0, diff => $diff, path => "x.$format",
             perl_keys => 3, %more };
}

# A binary that answers everything Unsupported
{
    my $i1 = Item1([ map { Unsupported('JPEG', id => "s$_") } 1 .. 8 ]);
    is($$i1{native}, 0, 'item 1: no native responses');
    is($$i1{expected_values}, 24, "Perl's values still counted");
    is($$i1{pass}, 0, 'item 1 fails');

    my @files = ((map { Unsupported('JPEG') } 1 .. 245), (map { Unsupported('CR2') } 1 .. 14));
    my $literal = Item2(\@files, 1);
    is($$literal{pass}, 0, 'item 2 literal fails on completion');
    is_deeply($$literal{all}{formats}{CR2}{completion}, { files => 14, native => 0, required => 14, pass => 0 },
              'CR2 completion');
    is_deeply($$literal{all}{unsupported_causes}, { 'no native engine' => 259 }, 'causes counted');
    is($$literal{all}{keys}{expected}, 0, 'no keys compared');
    my $ps = Item2(\@files, 0);
    is($$ps{pass}, 1, 'PhotoStructure argv: nothing native, nothing failing, completion not gated');
}

# Item 1: exact values, extra keys and Unsupported each decide the verdict
{
    my @clean = map { Native('JPEG', Diff(), id => "s$_") } 1 .. 8;
    is(Item1(\@clean)->{pass}, 1, 'all native and exact');
    is(Item1(\@clean)->{exact_values}, 24, 'exact values summed');
    my @wrong = (@clean[0 .. 6], Native('JPEG', Diff(exact => 2, differing => [ { key => 'MakerNotes:X' } ])));
    is(Item1(\@wrong)->{pass}, 0, 'one differing value fails');
    my @extra = (@clean[0 .. 6], Native('JPEG', Diff(extra => [ 'MakerNotes:Y' ])));
    is(Item1(\@extra)->{pass}, 0, 'an extra key fails');
    is(Item1([ @clean[0 .. 6], Unsupported('JPEG') ])->{pass}, 0, 'one fallback fails');
    is(Item1([ @clean[0 .. 6], Native('JPEG', Diff(), invalid_output => 'bad JSON') ])->{pass}, 0,
       'invalid output fails');
}

# Item 2: native files must be clean; completion is 95% per format
{
    my @files = ((map { Native('JPEG', Diff()) } 1 .. 233), (map { Unsupported('JPEG') } 1 .. 12),
                 (map { Native('CR2', Diff()) } 1 .. 14));
    my $r = Item2(\@files, 1);
    is($$r{pass}, 1, '233 of 245 JPEG and 14 of 14 CR2, all clean');
    is($$r{all}{formats}{JPEG}{native_clean}, 233, 'clean native JPEGs');

    my @short = ((map { Native('JPEG', Diff()) } 1 .. 232), (map { Unsupported('JPEG') } 1 .. 13),
                 (map { Native('CR2', Diff()) } 1 .. 14));
    is(Item2(\@short, 1)->{pass}, 0, '232 of 245 JPEG fails');
    is(Item2(\@short, 0)->{pass}, 1, 'but passes where completion is not gated');

    my @missing = (@files[0 .. $#files - 1], Native('CR2', Diff(exact => 2, missing => [ 'EXIF:Make' ]),
                                                    path => 'bad.cr2'));
    my $m = Item2(\@missing, 1);
    is($$m{pass}, 0, 'one native file with a missing key fails');
    is_deeply($$m{all}{failing_native_files}, [ 'bad.cr2' ], 'and is listed');
    is($$m{all}{keys}{missing}, 1, 'missing keys counted');

    my @held = map { { %$_, held_out => 1 } } @files[0 .. 9];
    my $h = Item2([ @held, @files[10 .. $#files] ], 1);
    is($$h{held_out}{formats}{JPEG}{files}, 10, 'held-out files reported separately');
    is($$h{development}{formats}{JPEG}{files}, 235, 'development files');
}

# The summary names each verdict
{
    my @files = map { Unsupported('JPEG') } 1 .. 3;
    my $report = {
        pass => 0, binary => '/bin/x', binary_sha256 => 'abc', stamp => { exiftool_version => '13.59' },
        item1 => Item1([ map { Unsupported('JPEG') } 1 .. 8 ]),
        item2 => { literal => Item2(\@files, 1), photostructure => Item2(\@files, 0) },
        item5 => { pass => 1, requests => 14, differing => [ ],
                   published_differing => [ { id => 'a', streams => [ 'stdout', 'stderr' ] },
                                            { id => 'b', streams => [ 'stderr' ] } ],
                   replays => { forward => { count => 3, causes => { 'module loaded' => 1, 'unported -api' => 2 } },
                                reverse => { count => 14, causes => { 'module loaded' => 14 } } } },
    };
    my $text = Summary($report);
    like($text, qr/^Milestone 1 acceptance: FAIL$/m, 'overall verdict');
    like($text, qr/^Item 1 \(CameraSettings selectors\): FAIL\. 0 of 8 responses native/m, 'item 1 line');
    like($text, qr/^  Unsupported: 3 x no native engine$/m, 'causes listed');
    is(substr($text, index($text, 'Item 5')), <<'END', 'item 5: raw and published differences, and what each order replays');
Item 5 (forward and reverse order in one stay_open process): PASS. 0 of 14 responses (stdout or stderr) differ.
  Published answers that differ, after replay on vendored ExifTool: 2 (reported, not judged).
  forward order: 3 replayed on vendored ExifTool
    Unsupported: 2 x unported -api
    Unsupported: 1 x module loaded
  reverse order: 14 replayed on vendored ExifTool
    Unsupported: 14 x module loaded
END
}

done_testing();
