#!/usr/bin/env perl
#------------------------------------------------------------------------------
# File:         expr_eval.pl
#
# Description:  Evaluate table expressions the way vendored ExifTool's eval
#               sites do, for the expression differential tests
#
# Usage:        expr_eval.pl < cases.jsonl > results.jsonl
#
# Notes:        One JSON request per line: {"package", "text", "vars",
#               "members"}. "vars" maps Perl spellings ("$val", "@val",
#               "%val") to values; "members" sets $$self{NAME}. Values use
#               the trace recorder's encoding (docs/guides/PERL-DIFFERENTIAL.md).
#               The text is evaluated with `eval STRING` in "package" under
#               `use strict`, with $^W = 1 as the exiftool script sets it,
#               $self and $et naming one Image::ExifTool object, and every
#               variable an eval site declares in scope. The response:
#               {"result", "die", "warnings", "vars", "members"} with the
#               variables and members after the evaluation.
#------------------------------------------------------------------------------

use strict;
# no `use warnings`: like ExifTool's modules, the evaluated text gets the
# global $^W warnings, not lexical ones

use FindBin;
use lib "$FindBin::RealBin/../../../third-party/exiftool/lib";
use lib "$FindBin::RealBin/../../../tools/perl-differential/lib";

use JSON::PP;
use Image::ExifTool;
use Image::ExifTool::Canon;
use ExifOxide::PerlTrace;

$^W = 1;
$| = 1;

my @scalars = qw($val $valPt $format $count $tag $tagInfo $priority $size $varSize
                 $dataPt $pos $valuePtr $dirData $subdirStart $start $base $dirStart
                 $conv $type $dataPos $valEnd $tagID $wFlag);
my @arrays = qw(@val @prt @raw @grps);

# one evaluator sub per package, compiled in that package so the string evals
# resolve unqualified names there, with every site variable declared
my %evaluator;
sub Evaluator
{
    my $package = shift;
    return $evaluator{$package} ||= do {
        my $decl = join '', map { "my $_;\n" } @scalars, @arrays, '%val';
        my $load = join '', map { "$_ = \$\$v{'$_'} if exists \$\$v{'$_'};\n" } @scalars;
        $load .= join '', map { (my $n = $_) =~ s/^@//; "\@$n = \@{\$\$v{'$_'}} if exists \$\$v{'$_'};\n" } @arrays;
        $load .= "%val = %{\$\$v{'%val'}} if exists \$\$v{'%val'};\n";
        my $save = join '', map { "\$\$v{'$_'} = $_ if exists \$\$v{'$_'};\n" } @scalars;
        $save .= join '', map { (my $n = $_) =~ s/^@//; "\$\$v{'$_'} = [\@$n] if exists \$\$v{'$_'};\n" } @arrays;
        $save .= "\$\$v{'%val'} = {%val} if exists \$\$v{'%val'};\n";
        my $code = <<"END";
package $package;
use strict;
sub {
    my (\$self, \$text, \$v, \$warnings) = \@_;
    my \$et = \$self;
$decl$load
    local \$SIG{'__WARN__'} = sub { push \@\$warnings, \$_[0] };
    local \$_;
    \$^W = 1;
    my \$result = eval \$text;
    my \$die = \$@;
$save
    return (\$result, \$die);
}
END
        my $sub = eval $code or die "can't compile the evaluator for $package: $@";
        $sub;
    };
}

sub Decode
{
    my $node = shift;
    return undef unless defined $node;
    return $node unless ref $node;
    if (ref $node eq 'HASH') {
        return pack('H*', $$node{bytes}) if exists $$node{bytes};
        return 0 + $$node{iv} if exists $$node{iv};
        return 0.0 + $$node{nv} if exists $$node{nv};
        if (exists $$node{scalar_ref}) {
            my $inner = Decode($$node{scalar_ref});
            return \$inner;
        }
        return [ map { Decode($_) } @{$$node{array}} ] if exists $$node{array};
        return { map { Decode($$_[0]) => Decode($$_[1]) } @{$$node{hash}} } if exists $$node{hash};
    }
    die "can't decode " . encode_json($node) . "\n";
}

my $json = JSON::PP->new->canonical;
my $fresh = Image::ExifTool->new;
my %freshEnc = map { $_ => ExifOxide::PerlTrace::Encode($$fresh{$_}) } keys %$fresh;
while (my $line = <STDIN>) {
    my $req = $json->decode($line);
    my $et = Image::ExifTool->new;
    my $members = $$req{members} || { };
    $$et{$_} = Decode($$members{$_}) foreach sort keys %$members;
    my %v;
    my $vars = $$req{vars} || { };
    foreach my $name (keys %$vars) {
        my $value = Decode($$vars{$name});
        $v{$name} = $value;
    }
    my @warnings;
    my ($result, $die) = Evaluator($$req{package})->($et, $$req{text}, \%v, \@warnings);
    my @out;
    push @out, '"result":' . ExifOxide::PerlTrace::Encode($result);
    push @out, '"die":' . ExifOxide::PerlTrace::EncodeString($die) if $die;
    push @out, '"warnings":[' . join(',', map { ExifOxide::PerlTrace::EncodeString($_) } @warnings) . ']';
    push @out, '"vars":{' . join(',', map { ExifOxide::PerlTrace::EncodeString($_) . ':' .
        ExifOxide::PerlTrace::Encode($v{$_}) } sort keys %v) . '}';
    # members that differ from a new object's: the ones the request set and
    # the ones the evaluation set
    my @changed = grep { not exists $freshEnc{$_} or
        (not ref $$et{$_} and ExifOxide::PerlTrace::Encode($$et{$_}) ne $freshEnc{$_}) } sort keys %$et;
    push @out, '"members":{' . join(',', map { ExifOxide::PerlTrace::EncodeString($_) . ':' .
        ExifOxide::PerlTrace::Encode($$et{$_}) } @changed) . '}';
    print '{' . join(',', @out) . "}\n";
}
