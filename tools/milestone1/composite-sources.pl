#!/usr/bin/env perl
#------------------------------------------------------------------------------
# File:         composite-sources.pl
#
# Description:  Run vendored ExifTool and record, for every Composite tag it
#               builds, which Require and Desire tags it used and their
#               family 0 groups
#
# Usage:        composite-sources.pl SOURCES.jsonl [exiftool arguments...]
#
# Notes:        Runs the vendored `exiftool` script unchanged, in this process,
#               with Image::ExifTool::FoundTag wrapped. BuildCompositeTags
#               passes FoundTag each Composite tag with the hash of tag keys
#               it used, indexed like Require/Desire/Inhibit (FoundTag then
#               runs any RawConv on them). For each Composite tag FoundTag
#               stores, one JSON line is appended to SOURCES.jsonl:
#                 {"file": FILENAME, "name": "Composite:Name",
#                  "sources": [{"key": tag name, "group": family 0 group}, ...]}
#               Inhibit entries and absent Desire tags are left out.
#               stdout and stderr are ExifTool's.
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

use Cwd qw(abs_path);
use FindBin;
use IO::Handle ();
use JSON::PP ();

my $sourcesPath = shift @ARGV or die "Usage: $0 SOURCES.jsonl [exiftool arguments...]\n";
my $script = abs_path("$FindBin::RealBin/../../third-party/exiftool/exiftool");

open(my $sources, '>>', $sourcesPath) or die "open $sourcesPath: $!";
$sources->autoflush(1);
my $json = JSON::PP->new->canonical;

unshift @INC, abs_path("$FindBin::RealBin/../../third-party/exiftool/lib");
require Image::ExifTool;

my $foundTag = \&Image::ExifTool::FoundTag;
my $compositeTable;
{
    no warnings qw(redefine prototype);
    *Image::ExifTool::FoundTag = sub {
        my ($self, $tagInfo, $value) = @_;
        $compositeTable //= Image::ExifTool::GetTagTable('Image::ExifTool::Composite');
        # BuildCompositeTags passes the hash of tag keys it used as the value
        return $foundTag->(@_) unless ref $tagInfo eq 'HASH' and ref $value eq 'HASH' and
                                      $$tagInfo{Table} and $$tagInfo{Table} eq $compositeTable;
        my $list = Sources($self, $tagInfo, $value);
        my $key = $foundTag->(@_);
        # (undef when the RawConv returned undef: no tag)
        print $sources $json->encode({ file => $$self{FILENAME},
            name => 'Composite:' . Image::ExifTool::GetTagName($key), sources => $list }), "\n"
            if defined $key;
        return $key;
    };
}

# Inputs: 0) ExifTool object, 1) Composite tag info, 2) hash of tag keys used
# Returns: array ref of { key => tag name, group => family 0 group } for each
#          Require and Desire tag present, in index order
sub Sources
{
    my ($self, $tagInfo, $used) = @_;
    my @list;
    foreach my $index (sort { $a <=> $b } keys %$used) {
        # Require and Desire indices only, not Inhibit (checked without
        # autovivifying entries in ExifTool's tag tables)
        next unless ($$tagInfo{Require} and $$tagInfo{Require}{$index}) or
                    ($$tagInfo{Desire} and $$tagInfo{Desire}{$index});
        my $sourceKey = $$used{$index};
        next unless defined $$self{VALUE}{$sourceKey};
        push @list, { key => Image::ExifTool::GetTagName($sourceKey),
                      group => $self->GetGroup($sourceKey, 0) };
    }
    return \@list;
}

$0 = $script;
my $ok = do $script;
die $@ if $@;
die "$script: $!\n" unless defined $ok;
