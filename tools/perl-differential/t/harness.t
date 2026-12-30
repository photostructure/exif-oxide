# call-harness.pl: subs that take the reader, plain helpers, ProcessBinaryData
# with a Hook, and error reporting. Expected values were checked by hand.
use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/lib";

use Test::More;
use PerlDiffTest qw(CallHarness);

my $reader = { object => 'Image::ExifTool' };

# QuickTime MovieHeader: version byte, 3 flag bytes, CreateDate, ModifyDate,
# TimeScale, Duration (64-bit dates and duration when the version is 1)
my $qtDate = 3786912000;    # 2024:01:01 00:00:00 UTC in seconds since 1904
my $mvhd0 = pack('CCnNNNN', 0, 0, 0, $qtDate, $qtDate, 600, 6000) . ("\0" x 80);
my $mvhd1 = pack('CCnNNNNNN', 1, 0, 0, 0, $qtDate, 0, $qtDate, 600, 0, 6000) . ("\0" x 80);
sub MovieHeader
{
    my ($id, $data) = @_;
    return {
        id => $id,
        sub => 'Image::ExifTool::ProcessBinaryData',
        byte_order => 'MM',
        args => [ $reader,
            { hash => [ [ 'DataPt', { scalar_ref => { bytes => unpack('H*', $data) } } ],
                        [ 'DataPos', 0 ], [ 'DirLen', length $data ], [ 'DirStart', 0 ] ] },
            { table => 'Image::ExifTool::QuickTime::MovieHeader' } ],
    };
}

my @responses = CallHarness(
    { id => 'exposure', sub => 'Image::ExifTool::Exif::PrintExposureTime', args => [ 0.004 ] },
    { id => 'exposure-long', sub => 'Image::ExifTool::Exif::PrintExposureTime', args => [ { nv => '0.3' } ] },
    { id => 'exposure-undef', sub => 'Image::ExifTool::Exif::PrintExposureTime', args => [ undef ] },
    { id => 'date', sub => 'Image::ExifTool::ConvertDateTime', args => [ $reader, '2024:01:02 03:04:05' ],
      options => { DateFormat => '%Y/%m/%d' } },
    { id => 'dms', sub => 'Image::ExifTool::GPS::ToDMS', args => [ $reader, { nv => '37.7749' }, 1, 'N' ] },
    # 5.2 mm lens; 15625 pixels per inch on a 4000x3000 image: a 6.5024 x
    # 4.8768 mm sensor, 8.128 mm diagonal; 43.267 / 8.128 = 5.3232
    { id => 'scale', sub => 'Image::ExifTool::Exif::CalcScaleFactor35efl',
      args => [ $reader, '5.2', undef, undef, undef, undef, undef, undef, '2', '15625', '15625', '4000', '3000' ] },
    # Canon LensType 2 is "Canon EF 28mm f/2.8 or Sigma Lens"; of its entries
    # only 2.1, "Sigma 24mm f/2.8 Super Wide II", is 24 mm
    { id => 'lens', sub => 'Image::ExifTool::Exif::PrintLensID', require => [ 'Image::ExifTool::Canon' ],
      members => { TAG_INFO => { hash => [ [ 'LensType', { tag_info => {
          table => 'Image::ExifTool::Canon::CameraSettings', id => '22', name => 'LensType' } } ] ] } },
      args => [ $reader, 'Canon EF 28mm f/2.8 or Sigma Lens', undef, undef, 2, 24, 2.8, undef, 24, 24 ] },
    MovieHeader('mvhd0', $mvhd0),
    MovieHeader('mvhd1', $mvhd1),
    # a string where ProcessBinaryData wants the dirInfo hash
    { id => 'dies', sub => 'Image::ExifTool::ProcessBinaryData', args => [ $reader, 'x', undef ] },
    { id => 'bad-field', sub => 'Image::ExifTool::Exif::PrintExposureTime', args => [ 1 ], bogus => 1 },
    { id => 'bad-string', sub => 'Image::ExifTool::Exif::PrintExposureTime', args => [ "\x{e9}" ] },
);
my %resp = map { $$_{id} => $_ } @responses;

# XMP-dc:Subject is a List tag: FoundTag keys $$et{LIST_TAGS} by the tag's
# information hash, whose address differs from process to process
my $subjectCall = { id => 'subject', sub => 'Image::ExifTool::FoundTag', require => [ 'Image::ExifTool::XMP' ],
    args => [ $reader, { tag_info => { table => 'Image::ExifTool::XMP::dc', id => 'subject', name => 'Subject' } },
              'test' ] };
my ($subjectA) = CallHarness($subjectCall);
my ($subjectB) = CallHarness($subjectCall);
is_deeply($subjectA, $subjectB, 'List tag responses are identical across processes');
my ($listTags) = grep { $$_{member} eq 'LIST_TAGS' } @{$$subjectA{reader_changes}};
is_deeply($$listTags{after}{hash}[0][0],
    { tag_info => { table => 'Image::ExifTool::XMP::dc', id => 'subject', name => 'Subject' } },
    'a key that is a stringified tag information hash encodes as that tag');

# Canon::Main tag 12 has three conditional SerialNumber entries; GetTagInfo
# picks one by Model, and that tag_info must decode to the same entry
my ($serialInfo) = CallHarness({ id => 'serial-info', sub => 'Image::ExifTool::GetTagInfo',
    require => [ 'Image::ExifTool::Canon' ], members => { Model => 'Canon EOS 60D' },
    args => [ $reader, { table => 'Image::ExifTool::Canon::Main' }, '12' ] });
