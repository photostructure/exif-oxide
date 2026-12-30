#!/usr/bin/env perl
#------------------------------------------------------------------------------
# File:         record-trace.pl
#
# Description:  Run vendored ExifTool through a staged, patched copy and record
#               every evaluated table expression and conversion as JSONL
#
# Usage:        record-trace.pl TRACE.jsonl [exiftool arguments...]
#
# Notes:        ExifTool's stdout, stderr and exit status pass through
#               unchanged. The run uses PERL_HASH_SEED=0 and
#               PERL_PERTURB_KEYS=0 so the record order is reproducible.
#               See docs/guides/PERL-DIFFERENTIAL.md.
#------------------------------------------------------------------------------

use strict;
use warnings;

use FindBin;
use lib "$FindBin::RealBin/lib";

use Cwd qw(abs_path);
use File::Spec;
use ExifOxide::StageExifTool;

my $trace = shift;
die "Usage: $0 TRACE.jsonl [exiftool arguments...]\n" unless defined $trace and @ARGV;

my $vendored = abs_path("$FindBin::RealBin/../../third-party/exiftool");
my $staged = ExifOxide::StageExifTool::SharedCopy($vendored);

$ENV{EXIF_OXIDE_PERL_TRACE} = File::Spec->rel2abs($trace);
$ENV{PERL_HASH_SEED} = 0;
$ENV{PERL_PERTURB_KEYS} = 0;
system($^X, "$staged/exiftool", @ARGV);
die "Can't run $^X: $!\n" if $? == -1;
die 'ExifTool died with signal ' . ($? & 127) . "\n" if $? & 127;
exit($? >> 8);
