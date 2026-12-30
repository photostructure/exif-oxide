#!/usr/bin/env perl
#
# Check engine/data/tables/*.json against Perl: load the slice the way the
# extractor does (Slice::load), parse each file with JSON::PP, and compare every
# package variable, hash key, array element, scalar and reference with what
# Perl holds. Exits non-zero on the first difference; on success prints entry
# counts per tag table.
#
# Usage: perl engine/extract/validate_tables.pl [data dir]
#
# This script shares only Slice.pm with extract_tables.pl. It reads the JSON
# with JSON::PP and walks Perl's data with its own code, so a defect in the
# emitter shows up as a difference here.

use strict;
use warnings;
use feature 'say';
use FindBin qw($Bin);
use lib $Bin;
use B ();
use JSON::PP ();
use Scalar::Util qw(refaddr reftype blessed);
use Sub::Util    qw(subname);
use builtin      qw(created_as_number created_as_string);
no warnings 'experimental::builtin';
no warnings 'once';
use Slice;

my $data_dir = shift // "$Bin/../data/tables";
my $calls    = Slice::load();
my $lib      = $Slice::EXIFTOOL_LIB;
my %special  = %Image::ExifTool::specialTags;

# Read every file.
my ( %doc, %shared_json, %shared_file );
for my $pkg (@Slice::PACKAGES) {
    ( my $base = $pkg ) =~ s/::/-/g;
    my $file = "$data_dir/$base.json";
    open my $fh, '<:raw', $file or die "$file: $!\n";
    my $text = do { local $/; <$fh> };
    my $d = JSON::PP->new->decode($text);
    $doc{$pkg} = $d;
    my @want = qw(exiftool_version format hash_key_order load_time_calls package shared vars);
    my @have = sort keys %$d;
    "@have" eq "@want" or fail("$file: top-level keys are (@have), expected (@want)");
    $d->{package} eq $pkg or fail("$file: package is $d->{package}");
    $d->{format} == 1     or fail("$file: format $d->{format}");
    $d->{exiftool_version} eq $Image::ExifTool::VERSION
      or fail("$file: exiftool_version $d->{exiftool_version}, loaded $Image::ExifTool::VERSION");
    my $want_calls = JSON::PP->new->canonical->encode( $calls->{$pkg} // [] );
    my $got_calls  = JSON::PP->new->canonical->encode( $d->{load_time_calls} );
    $want_calls eq $got_calls or fail("$file: load_time_calls $got_calls, Perl made $want_calls");
    for my $id ( keys %{ $d->{shared} } ) {
        owner($id) eq $pkg or fail("$file: shared value $id belongs to package " . owner($id));
        $shared_json{$id} = $d->{shared}{$id};
        $shared_file{$id} = $file;
    }
}

# Every package variable and captured file-scope lexical, independently
# enumerated.
my %lexicals = find_lexicals();    # "my %Pkg::name" => container ref
my %var_addr;                      # variable id => address of its container
my %json_var;
for my $pkg (@Slice::PACKAGES) {
    my @perl = perl_vars($pkg);
    my @json = sort keys %{ $doc{$pkg}{vars} };
    my @names = map { $_->[0] } @perl;
    "@names" eq "@json" or fail( "$pkg: variables differ\n  Perl: @names\n  JSON: @json" );
    for (@perl) { $var_addr{ $_->[0] } = refaddr $_->[1]; $json_var{ $_->[0] } = $doc{$pkg}{vars}{ $_->[0] } }
}
my %addr_var = reverse %var_addr;

# Compare.
my ( %id_addr, %addr_id, %inline_seen, %anon_loc_addr, %anon_addr_loc, %shared_checked );
for my $pkg (@Slice::PACKAGES) {
    for my $v ( perl_vars($pkg) ) {
        my ( $name, $ref ) = @$v;
        if ( $name =~ /^(?:my )?\$/ ) { compare_slot( $ref, $json_var{$name}, $name ) }
        else                  { compare_container( $ref, $json_var{$name}, $name ) }
    }
}
for my $id ( sort keys %shared_json ) {
    $shared_checked{$id} or fail("$shared_file{$id}: shared value $id is never referenced");
}

# Counts per tag table: a package hash holding at least one %specialTags key,
# other than %specialTags itself and XMP structure definitions (a key that
# %Image::ExifTool::XMP::specialStruct lists and %specialTags does not).
my %struct_only = map { $_ => 1 } grep { !$special{$_} } keys %Image::ExifTool::XMP::specialStruct;
my ( $tables, $entries, $infos, $variant_lists ) = ( 0, 0, 0, 0 );
for my $pkg (@Slice::PACKAGES) {
    for my $v ( perl_vars($pkg) ) {
        my ( $name, $ref ) = @$v;
        next unless $name =~ /^%/ and $name ne '%Image::ExifTool::specialTags';
        next unless grep { $special{$_} } keys %$ref;
        next if grep { $struct_only{$_} } keys %$ref;
        my @tags = grep { !$special{$_} } keys %$ref;
        my ( $n_info, $n_lists ) = ( 0, 0 );
        for (@tags) {
            my $e = $ref->{$_};
            if ( ref $e eq 'ARRAY' ) { $n_lists++; $n_info += @$e }
            else                     { $n_info++ }
        }
        printf "%-55s %4d entries %4d tag infos %3d variant lists\n", substr( $name, 1 ), scalar(@tags), $n_info, $n_lists;
        $tables++;
        $entries       += @tags;
        $infos         += $n_info;
        $variant_lists += $n_lists;
    }
}
say "OK: $tables tag tables, $entries entries, $infos tag infos, $variant_lists variant lists; "
  . scalar( keys %json_var ) . ' variables and ' . scalar( keys %shared_json ) . ' shared values match Perl';
exit 0;

#------------------------------------------------------------------------------

sub fail { die "MISMATCH: $_[0]\n" }

sub owner {
    my $id = shift;
    my ($var) = $id =~ /^(?:my )?[%\@\$]([\w:]+?)(?:[{\[]|$)/ or fail("bad id $id");
    my @parts = split /::/, $var;
    pop @parts;
    return join '::', @parts;
}

sub perl_vars {
    my $pkg = shift;
    no strict 'refs';
    my $stash = \%{"${pkg}::"};
    my @out;
    for my $name ( sort keys %$stash ) {
        next if $name =~ /::$/;
        my $glob = $stash->{$name};
        next unless ref \$glob eq 'GLOB';
        my $full = "${pkg}::$name";
        my $h = *{$glob}{HASH};
        my $a = *{$glob}{ARRAY};
        my $s = *{$glob}{SCALAR};
        push @out, [ "%$full",  $h ] if $h and %$h and not $Slice::EXCLUDED{"%$full"};
        push @out, [ "\@$full", $a ] if $a and @$a and not $Slice::EXCLUDED{"\@$full"};
        push @out, [ "\$$full", $s ] if defined $$s and not $Slice::EXCLUDED{"\$$full"};
    }
    push @out, map { [ $_, $lexicals{$_} ] } grep { owner($_) eq $pkg } keys %lexicals;
    return sort { $a->[0] cmp $b->[0] } @out;
}

# File-scope lexicals that subs close over: from every named sub compiled in
# a slice package, and every anonymous sub reachable from the dumped data,
# until no new lexical appears. A pad name flagged PADNAMEf_OUTER is a
# variable from an enclosing scope; its pad slot holds that variable.
sub find_lexicals {
    my ( %found, @subs, %sub_seen, %scan_seen );
    for my $pkg (@Slice::PACKAGES) {
        no strict 'refs';
        for my $glob ( values %{"${pkg}::"} ) {
            next unless ref \$glob eq 'GLOB';
            push @subs, anon_subs_in( $_, \%scan_seen ) for grep { defined } *{$glob}{HASH}, *{$glob}{ARRAY}, *{$glob}{SCALAR};
            next unless defined *{$glob}{CODE};
            my $code = *{$glob}{CODE};
            my $cv   = B::svref_2object($code);
            # (a constant sub that Perl has inlined has no package)
            push @subs, $code if not $cv->XSUB and $cv->STASH->NAME eq $pkg and defined &$code;
        }
    }
    while ( my $code = shift @subs ) {
        next if $sub_seen{ refaddr $code }++;
        my $cv = B::svref_2object($code);
        next if $cv->XSUB;
        my $pkg = $cv->STASH->NAME;
        my ( $names, $pad ) = ( $cv->PADLIST->ARRAY )[ 0, 1 ];
        my @values = $pad->ARRAY;
        my $i = 0;
        for my $pn ( $names->ARRAY ) {
            my $slot = $i++;
            next unless $slot and $pn->can('PVX') and defined $pn->PVX;
            next unless $pn->FLAGS & B::PADNAMEf_OUTER() and $pn->PVX =~ /^([%\@\$])(\w+)$/;
            my $ref = $values[$slot]->object_2svref;
            my $id  = "my $1${pkg}::$2";
            next unless $1 eq '%' ? %$ref : $1 eq '@' ? @$ref : defined $$ref;
            fail("two lexicals are named $id") if $found{$id} and refaddr $found{$id} != refaddr $ref;
            next if $found{$id} or $Slice::EXCLUDED{$id};
            $found{$id} = $ref;
            push @subs, anon_subs_in( $ref, \%scan_seen );
        }
    }
    return %found;
}

# Anonymous subs reachable from a container not already scanned.
sub anon_subs_in {
    my ( $start, $seen ) = @_;
    my @todo = ($start);
    my @subs;
    while (@todo) {
        my $v = shift @todo;
        next unless ref $v and !( blessed $v and ref $v eq 'Regexp' );
        next if $seen->{ refaddr $v }++;
        my $t = reftype $v;
        if    ( $t eq 'CODE' )  { push @subs, $v if subname($v) =~ /::__ANON__$/ }
        elsif ( $t eq 'HASH' )  { push @todo, values %$v }
        elsif ( $t eq 'ARRAY' ) { push @todo, @$v }
        elsif ( $t eq 'SCALAR' or $t eq 'REF' ) { push @todo, $$v }
    }
    return @subs;
}

# A JSON object that encodes a special value: exactly one key, starting with
# a single "@".
sub special_tag {
    my $j = shift;
    return undef unless ref $j eq 'HASH';
    my @k = keys %$j;
    return undef unless @k == 1 and $k[0] =~ /^\@(?!\@)/;
    return $k[0];
}

sub compare_container {
    my ( $ref, $j, $path ) = @_;
    my $type = reftype $ref;
    if ( $type eq 'HASH' ) {
        ref $j eq 'HASH' and !defined special_tag($j) or fail("$path: Perl hash, JSON " . describe($j));
        my %jk;
        for my $k ( keys %$j ) {
            ( my $pk = $k ) =~ s/^\@\@/\@/;
            $k =~ /^\@(?!\@)/ and fail("$path: unescaped key $k");
            $jk{$pk} = $j->{$k};
        }
        my @pk = sort keys %$ref;
        my @jk = sort keys %jk;
        join( "\0", @pk ) eq join( "\0", @jk )
          or fail( "$path: keys differ\n  Perl: @pk\n  JSON: @jk" );
        compare_slot( \$ref->{$_}, $jk{$_}, "$path\{$_}" ) for @pk;
    }
    elsif ( $type eq 'ARRAY' ) {
        ref $j eq 'ARRAY' or fail("$path: Perl array, JSON " . describe($j));
        @$ref == @$j or fail( "$path: Perl array has " . @$ref . " elements, JSON " . @$j );
        compare_slot( \$ref->[$_], $j->[$_], "$path\[$_]" ) for 0 .. $#$ref;
    }
    elsif ( $type eq 'SCALAR' or $type eq 'REF' ) {
        ( special_tag($j) // '' ) eq '@scalar_ref' or fail("$path: Perl scalar ref, JSON " . describe($j));
        compare_slot( $ref, $j->{'@scalar_ref'}, "$path\${}" );
    }
    else { fail("$path: unhandled container type $type") }
}

sub compare_slot {
    my ( $slot, $j, $path ) = @_;
    my $v = $$slot;
    if ( !defined $v ) {
        defined $j and fail("$path: Perl undef, JSON " . describe($j));
        return;
    }
    if ( !ref $v ) {
        if ( ref \$v eq 'GLOB' ) {
            ( special_tag($j) // '' ) eq '@glob' and $j->{'@glob'} eq "$v" or fail("$path: Perl glob $v, JSON " . describe($j));
            return;
        }
        if ( created_as_number($v) ) {
            defined $j and !ref $j and created_as_number($j) or fail("$path: Perl number $v, JSON " . describe($j));
            my $perl_int = ( B::svref_2object($slot)->FLAGS & B::SVf_IOK() ) ? 1 : 0;
            my $json_int = ( B::svref_2object( \$j )->FLAGS & B::SVf_IOK() ) ? 1 : 0;
            $perl_int == $json_int or fail("$path: Perl " . ( $perl_int ? 'integer' : 'float' ) . " $v, JSON $j");
            $v == $j or fail("$path: Perl $v, JSON $j");
            return;
        }
        my $want_utf8 = utf8::is_utf8($v) ? 1 : 0;
        my $js;
        if ( ( special_tag($j) // '' ) eq '@utf8' ) { $js = $j->{'@utf8'}; $want_utf8 or fail("$path: JSON marks a byte string as UTF-8") }
        else {
            defined $j and !ref $j and created_as_string($j) or fail("$path: Perl string, JSON " . describe($j));
            $want_utf8 and fail("$path: Perl string has the UTF-8 flag, JSON does not mark it");
            $js = $j;
            $js =~ /[^\x00-\xff]/ and fail("$path: byte string in JSON has a code point above 0xff");
        }
        $v eq $js or fail( "$path: Perl " . JSON::PP->new->ascii->allow_nonref->encode($v) . ", JSON " . JSON::PP->new->ascii->allow_nonref->encode($js) );
        return;
    }
    if ( blessed $v and ref $v eq 'Regexp' ) {
        ( special_tag($j) // '' ) eq '@regexp' or fail("$path: Perl qr//, JSON " . describe($j));
        my ( $pat, $mods ) = @{ $j->{'@regexp'} };
        "$v" eq "(?^$mods:$pat)" or fail("$path: Perl $v, JSON (?^$mods:$pat)");
        return;
    }
    blessed $v and fail( "$path: blessed " . ref $v );
    my $type = reftype $v;
    my $addr = refaddr $v;
    if ( $type eq 'GLOB' ) {
        ( special_tag($j) // '' ) eq '@glob_ref' and $j->{'@glob_ref'} eq "" . *{$v}
          or fail( "$path: Perl reference to glob " . *{$v} . ", JSON " . describe($j) );
        return;
    }
    if ( $type eq 'CODE' ) {
        my $tag = special_tag($j) // fail("$path: Perl code ref, JSON " . describe($j));
        my $name = subname($v);
        if ( $tag eq '@sub' ) {
            no strict 'refs';
            refaddr( \&{ $j->{'@sub'} } ) == $addr or fail("$path: JSON names sub $j->{'@sub'}, Perl holds $name");
        }
        elsif ( $tag eq '@anon_sub' ) {
            $name =~ /::__ANON__$/ or fail("$path: JSON says anonymous, Perl sub is $name");
            my $loc = $j->{'@anon_sub'};
            my ( $file, $line ) = $loc =~ /^(.+):(\d+)$/ or fail("$path: bad location $loc");
            B::svref_2object($v)->FILE eq "$lib/$file" or fail("$path: sub is in " . B::svref_2object($v)->FILE . ", JSON says $file");
            my $first = lowest_statement_line($v) // fail("$path: anonymous sub has no statements");
            $line == $first or fail("$path: JSON gives line $line, the sub's lowest statement line is $first");
            ( $anon_loc_addr{$loc} //= $addr ) == $addr or fail("$path: location $loc names two code objects");
            ( $anon_addr_loc{$addr} //= $loc ) eq $loc or fail("$path: one code object has two locations, $anon_addr_loc{$addr} and $loc");
        }
        else { fail("$path: Perl code ref, JSON $tag") }
        return;
    }
    my $tag = special_tag($j) // '';
    if ( my $var = $addr_var{$addr} ) {
        $tag eq '@ref' and $j->{'@ref'} eq $var or fail("$path: Perl refers to $var, JSON " . describe($j));
        return;
    }
    if ( $tag eq '@ref' ) {
        my $id = $j->{'@ref'};
        exists $shared_json{$id} or fail("$path: \@ref $id is neither a variable nor a shared value");
        ( $id_addr{$id} //= $addr ) == $addr or fail("$path: \@ref $id stands for two Perl references");
        ( $addr_id{$addr} //= $id ) eq $id or fail("$path: one Perl reference has two ids, $addr_id{$addr} and $id");
        $inline_seen{$addr} and fail("$path: value also written inline at $inline_seen{$addr}");
        return if $shared_checked{$id}++;
        compare_container( $v, $shared_json{$id}, $id );
        return;
    }
    $addr_id{$addr} and fail("$path: written inline, but also shared as $addr_id{$addr}");
    $inline_seen{$addr} and fail("$path: Perl reference also written inline at $inline_seen{$addr}; its identity is lost");
    $inline_seen{$addr} = $path;
    compare_container( $v, $j, $path );
}

# The smallest line number of any statement (COP) on the sub's main
# execution path.
sub lowest_statement_line {
    my $cv = B::svref_2object(shift);
    my ( $min, %seen );
    for ( my $op = $cv->START ; $$op and !$seen{$$op}++ ; $op = $op->next ) {
        next unless ref $op eq 'B::COP';
        $min = $op->line if !defined $min or $op->line < $min;
    }
    return $min;
}

sub describe {
    my $j = shift;
    return 'null' unless defined $j;
    return JSON::PP->new->ascii->canonical->allow_nonref->encode($j) if !ref $j or length( JSON::PP->new->canonical->allow_nonref->encode($j) ) < 200;
    return ref($j) . ' value';
}