is($$serialInfo{result}{tag_info}{name}, 'SerialNumber', 'GetTagInfo returns a SerialNumber entry');
ok(defined $$serialInfo{result}{tag_info}{index}, 'a conditional entry records its index');
my ($serialFound) = CallHarness({ id => 'serial-found', sub => 'Image::ExifTool::FoundTag',
    require => [ 'Image::ExifTool::Canon' ], args => [ $reader, $$serialInfo{result}, { iv => '1234' } ] });
is($$serialFound{result}, 'SerialNumber', 'the returned tag_info can be passed back')
    or diag(explain($serialFound));

# a tag added to an already loaded table after an earlier request indexed the
# tables (as reading XMP with an unknown property does) still encodes as a tag
my $reviewList = { table => 'Image::ExifTool::XMP::dc', id => 'reviewList', name => 'ReviewList' };
my (undef, undef, $reviewFound) = CallHarness(
    $subjectCall,
    { id => 'add-tag', sub => 'Image::ExifTool::AddTagToTable', context => 'void',
      args => [ { table => 'Image::ExifTool::XMP::dc' }, 'reviewList',
                { hash => [ [ 'List', 'Bag' ], [ 'Name', 'ReviewList' ] ] } ] },
    { id => 'review', sub => 'Image::ExifTool::FoundTag', require => [ 'Image::ExifTool::XMP' ],
      args => [ $reader, { tag_info => $reviewList }, 'test' ] },
);
my ($reviewKeys) = grep { $$_{member} eq 'LIST_TAGS' } @{$$reviewFound{reader_changes}};
is_deeply($$reviewKeys{after}{hash}[0][0], { tag_info => $reviewList },
    'a tag added to a loaded table encodes as that tag') or diag(explain($reviewFound));
is(scalar(@responses), 12, 'one response per request');

is($resp{exposure}{result}, '1/250', 'PrintExposureTime(0.004)');
is($resp{'exposure-long'}{result}, '0.3', 'PrintExposureTime(0.3)');
# the exiftool script sets $^W, so IsFloat warns about the undefined value
is_deeply($resp{'exposure-undef'}{warnings},
    [ map { "Use of uninitialized value \$_[0] in pattern match (m//) at lib/Image/ExifTool.pm line $_.\n" } 5948, 5950 ],
    'PrintExposureTime(undef) warns as under exiftool');
is($resp{date}{result}, '2024/01/02', 'ConvertDateTime applies the DateFormat option');
is($resp{dms}{result}, q{37 deg 46' 29.64" N}, 'ToDMS with CoordFormat default and N/S reference');
is_deeply($resp{scale}{result}, { nv => '5.323156410625969' }, 'CalcScaleFactor35efl');
is_deeply($resp{scale}{args_after}[0], { index => 1, after => { nv => '5.2' } },
    'CalcScaleFactor35efl converts its arguments in place (ToFloat)');
is($resp{lens}{result}, 'Sigma 24mm f/2.8 Super Wide II', 'PrintLensID picks the 24 mm Sigma');

# MovieHeader version 0: the Hooks leave the 32-bit formats alone
my $v0 = $resp{mvhd0};
is_deeply($$v0{result}, { iv => '1' }, 'ProcessBinaryData returns 1');
my %found0 = map { $$_{tag}{tag_info}{name} => $$_{value} } @{$$v0{found_tags}};
is_deeply($found0{CreateDate}, { iv => "$qtDate" }, 'v0 CreateDate as read');
is_deeply($found0{TimeScale}, { iv => '600' }, 'v0 TimeScale');
is_deeply($found0{Duration}, { iv => '6000' }, 'v0 Duration');
my @hooks0 = grep { $$_{kind} eq 'Hook' } @{$$v0{evals}};
is(scalar(@hooks0), 3, 'v0 evaluates three Hooks');
ok(!(grep { $$_{inputs_after} } @hooks0), 'v0 Hooks change nothing');
my ($createConv) = grep { $$_{kind} eq 'RawConv' and $$_{tag}{tag_info}{name} eq 'CreateDate' } @{$$v0{evals}};
is_deeply($$createConv{result}, { iv => '1704067200' }, 'CreateDate RawConv subtracts the 1904 offset');
my %changed0 = map { $$_{member} => $_ } @{$$v0{reader_changes}};
is_deeply($changed0{MovieHeaderVersion}{after}, { iv => '0' }, 'RawConv stores MovieHeaderVersion');

# MovieHeader version 1: each Hook switches to int64u and adds 4 to $varSize
my $v1 = $resp{mvhd1};
my @hooks1 = grep { $$_{kind} eq 'Hook' } @{$$v1{evals}};
is_deeply([ map { $$_{inputs_after} } @hooks1 ], [
    { '$format' => 'int64u', '$varSize' => { iv => '4' } },
    { '$format' => 'int64u', '$varSize' => { iv => '8' } },
    { '$format' => 'int64u', '$varSize' => { iv => '12' } },
], 'v1 Hooks set int64u and grow $varSize');
my %found1 = map { $$_{tag}{tag_info}{name} => $$_{value} } @{$$v1{found_tags}};
is_deeply($found1{CreateDate}, { iv => "$qtDate" }, 'v1 CreateDate read as int64u');
is_deeply($found1{TimeScale}, { iv => '600' }, 'v1 TimeScale after the shifted offsets');

like($resp{dies}{die}, qr/^Can't use string \("x"\) as a HASH ref .* at lib\/Image\/ExifTool\.pm line \d+\./,
    'a sub that dies reports die, with the staging path removed')
    or diag(explain($resp{dies}));
like($resp{'bad-field'}{error}, qr/unknown request field 'bogus'/, 'unknown request fields are errors');
like($resp{'bad-string'}{error}, qr/plain JSON strings must be ASCII/, 'non-ASCII plain strings are errors');

done_testing();
