# Comparator logic on synthetic outputs with known missing, extra and
# differing keys
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/../lib";

use Test::More;
use Milestone1 qw(ParseResponse IsUnsupported CompositeEligibility
    BreadthDiff SelectorDiff FormatCompletion OrderDifference);

# ParseResponse keeps each top-level value's exact JSON text
{
    my $objects = ParseResponse(<<'END');
[{
  "SourceFile": "a.jpg",
  "EXIF:FNumber": 1.50,
  "MakerNotes:Lens": {"Min": 1, "Max": [2, "x\"y"]},
  "EXIF:Flag": true
}]
END
    is(scalar(@$objects), 1, 'one object');
    is_deeply($$objects[0], [
        [ 'SourceFile', '"a.jpg"' ],
        [ 'EXIF:FNumber', '1.50' ],
        [ 'MakerNotes:Lens', '{"Min": 1, "Max": [2, "x\\"y"]}' ],
        [ 'EXIF:Flag', 'true' ],
    ], 'raw value text, in output order');
    is_deeply(ParseResponse(''), [ ], 'empty stdout has no objects');
    ok(!eval { ParseResponse('[{"a": 1,}]'); 1 }, 'invalid JSON dies');
    ok(!eval { ParseResponse('[{"a": 1}] x'); 1 }, 'trailing text dies');
    is_deeply(ParseResponse(qq([{\n  "K\\u00e9y": "v"\n}]\n)), [ [ [ "K\x{e9}y", '"v"' ] ] ], 'keys are decoded');
}

# Unsupported is detected on stdout alone
{
    ok(IsUnsupported("{unsupported}\n"), 'the token alone');
    ok(!IsUnsupported("{unsupported}\n[{}]\n"), 'token followed by output');
    ok(!IsUnsupported("[{\"SourceFile\": \"a\"}]\n"), 'tag output');
    ok(!IsUnsupported(''), 'empty stdout');
}

# A Composite tag is gated when every Require and Desire source is in EXIF,
# MakerNotes or File, directly or through other Composite tags
{
    my $sources = {
        'Composite:Aperture'   => [ { key => 'FNumber', group => 'EXIF' } ],
        'Composite:ImageSize'  => [ { key => 'ImageWidth', group => 'File' },
                                   { key => 'ImageHeight', group => 'File' } ],
        'Composite:Lens'       => [ { key => 'MinFocalLength', group => 'MakerNotes' } ],
        'Composite:LightValue' => [ { key => 'Aperture', group => 'Composite' },
                                   { key => 'ISO', group => 'EXIF' } ],
        'Composite:DateTimeCreated' => [ { key => 'DateCreated', group => 'IPTC' } ],
        'Composite:Mixed'      => [ { key => 'FNumber', group => 'EXIF' },
                                   { key => 'Lens', group => 'XMP' } ],
        'Composite:Chained'    => [ { key => 'Mixed', group => 'Composite' } ],
        'Composite:NoSources'  => [ ],
    };
    my $eligible = CompositeEligibility($sources);
    is_deeply($eligible, {
        'Composite:Aperture' => 1, 'Composite:ImageSize' => 1, 'Composite:Lens' => 1,
        'Composite:LightValue' => 1, 'Composite:DateTimeCreated' => 0,
        'Composite:Mixed' => 0, 'Composite:Chained' => 0, 'Composite:NoSources' => 1,
    }, 'eligibility follows Composite sources');
    ok(!eval { CompositeEligibility({ 'Composite:A' => [ { key => 'Gone', group => 'Composite' } ] }); 1 },
        'a Composite source with no record dies');
}

