#------------------------------------------------------------------------------
# File:         Router.pm
#
# Description:  Get the binary's raw answers to every request in forward and
#               reverse order, and the answers a caller publishes for them
#
# Notes:        Publishes as the router in tests/engine_replay.rs does
#               (route_stay_open): a native answer as is, and an Unsupported
#               one replaced by vendored ExifTool's answer to the same
#               command, stdout and stderr both.
#------------------------------------------------------------------------------
package Milestone1::Router;

use strict;
use warnings;

use Exporter qw(import);

use Milestone1 qw(IsUnsupported);
use Milestone1::Expected qw($VENDORED);
use Milestone1::StayOpen;

our @EXPORT_OK = qw(AnswerBothOrders);

#------------------------------------------------------------------------------
# Send every request to one process of the binary, forward then reverse, and
# replay each order's Unsupported answers on an ExifTool process of its own
# Inputs: 0) array ref: the binary's command, 1) array ref of { argv },
#         2) directory for the processes' stderr files
# Returns: { forward => { raw, published }, reverse => { raw, published },
#          exit_status }; each raw and published is an array ref of
#          responses, in the order of the requests given in both orders
sub AnswerBothOrders
{
    my ($command, $requests, $dir) = @_;
    my @backward = reverse @$requests;
    my $process = Milestone1::StayOpen->new($command, "$dir/stderr.log");
    my @forward = map { $process->Run($$_{argv}) } @$requests;
    my @reverse = map { $process->Run($$_{argv}) } @backward;
    my $exitStatus = $process->Close;
    return {
        forward => { raw => \@forward,
                     published => [ Publish($requests, \@forward, "$dir/replay-forward.stderr") ] },
        reverse => { raw => [ reverse @reverse ],
                     published => [ reverse Publish(\@backward, \@reverse, "$dir/replay-reverse.stderr") ] },
        exit_status => $exitStatus,
    };
}

# Inputs: 0) requests in the order sent, 1) the binary's response to each,
#         2) file for ExifTool's stderr
# Returns: the published response to each request
sub Publish
{
    my ($requests, $responses, $stderrPath) = @_;
    my $perl = Milestone1::StayOpen->new([ $^X, "$VENDORED/exiftool" ], $stderrPath);
    my @published = map {
        IsUnsupported($$responses[$_]{stdout}) ? $perl->Run($$requests[$_]{argv}) : $$responses[$_]
    } 0 .. $#$requests;
    $perl->Close;
    return @published;
}

1;
