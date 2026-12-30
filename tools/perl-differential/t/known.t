# Trace records for expressions whose results were checked by hand
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/lib";

use Test::More;
use PerlDiffTest qw($TOOLS $VENDORED Run ReadJsonl CorpusFile ScratchDir);

sub Trace
{
    my $file = shift;
    my $dir = ScratchDir();
    my (undef, $err, $status) = Run([ $^X, "$TOOLS/record-trace.pl", "$dir/trace.jsonl", '-j', '-struct', '-G', $file ], { });
    is($status, 0, "traced $file") or diag($err);
    return ReadJsonl("$dir/trace.jsonl");
}

sub Find
{
    my ($records, $kind, $table, $name, $convType) = @_;
    my @found = grep {
        $$_{kind} eq $kind and $$_{tag} and $$_{tag}{tag_info}{table} eq $table and
        $$_{tag}{tag_info}{name} eq $name and (not $convType or $$_{conv_type} eq $convType)
    } @$records;
    is(scalar(@found), 1, "one $kind record for $table $name") or return { };
    return $found[0];
}

# t/images/Canon.jpg: CameraSettings MacroMode is 0, which its PrintConv hash
# (1 => Macro, 2 => Normal) doesn't have, and there is no OTHER
my @canon = Trace("$VENDORED/t/images/Canon.jpg");
my $macro = Find(\@canon, 'PrintConv', 'Image::ExifTool::Canon::CameraSettings', 'MacroMode', 'hash');
is_deeply($$macro{inputs}, { '$val' => { iv => '0' } }, 'MacroMode input is 0');
is($$macro{result}, 'Unknown (0)', 'MacroMode prints Unknown (0)');
ok(!$$macro{hit}, 'MacroMode lookup missed');

# ComponentsConfiguration "1 2 3 0" misses its hash and goes to the OTHER sub,
# which prints each component
my $components = Find(\@canon, 'OTHER', 'Image::ExifTool::Exif::Main', 'ComponentsConfiguration');
is($$components{conv_type}, 'code', 'OTHER is a code ref');
is($$components{code}{file}, 'lib/Image/ExifTool/Exif.pm', 'OTHER sub is in Exif.pm');
is($$components{result}, 'Y, Cb, Cr, -', 'ComponentsConfiguration OTHER result');

# Composite Aperture's RawConv reads @val, which FoundTag fills from the
# required tags (FNumber 9, ApertureValue 9.0 in `exiftool -n -FNumber
# -ApertureValue t/images/Canon.jpg`)
my $aperture = Find(\@canon, 'RawConv', 'Image::ExifTool::Composite', 'Aperture');
is($$aperture{expr}, '($val[0] || $val[1]) ? $val : undef', 'Aperture RawConv text');
is(scalar(@{$$aperture{inputs}{'@val'}{array} || [ ]}), 2, 'Aperture RawConv records both @val inputs');

# test-images/canon/powershot_s110.jpg: FocalUnits is 1000 (exiftool -v3 shows
# "FocalUnits = 1000" and "MinFocalLength = 5200"), so MinFocalLength is 5.2
my @s110 = Trace(CorpusFile('canon/powershot_s110.jpg'));
my $units = Find(\@s110, 'RawConv', 'Image::ExifTool::Canon::CameraSettings', 'FocalUnits');
is($$units{expr}, '$$self{FocalUnits} = $val', 'FocalUnits RawConv text');
is_deeply($$units{self_changes},
    [ { path => [ 'FocalUnits' ], before => { absent => JSON::PP::true }, after => { iv => '1000' } } ],
    'FocalUnits RawConv sets the reader member');
my $min = Find(\@s110, 'ValueConv', 'Image::ExifTool::Canon::CameraSettings', 'MinFocalLength');
is($$min{expr}, '$val / ($$self{FocalUnits} || 1)', 'MinFocalLength ValueConv text');
is_deeply($$min{inputs}{'$val'}, { iv => '5200' }, 'MinFocalLength raw value');
is_deeply($$min{self_reads}, [ { path => [ 'FocalUnits' ], value => { iv => '1000' } } ],
    'MinFocalLength reads FocalUnits');
is_deeply($$min{result}, { nv => '5.2' }, 'MinFocalLength is 5.2 (a double)');

# test-images/apple/IMG_9811.heic: the ContentDescribes RawConv (a code ref
# calling QuickTime::ParseContentDescribes) reads $$et{ItemInfo}{$id} and adds
# ItemInfo->{52}{RefersTo}{51} (value 003400010033: item 52 describes item 51)
my @heic = Trace(CorpusFile('apple/IMG_9811.heic'));
my @describes = grep {
    $$_{kind} eq 'RawConv' and $$_{tag} and $$_{tag}{tag_info}{name} eq 'ContentDescribes' and
    $$_{inputs}{'$val'} eq pack('H*', '003400010033')
} @heic;
is(scalar(@describes), 1, 'one ContentDescribes RawConv for item 52');
my $describes = $describes[0] || { };
my ($itemRead) = grep { $$_{path}[0] eq 'ItemInfo' } @{$$describes{self_reads} || [ ]};
ok($itemRead && $$itemRead{dynamic} && $$itemRead{value}, 'computed ItemInfo subscript records the whole member');
my ($itemChange) = grep { $$_{path} and $$_{path}[0] eq 'ItemInfo' } @{$$describes{self_changes} || [ ]};
ok($itemChange, 'nested ItemInfo change is recorded') or diag(explain($$describes{self_changes}));

done_testing();
