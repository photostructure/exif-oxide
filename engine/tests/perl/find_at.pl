#!/usr/bin/env perl
# Answers crate::regex::find_at with Perl's own regex engine, the ground
# truth the engine's unit tests compare the PCRE2 matches against.
#
# One request per line on stdin: hex(pattern) flags hex(subject) pos
# (flags may be empty, so a request can hold two adjacent spaces).
# One response per line on stdout:
#   -                              no match
#   start end g1 g2 ...            a match; each group is "start,end" or "-"
#   E hex(message)                 the pattern did not compile ($@)
use strict;
use warnings;

$| = 1;
my %compiled;
while (my $line = <STDIN>) {
    chomp $line;
    my ($p, $f, $s, $pos) = split / /, $line, -1;
    $p = pack 'H*', $p;
    $s = pack 'H*', $s;
    my $re = $compiled{"$f/$p"};
    unless ($re) {
        $re = eval { length $f ? qr/(?$f)$p/ : qr/$p/ };
        unless ($re) {
            print 'E ', unpack('H*', $@), "\n";
            next;
        }
        $compiled{"$f/$p"} = $re;
    }
    pos($s) = $pos;
    if ($s =~ /$re/g) {
        my @groups = map { defined $-[$_] ? "$-[$_],$+[$_]" : '-' } 1 .. $#+;
        print join(' ', $-[0], $+[0], @groups), "\n";
    } else {
        print "-\n";
    }
}
