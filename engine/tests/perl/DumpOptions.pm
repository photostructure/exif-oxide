#------------------------------------------------------------------------------
# File:         DumpOptions.pm
#
# Description:  Print the reader options ExifTool uses for a command line
#
# Usage:        PERL5LIB=$PROJECT_ROOT/third-party/exiftool/lib:$PROJECT_ROOT/tools/perl-differential/lib:$PROJECT_ROOT/engine/tests/perl \
#                 PERL5OPT=-MDumpOptions perl $PROJECT_ROOT/third-party/exiftool/exiftool ARGS... FILE
#
# Notes:        Wraps Image::ExifTool::ExtractInfo; the first call prints
#               $$self{OPTIONS} to stderr as one JSON object in the trace
#               recorder's value encoding (docs/guides/PERL-DIFFERENTIAL.md).
#               The expression goldens test seeds its reader with it, since
#               the trace records only the options an expression's text
#               names.
#------------------------------------------------------------------------------
package DumpOptions;

use strict;
use Image::ExifTool;
use ExifOxide::PerlTrace;

my $done;
my $orig = \&Image::ExifTool::ExtractInfo;
{
    no warnings 'redefine';
    *Image::ExifTool::ExtractInfo = sub {
        unless ($done++) {
            my $opts = $_[0]{OPTIONS};
            my @pairs = map { ExifOxide::PerlTrace::EncodeString($_) . ':' .
                              ExifOxide::PerlTrace::Encode($$opts{$_}) } sort keys %$opts;
            print STDERR '{' . join(',', @pairs) . "}\n";
        }
        goto &$orig;
    };
}

1;
