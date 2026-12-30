#!/usr/bin/env perl
# Perl's answers for engine/tests/regex_differential.rs: runs one regex
# operation per request and prints the result in the format the Rust test
# builds from crate::regex.
#
# Request (one line, tab-separated): op flags hex(pattern) hex(replacement)
# replkind limit awk hex(subject), where op is match, qr, subst or split,
# flags may hold g, i, m, s, x, and replacement/replkind/limit are "-" when
# absent.
#
# Response: for match/qr/subst, "N" (no match) or each match as
# "start,end;g1start,g1end;..." ("u" for a group that did not take part),
# joined by "|" for //g (at most 1000); a subst whose replacement is a
# template or literal adds "=>" and the hex result. For split,
# "S" followed by ",hex(field)" or ",u" per field. "E" and the hex message if
# the pattern does not compile.
use strict;
no warnings;    # ExifTool's modules run without warnings

$| = 1;
my %compiled;
while (my $line = <STDIN>) {
    chomp $line;
    my ($op, $flags, $phex, $rhex, $replkind, $limit, $awk, $shex) = split /\t/, $line, -1;
    my $pat = pack 'H*', $phex;
    my $s = pack 'H*', $shex;
    my $qf = join '', grep { /[imsx]/ } split //, $flags;
    my $re = $compiled{"$qf/$pat"} //= eval "qr/\$pat/$qf";
    unless ($re) {
        print 'E', unpack('H*', $@), "\n";
        next;
    }
    my $global = $flags =~ /g/;
    $limit = $limit =~ /^-?\d+$/ ? $limit : 0;
    if ($op eq 'split') {
        my @x;
        if ($awk) { @x = split(' ', $s, $limit) }
        elsif ($pat eq '') { @x = split(//, $s, $limit) }
        elsif ($pat eq '^' and $flags !~ /m/) { @x = split(/^/, $s, $limit) }
        else { @x = split($re, $s, $limit) }
        print 'S', join('', map { defined $_ ? ',' . unpack('H*', $_) : ',u' } @x), "\n";
        next;
    }
    my @r;
    my $one = sub {
        my $r = "$-[0],$+[0]";
        $r .= defined $-[$_] ? ";$-[$_],$+[$_]" : ';u' for 1 .. $#+;
        $r;
    };
    my $copy = $s;
    if ($global) {
        while ($copy =~ /$re/g) {
            push @r, $one->();
            last if @r >= 1000;
        }
    } elsif ($copy =~ /$re/) {
        push @r, $one->();
    }
    my $res = @r ? join('|', @r) : 'N';
    if ($op eq 'subst' and ($replkind eq 'template' or $replkind eq 'literal')) {
        my $repl = pack 'H*', $rhex;
        my $g = $global ? 'g' : '';
        my $code = $replkind eq 'literal'
            ? "sub { my (\$s, \$re) = \@_; \$s =~ s{\$re}'$repl'$g; \$s }"
            : "sub { my (\$s, \$re) = \@_; \$s =~ s{\$re}{$repl}$g; \$s }";
        my $sub = eval $code or die "$code: $@";
        $res .= '=>' . unpack('H*', $sub->($s, $re));
    }
    print "$res\n";
}