# Breadth: the gated keys are EXIF, MakerNotes and eligible Composite keys
{
    my $expected = [
        [ 'SourceFile', '"a.jpg"' ],
        [ 'File:FileSize', '"1 kB"' ],
        [ 'EXIF:Make', '"Canon"' ],
        [ 'EXIF:FNumber', '2.8' ],
        [ 'EXIF:ISO', '100' ],
        [ 'MakerNotes:MacroMode', '"Unknown (0)"' ],
        [ 'XMP:Lens', '"x"' ],
        [ 'Composite:Aperture', '2.8' ],
        [ 'Composite:Mixed', '"m"' ],
    ];
    my $eligible = { 'Composite:Aperture' => 1, 'Composite:Mixed' => 0 };
    my $actual = [
        [ 'SourceFile', '"a.jpg"' ],
        [ 'File:FileSize', '"2 kB"' ],          # ungated difference
        [ 'EXIF:Make', '"Canon"' ],
        [ 'EXIF:FNumber', '2.80' ],             # differing text
        [ 'MakerNotes:MacroMode', '"Unknown (0)"' ],
        [ 'MakerNotes:Invented', '1' ],         # extra
        [ 'XMP:Other', '"y"' ],                 # ungated extra
        [ 'Composite:Aperture', '2.8' ],
        [ 'Composite:Mixed', '"other"' ],       # ineligible: ignored
        [ 'Composite:Made', '1' ],              # extra
    ];
    my $diff = BreadthDiff($expected, $eligible, $actual);
    is_deeply($diff, {
        expected => 5,
        exact => 3,
        missing => [ 'EXIF:ISO' ],
        extra => [ 'Composite:Made', 'MakerNotes:Invented' ],
        differing => [ { key => 'EXIF:FNumber', expected => '2.8', actual => '2.80' } ],
        duplicate => [ ],
    }, 'missing, extra and differing keys');

    my $dup = BreadthDiff($expected, $eligible, [ @$expected, [ 'EXIF:Make', '"Canon"' ] ]);
    is_deeply($$dup{duplicate}, [ 'EXIF:Make' ], 'a key printed twice is reported');
    ok(!eval { BreadthDiff($expected, { }, $expected); 1 },
        'an expected Composite key without a source record dies');
}

# Selector requests: every key but SourceFile is expected
{
    my $expected = [ [ 'SourceFile', '"a"' ], [ 'MakerNotes:MacroMode', '"Normal"' ],
                     [ 'MakerNotes:Quality', '"Fine"' ], [ 'MakerNotes:LensType', '1' ] ];
    my $actual = [ [ 'SourceFile', '"a"' ], [ 'MakerNotes:MacroMode', '"Normal"' ],
                   [ 'MakerNotes:Quality', '"fine"' ], [ 'File:FileName', '"a"' ] ];
    is_deeply(SelectorDiff($expected, $actual), {
        expected => 3,
        exact => 1,
        missing => [ 'MakerNotes:LensType' ],
        extra => [ 'File:FileName' ],
        differing => [ { key => 'MakerNotes:Quality', expected => '"Fine"', actual => '"fine"' } ],
        duplicate => [ ],
    }, 'selector diff counts exact values');
}

# Native completion: at least 95% of each format's files answered natively
{
    my $c = FormatCompletion(245, 233);
    is_deeply($c, { files => 245, native => 233, required => 233, pass => 1 }, '233 of 245 passes');
    is($$c{required}, 233, '95% of 245 rounds up');
    ok(!FormatCompletion(245, 232)->{pass}, '232 of 245 fails');
    is(FormatCompletion(14, 13)->{required}, 14, 'CR2 needs all 14');
    ok(!FormatCompletion(14, 0)->{pass}, 'an all-Unsupported binary fails');
}

# Item 5 compares the whole response: stdout and stderr
{
    my $a = { stdout => "{unsupported}\n", stderr => "Error: Unsupported: unported Filter\n", seconds => 1 };
    is_deeply(OrderDifference($a, { %$a, seconds => 2 }), [ ], 'same response, different time');
    is_deeply(OrderDifference($a, { %$a, stderr => "Error: Unsupported: unported Geolocation\n" }), [ 'stderr' ],
              'a stderr difference with identical stdout');
    is_deeply(OrderDifference($a, { stdout => "[{}]\n", stderr => '' }), [ 'stdout', 'stderr' ], 'both differ');
}

done_testing();
