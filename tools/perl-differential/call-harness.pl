#!/usr/bin/env perl
#------------------------------------------------------------------------------
# File:         call-harness.pl
#
# Description:  Call ExifTool subs with given arguments and reader state, and
#               report what they return and change (JSON lines over stdio)
#
# Usage:        call-harness.pl < requests.jsonl > responses.jsonl
#
# Notes:        One JSON request per input line, one JSON response per output
#               line, in order. Subs run inside a staged, patched copy of
#               vendored ExifTool, so each response also lists the table
#               expressions the call evaluated and the tags it found. Anything
#               ExifTool prints goes to stderr. The protocol and the value
#               encoding are in docs/guides/PERL-DIFFERENTIAL.md.
#------------------------------------------------------------------------------

use strict;
use warnings;

# Hash order can change what ExifTool does, so run with a fixed seed
# (not under "perl -c", which make check-perl runs)
BEGIN {
    unless ($^C or (($ENV{PERL_HASH_SEED} // '') eq '0' and ($ENV{PERL_PERTURB_KEYS} // '') eq '0')) {
        $ENV{PERL_HASH_SEED} = 0;
        $ENV{PERL_PERTURB_KEYS} = 0;
        exec($^X, $0, @ARGV) or die "Can't re-run $0: $!\n";
    }
}

use FindBin;
use lib "$FindBin::RealBin/lib";

use B ();
use Scalar::Util ();
use Cwd qw(abs_path);
use JSON::PP ();
use ExifOxide::StageExifTool;

# this process records into memory, never into a trace file
delete $ENV{EXIF_OXIDE_PERL_TRACE};
delete $ENV{EXIF_OXIDE_PERL_TRACE_BLOBS};

my $vendored = abs_path("$FindBin::RealBin/../../third-party/exiftool");
my $staged = ExifOxide::StageExifTool::SharedCopy($vendored);
unshift @INC, "$staged/lib";
require Image::ExifTool;
require ExifOxide::PerlTrace;

# the exiftool script enables global warnings, so ExifTool's subs warn there
$^W = 1;

my $initialByteOrder = Image::ExifTool::GetByteOrder();
my $requestJson = JSON::PP->new->utf8;
my $idJson = JSON::PP->new->ascii->canonical->allow_nonref;
my %requestFields = map { $_ => 1 } qw(id sub args context options members byte_order require);

# responses go to the original stdout; ExifTool's own printing goes to stderr
open(my $protocol, '>&', \*STDOUT) or die "Can't dup stdout: $!\n";
binmode $protocol;
$protocol->autoflush(1);
open(STDOUT, '>&', \*STDERR) or die "Can't redirect stdout: $!\n";
binmode STDIN;

while (my $line = <STDIN>) {
    # keep Perl from appending "<STDIN> line N" to die and warning messages
    $. = 0;
    next unless $line =~ /\S/;
    print $protocol HandleRequest($line), "\n" or die "Can't write response: $!\n";
}
exit 0;

#------------------------------------------------------------------------------
sub HandleRequest
{
    my $line = shift;
    my $req = eval { $requestJson->decode($line) };
    return ErrorResponse(undef, "invalid JSON: $@") unless defined $req;
    return ErrorResponse(undef, 'request must be a JSON object') unless ref $req eq 'HASH';
    my $response = eval { Call($req) };
    return ErrorResponse($req, $@) unless defined $response;
    return $response;
}

sub ErrorResponse
{
    my ($req, $msg) = @_;
    my %resp = (error => ExifOxide::PerlTrace::EncodeString(Relative($msg)));
    $resp{id} = $idJson->encode($$req{id}) if ref $req eq 'HASH' and exists $$req{id};
    return ExifOxide::PerlTrace::JsonObject(\%resp);
}

# Remove the staging path from messages so responses are reproducible
sub Relative
{
    my $s = shift;
    $s =~ s{\Q$staged\E/}{}g;
    return $s;
}

#------------------------------------------------------------------------------
# Run one request
# Returns: response JSON text; dies with a message for a bad request
sub Call
{
    my $req = shift;
    foreach (sort keys %$req) {
        die "unknown request field '$_'\n" unless $requestFields{$_};
    }
    my $sub = $$req{sub};
    die "'sub' must be a fully qualified sub name\n" unless defined $sub and $sub =~ /^\w+(?:::\w+)+$/;
    my $context = $$req{context} // 'scalar';
    die "'context' must be scalar, list or void\n" unless $context =~ /^(scalar|list|void)$/;
    (my $package = $sub) =~ s/::\w+$//;
    foreach my $module ($package, @{$$req{require} || [ ]}) {
        (my $file = "$module.pm") =~ s{::}{/}g;
        require $file;
    }

    my $et = Image::ExifTool->new;
    Image::ExifTool::SetByteOrder($initialByteOrder);
    if (defined $$req{byte_order}) {
        die "'byte_order' must be II or MM\n" unless $$req{byte_order} =~ /^(II|MM)$/;
        Image::ExifTool::SetByteOrder($$req{byte_order});
    }
    my $options = $$req{options} || { };
    $et->Options($_ => Decode($$options{$_}, $et)) foreach sort keys %$options;
    my $members = $$req{members} || { };
    foreach my $name (sort keys %$members) {
        my $node = $$members{$name};
        if (ref $node eq 'HASH' and keys %$node == 1 and exists $$node{absent}) {
            delete $$et{$name};
        } else {
            $$et{$name} = Decode($node, $et);
        }
    }
    my @args = map { Decode($_, $et) } @{$$req{args} || [ ]};

    my @argsBefore = map { ExifOxide::PerlTrace::Encode($_) } @args;
    my $membersBefore = MemberEncodings($et);
    my (@warnings, @result, $died);
    my $capture = ExifOxide::PerlTrace::StartCapture();
    {
        no strict 'refs';
        my $code = \&{$sub};
        local $SIG{'__WARN__'} = sub { push @warnings, $_[0] };
        local $_;
        my $ok = eval {
            if ($context eq 'list') {
                @result = &$code(@args);
            } elsif ($context eq 'scalar') {
                $result[0] = &$code(@args);
            } else {
                &$code(@args);
            }
            1;
        };
        $died = $@ unless $ok;
    }
    ExifOxide::PerlTrace::StopCapture();

    my %resp;
    $resp{id} = $idJson->encode($$req{id}) if exists $$req{id};
    if (defined $died) {
        $resp{die} = ExifOxide::PerlTrace::EncodeString(Relative($died));
    } elsif ($context eq 'list') {
        $resp{result} = '[' . join(',', map { ExifOxide::PerlTrace::Encode($_) } @result) . ']';
    } elsif ($context eq 'scalar') {
        $resp{result} = ExifOxide::PerlTrace::Encode($result[0]);
    }
    $resp{warnings} = JsonArray(map { ExifOxide::PerlTrace::EncodeString(Relative($_)) } @warnings);
    my @argChanges;
    for (my $i = 0; $i < @args; ++$i) {
        my $after = ExifOxide::PerlTrace::Encode($args[$i]);
        push @argChanges, qq({"index":$i,"after":$after}) if $after ne $argsBefore[$i];
    }
    $resp{args_after} = JsonArray(@argChanges);
    my $membersAfter = MemberEncodings($et);
    my %names = (%$membersBefore, %$membersAfter);
    my @memberChanges;
    foreach my $name (sort keys %names) {
        my $before = $$membersBefore{$name} // '{"absent":true}';
        my $after = $$membersAfter{$name} // '{"absent":true}';
        next if $before eq $after;
        push @memberChanges, '{"member":' . ExifOxide::PerlTrace::EncodeString($name) .
                             ',"before":' . $before . ',"after":' . $after . '}';
    }
    $resp{reader_changes} = JsonArray(@memberChanges);
    $resp{found_tags} = JsonArray(@{$$capture{found}});
    $resp{evals} = JsonArray(map { Relative($_) } @{$$capture{evals}});
    return ExifOxide::PerlTrace::JsonObject(\%resp);
}

sub JsonArray
{
    return '[' . join(',', @_) . ']';
}

sub MemberEncodings
{
    my $et = shift;
    my %enc;
    $enc{$_} = ExifOxide::PerlTrace::Encode($$et{$_}) foreach keys %$et;
    return \%enc;
}

#------------------------------------------------------------------------------
# Convert an encoded value (see "Value encoding") to a Perl value
# Inputs: 0) decoded JSON node, 1) the reader, for {"object":"Image::ExifTool"}
sub Decode
{
    my ($node, $et) = @_;
    return undef unless defined $node;
    my $type = ref $node;
    unless ($type) {
        if (B::svref_2object(\$node)->FLAGS & B::SVf_POK) {
            die "plain JSON strings must be ASCII; use {\"chars\":...} or {\"bytes\":...}\n"
                if $node =~ /[^\x00-\x7f]/;
            my $s = "$node";
            utf8::downgrade($s);
            return $s;
        }
        return 0 + $node;   # a JSON number
    }
    die "JSON true/false has no Perl equivalent\n" if $type eq 'JSON::PP::Boolean';
    die "use {\"array\":[...]} for an array value\n" if $type eq 'ARRAY';
    my @keys = sort keys %$node;
    if (@keys == 2 and exists $$node{str} and (exists $$node{iv} or exists $$node{nv})) {
        my $num = Decode({ map { $_ => $$node{$_} } grep { $_ ne 'str' } @keys }, $et);
        return Scalar::Util::dualvar($num, Decode($$node{str}, $et));
    }
    die "an encoded value must have exactly one key\n" unless @keys == 1;
    my ($key) = @keys;
    my $v = $$node{$key};
    if ($key eq 'chars') {
        my $s = "$v";
        utf8::upgrade($s);
        return $s;
    } elsif ($key eq 'bytes') {
        die "{\"bytes\":...} must be hex\n" unless $v =~ /^(?:[0-9a-fA-F]{2})*$/;
        return pack('H*', $v);
    } elsif ($key eq 'iv') {
        die "{\"iv\":...} must be a decimal integer string\n" unless $v =~ /^-?\d+$/;
        return 0 + $v;
    } elsif ($key eq 'nv') {
        return unpack('d', pack('d', $v));  # a double, even for integral values
    } elsif ($key eq 'array') {
        die "{\"array\":...} must hold a JSON array\n" unless ref $v eq 'ARRAY';
        return [ map { Decode($_, $et) } @$v ];
    } elsif ($key eq 'hash') {
        die "{\"hash\":...} must hold [key, value] pairs\n" unless ref $v eq 'ARRAY';
        my %h;
        foreach my $pair (@$v) {
            die "{\"hash\":...} must hold [key, value] pairs\n" unless ref $pair eq 'ARRAY' and @$pair == 2;
            $h{Decode($$pair[0], $et)} = Decode($$pair[1], $et);
        }
        return \%h;
    } elsif ($key eq 'scalar_ref') {
        my $s = Decode($v, $et);
        return \$s;
    } elsif ($key eq 'tag_info') {
        return FindTagInfo($v);
    } elsif ($key eq 'table') {
        return Image::ExifTool::GetTagTable($v) || die "no tag table $v\n";
    } elsif ($key eq 'code') {
        my $name = ref $v eq 'HASH' ? $$v{name} : $v;
        die "{\"code\":...} needs the name of a named sub\n" unless defined $name and $name !~ /__ANON__/;
        no strict 'refs';
        die "no sub $name\n" unless defined &{$name};
        return \&{$name};
    } elsif ($key eq 'object') {
        die "only {\"object\":\"Image::ExifTool\"} (the reader) can be passed\n" unless $v eq 'Image::ExifTool';
        return $et;
    }
    die "can't decode {\"$key\":...}\n";
}

# Find a tag's information hash: {"table":..., "id":..., "name":..., "index":...};
# index picks one of several conditional entries for the ID, and name (if
# given) must match
sub FindTagInfo
{
    my $spec = shift;
    die "{\"tag_info\":...} needs table and id\n" unless ref $spec eq 'HASH' and defined $$spec{table}
        and defined $$spec{id};
    my $table = Image::ExifTool::GetTagTable($$spec{table}) or die "no tag table $$spec{table}\n";
    my @infos = Image::ExifTool::GetTagInfoList($table, $$spec{id});
    @infos = ($infos[$$spec{index}]) if defined $$spec{index};
    @infos = grep { $_ and $$_{Name} eq $$spec{name} } @infos if defined $$spec{name};
    die "tag_info $$spec{table} $$spec{id} matches " . scalar(@infos) . " entries\n" unless @infos == 1;
    return $infos[0];
}
