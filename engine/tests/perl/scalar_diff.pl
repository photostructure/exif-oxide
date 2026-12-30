#!/usr/bin/env perl
# Evaluates Perl builtins and the `exiftool` script's JSON subs for
# engine/tests/perl_differential.rs.
#
# Usage: perl scalar_diff.pl <exiftool dir>   (requests on stdin)
#
# Each request line is "<id>\t<op>\t<tokens>", the response "<id>\t<token>".
# Tokens are separated by spaces:
#   U            undef
#   I<decimal>   integer (IV or UV)
#   N<16 hex>    double, big-endian IEEE bits
#   S<hex>       byte string
#   A( ... )     array reference      H( k v ... )  hash reference
#   R( x )       scalar reference     L( ... )      list (results only)
#   D<hex>       the op died with this message (results only)
# A result's type comes from its flags: a string slot makes it S, else a
# double slot N, else an integer slot I.
use strict;
no warnings;    # ExifTool's modules run without warnings
use B;

my $exiftool_dir = shift or die "usage: $0 <exiftool dir>\n";
unshift @INC, "$exiftool_dir/lib";
require Image::ExifTool;
require Image::ExifTool::XMP;

# The JSON subs live in the `exiftool` script, which can't be loaded as a
# module: compile them from its source, with the file-scoped variables they
# read set the way `-j` sets them.
my ($json, $binaryOutput, $altEnc, $joinLists, $listSep, $showTagID, $noBinary, $html, $isBinary);
my %jsonChar;
{
    open my $fh, '<', "$exiftool_dir/exiftool" or die "open exiftool: $!";
    local $/;
    my $src = <$fh>;
    my ($chars) = $src =~ /^(my %jsonChar = .*?;)$/m or die "no %jsonChar";
    $chars =~ s/^my //;
    eval $chars;
    die $@ if $@;
    for my $name (qw(EscapeJSON FormatJSON ConvertBinary)) {
        my ($code) = $src =~ /^(sub \Q$name\E\([^)]*\)\n\{\n.*?^\})$/ms or die "no sub $name";
        $code =~ s/\bOrderedKeys\(/Image::ExifTool::OrderedKeys(/g;
        eval "no warnings; $code";
        die "$name: $@" if $@;
    }
}

# Set the variables that json.rs's BinaryOutput stands for, by its position there.
sub binary_output {
    my ($mode) = @_;
    ($json, $binaryOutput, $noBinary) =
        @{([1, undef, undef], [0, 1, undef], [1, 0, undef], [1, undef, 1])[$mode]};
}

sub decode_tokens {
    my ($tokens) = @_;
    my $t = shift @$tokens;
    return undef if $t eq 'U';
    return 0 + substr($t, 1) if $t =~ /^I/;
    return unpack('d>', pack('H16', substr($t, 1))) if $t =~ /^N/;
    return pack('H*', substr($t, 1)) if $t =~ /^S/;
    if ($t eq 'A(' or $t eq 'L(') {
        my @a;
        push @a, decode_tokens($tokens) while $tokens->[0] ne ')';
        shift @$tokens;
        return \@a;
    }
    if ($t eq 'H(') {
        my %h;
        while ($tokens->[0] ne ')') {
            my $k = decode_tokens($tokens);
            $h{$k} = decode_tokens($tokens);
        }
        shift @$tokens;
        return \%h;
    }
    if ($t eq 'R(') {
        my $v = decode_tokens($tokens);
        shift @$tokens;
        return \$v;
    }
    die "bad token $t";
}

sub enc {
    my $v = \$_[0];
    return 'U' unless defined $$v;
    if (ref $$v eq 'ARRAY') { return join ' ', 'A(', (map { enc($_) } @{$$v}), ')' }
    if (ref $$v eq 'HASH') {
        my $h = $$v;
        return join ' ', 'H(', (map { ('S' . unpack('H*', $_), enc($$h{$_})) } sort keys %$h), ')';
    }
    if (ref $$v eq 'SCALAR') { return join ' ', 'R(', enc(${$$v}), ')' }
    my $f = B::svref_2object($v)->FLAGS;
    return 'S' . unpack('H*', $$v) if $f & B::SVf_POK;
    return 'N' . unpack('H*', pack('d>', $$v)) if $f & B::SVf_NOK;
    return 'I' . "$$v" if $f & B::SVf_IOK;
    return 'U';
}

sub list { return [ 'LIST', @_ ] }

sub json_out {
    my ($val, $quote, $sep) = @_;
    ($joinLists, $listSep) = defined $sep ? (1, $sep) : (undef, ', ');
    my $buf = '';
    open my $fp, '>', \$buf or die;
    FormatJSON($fp, $val, '', $quote);
    close $fp;
    return $buf;
}

# Each op gets fresh copies of its decoded arguments in @_.
my %ops = (
    str      => sub { "$_[0]" },
    truth    => sub { $_[0] ? 1 : 0 },
    nv       => sub { unpack 'd', pack 'd', $_[0] },
    iv       => sub { unpack 'q', pack 'q', $_[0] },
    uv       => sub { unpack 'Q', pack 'Q', $_[0] },
    add      => sub { $_[0] + $_[1] },
    sub      => sub { $_[0] - $_[1] },
    mul      => sub { $_[0] * $_[1] },
    div      => sub { $_[0] / $_[1] },
    mod      => sub { $_[0] % $_[1] },
    pow      => sub { $_[0] ** $_[1] },
    neg      => sub { -$_[0] },
    int      => sub { int $_[0] },
    abs      => sub { abs $_[0] },
    band     => sub { $_[0] & $_[1] },
    bor      => sub { $_[0] | $_[1] },
    bxor     => sub { $_[0] ^ $_[1] },
    bnot     => sub { ~$_[0] },
    shl      => sub { $_[0] << $_[1] },
    shr      => sub { $_[0] >> $_[1] },
    num_eq   => sub { $_[0] == $_[1] },
    num_lt   => sub { $_[0] < $_[1] },
    num_gt   => sub { $_[0] > $_[1] },
    num_cmp  => sub { $_[0] <=> $_[1] },
    str_cmp  => sub { $_[0] cmp $_[1] },
    str_eq   => sub { $_[0] eq $_[1] },
    concat   => sub { $_[0] . $_[1] },
    repeat   => sub { $_[0] x $_[1] },
    sprintf  => sub { my $f = shift; sprintf $f, @_ },
    pack     => sub { my $t = shift; pack $t, @_ },
    unpack   => sub { list(unpack $_[0], $_[1]) },
    unpack_scalar => sub { scalar unpack $_[0], $_[1] },
    substr2  => sub { substr $_[0], $_[1] },
    substr3  => sub { substr $_[0], $_[1], $_[2] },
    length   => sub { length $_[0] },
    index2   => sub { index $_[0], $_[1] },
    index3   => sub { index $_[0], $_[1], $_[2] },
    join     => sub { my $s = shift; join $s, @_ },
    split_lit => sub { my $p = quotemeta $_[0]; list(split /$p/, $_[1], $_[2]) },
    split_awk => sub { list(split ' ', $_[0], $_[1]) },
    uc       => sub { uc $_[0] },
    lc       => sub { lc $_[0] },
    ucfirst  => sub { ucfirst $_[0] },
    ord      => sub { ord $_[0] },
    chr      => sub { chr $_[0] },
    hex      => sub { hex $_[0] },
    exp      => sub { exp $_[0] },
    log      => sub { log $_[0] },
    sqrt     => sub { sqrt $_[0] },
    sin      => sub { sin $_[0] },
    cos      => sub { cos $_[0] },
    atan2    => sub { atan2 $_[0], $_[1] },
    defined  => sub { defined $_[0] },
    reverse_list   => sub { list(reverse @_) },
    reverse_scalar => sub { scalar reverse @_ },
    sort     => sub { list(sort @_) },
    escape_json => sub { binary_output($_[2]); '' . EscapeJSON($_[0], $_[1]) },
    format_json => sub { binary_output($_[3]); json_out($_[0], $_[1], $_[2]) },
    convert_binary => sub { binary_output($_[1]); my $v = ConvertBinary($_[0]); list($v, $_[0]) },
    fix_utf8 => sub { my $s = "$_[0]"; my $r = Image::ExifTool::XMP::FixUTF8(\$s); list($s, $r ? 1 : 0) },
);

$| = 1;
while (my $line = <STDIN>) {
    chomp $line;
    my ($id, $op, $tokens) = split /\t/, $line, 3;
    my @tokens = split / /, $tokens // '';
    my @args;
    push @args, decode_tokens(\@tokens) while @tokens;
    my $code = $ops{$op} or die "unknown op $op";
    my $r = eval { $code->(@args) };
    my $out;
    if ($@) {
        # ExifTool's CleanWarning keeps the text before " at FILE line N"
        (my $msg = $@) =~ s/ at \S+ line \d+.*\z//s;
        $out = 'D' . unpack('H*', $msg);
    } elsif (ref $r eq 'ARRAY' and @$r and $$r[0] eq 'LIST') {
        shift @$r;
        $out = join ' ', 'L(', (map { enc($_) } @$r), ')';
    } else {
        $out = enc($r);
    }
    print "$id\t$out\n";
}
