#!/usr/bin/env perl
#------------------------------------------------------------------------------
# File:         record-trace-release.pl
#
# Description:  tools/perl-differential/record-trace.pl for another ExifTool
#               release: stage and trace the ExifTool tree in $EXIFTOOL_DIR
#               (an unpacked release, such as `git -C ~/src/exiftool archive
#               13.60 | tar -x -C DIR`) instead of the vendored copy
#
# Usage:        EXIFTOOL_DIR=DIR record-trace-release.pl TRACE.jsonl [exiftool arguments...]
#------------------------------------------------------------------------------

use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/../../../tools/perl-differential/lib";

use File::Spec;
use ExifOxide::StageExifTool;

my $trace = shift;
my $source = $ENV{EXIFTOOL_DIR};
die "Usage: EXIFTOOL_DIR=DIR $0 TRACE.jsonl [exiftool arguments...]\n"
    unless defined $trace and defined $source and @ARGV;

my $staged = ExifOxide::StageExifTool::SharedCopy($source);

$ENV{EXIF_OXIDE_PERL_TRACE} = File::Spec->rel2abs($trace);
$ENV{PERL_HASH_SEED} = 0;
$ENV{PERL_PERTURB_KEYS} = 0;
system($^X, "$staged/exiftool", @ARGV);
die "Can't run $^X: $!\n" if $? == -1;
die 'ExifTool died with signal ' . ($? & 127) . "\n" if $? & 127;
exit($? >> 8);
