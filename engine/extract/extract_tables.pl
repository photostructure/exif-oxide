#!/usr/bin/env perl
#
# Dump ExifTool's tag tables, as Perl holds them after loading the slice's
# modules, to one JSON file per package under engine/data/tables/.
#
# Usage: perl engine/extract/extract_tables.pl [output dir]
#
# What is dumped: every non-empty package hash and array, and every defined
# package scalar, in each package of @Slice::PACKAGES, after
# Slice::load() has required the slice's modules (so module init code such as
# MakerNotes.pm's loop over @Image::ExifTool::MakerNotes::Main has run). Also
# every file-scope lexical (`my %formatSize` in ExifTool.pm) that a named sub
# of those packages, or an anonymous sub in the dumped data, closes over, read
# from the sub's pad; its id is "my " plus the sigil, the package the sub was
# compiled in, and the name ("my %Image::ExifTool::formatSize").
# GetTagTable() has not run on any table: the defaults it fills in (TABLE_NAME,
# GROUPS, Name, TagID, Table, expanded Flags) belong to the engine's port.
#
# Encoding (engine/src/tables/data.rs decodes it):
#   undef -> null; integer -> JSON integer; float -> JSON number with "." or
#   "e"; byte string -> JSON string whose code points are the bytes; string
#   with Perl's UTF-8 flag -> {"@utf8": string}; array ref -> JSON array; hash
#   ref -> JSON object (a key starting with "@" gets one more "@"); code ref ->
#   {"@sub": "Package::Name"} or {"@anon_sub": "Image/ExifTool/X.pm:LINE"}
#   (LINE is the line of the sub's first statement); a reference to a package
#   variable or to a hash/array reached more than once -> {"@ref": ID}, where
#   ID is the variable ("%Image::ExifTool::Canon::Main") or the path of the
#   first place the traversal reached it ("%Image::ExifTool::Canon::Main{4}{PrintConv}")
#   and the value is in the owning package's "shared" object; scalar ref ->
#   {"@scalar_ref": value}; qr// -> {"@regexp": [pattern, flags]}; glob ->
#   {"@glob": "*main::NAME"}; glob ref -> {"@glob_ref": "*main::NAME"}. A scalar is a number when
#   builtin::created_as_number says so, an integer when Perl holds it as one
#   (IOK). Hash keys are written as their characters (Perl matches keys by
#   characters, not by the UTF-8 flag).
# Hash key order is not defined by Perl, so keys are sorted by code point.
#
# Each file also records "load_time_calls" (Slice.pm's @LOAD_TIME_SUBS calls
# the module made while loading), and leaves out %Slice::EXCLUDED variables.

use strict;
use warnings;
use feature 'say';
use FindBin qw($Bin);
use lib $Bin;
use B ();
use Scalar::Util qw(refaddr reftype blessed);
use builtin      qw(created_as_number);
no warnings 'experimental::builtin';
use Slice;

my $out_dir = shift // "$Bin/../data/tables";
-d $out_dir or die "No such directory: $out_dir\n";

my $calls = Slice::load();
for my $var ( sort grep { !/^my / } keys %Slice::EXCLUDED ) {
    no strict 'refs';
    my ( $sigil, $name ) = $var =~ /^([%\@\$])(.*)$/;
    my $exists = $sigil eq '%' ? %{$name} : $sigil eq '@' ? @{$name} : defined ${$name};
    die "Excluded variable $var does not exist\n" unless $exists;
}
my $lib   = $Slice::EXIFTOOL_LIB;

my %slice_pkg = map { $_ => 1 } @Slice::PACKAGES;

# The variables to dump, in traversal order: [ id, ref to container ].
# Packages go in @Slice::PACKAGES order, so a value shared between packages is
# kept in the file of the package that loads first.
my %excluded_lexical;    # the %Slice::EXCLUDED lexicals that were found
my @roots = map { package_vars($_) } @Slice::PACKAGES;
push @roots, map { named_sub_lexicals($_) } @Slice::PACKAGES;
add_anon_sub_lexicals();
for my $var ( sort grep { /^my / } keys %Slice::EXCLUDED ) {
    die "Excluded variable $var does not exist\n" unless $excluded_lexical{$var};
}
{
    my %root_at;
    for (@roots) {
        my $other = $root_at{ refaddr $_->[1] };
        die "$_->[0] and $other are the same variable\n" if $other;
        $root_at{ refaddr $_->[1] } = $_->[0];
    }
}

# Every package variable container in the interpreter (so a reference to one
# outside the slice is caught), keyed by address.
my %var_name;
register_vars('main');
$var_name{ refaddr $_->[1] } = $_->[0] for @roots;    # slice names win

# Pass 1: count references to each hash/array/scalar container and record the
# path where the traversal first reached it.
my ( %count, %first_path, %code_at, %container_of );
for my $root (@roots) {
    my ( $id, $ref ) = @$root;
    $first_path{ refaddr $ref } = $id;
    walk_container( $ref, $id );
}

# A container reached more than once is shared: it is emitted once, under the
# path where it was first reached, and referenced everywhere.
my ( %shared_id, %id_taken );
for my $addr ( keys %count ) {
    next if $var_name{$addr} or $count{$addr} < 2;
    my $id = $first_path{$addr};
    die "Shared-value id collision: $id\n" if $id_taken{$id}++;
    $shared_id{$addr} = $id;
}

# Anonymous subs are identified by source location, so each location must
# hold one code object.
for my $loc ( sort keys %code_at ) {
    my @addrs = keys %{ $code_at{$loc} };
    die "Anonymous subs at $loc are " . scalar(@addrs) . " distinct code objects\n" if @addrs > 1;
}

# Pass 2: emit.
my %shared_by_pkg;
my %addr_of_id = reverse %shared_id;
for my $id ( sort keys %addr_of_id ) {
    push @{ $shared_by_pkg{ owner_package($id) } }, $id;
}

for my $pkg (@Slice::PACKAGES) {
    my @vars = grep { owner_package( $_->[0] ) eq $pkg } @roots;
    my $doc = {
        exiftool_version => $Image::ExifTool::VERSION,
        format           => 1,
        hash_key_order   => 'sorted by code point; Perl does not define hash key order',
        package          => $pkg,
        load_time_calls  => [ map { [@$_] } @{ $calls->{$pkg} // [] } ],
    };
    my $file = "$out_dir/" . package_file($pkg);
    open my $fh, '>:raw', $file or die "$file: $!\n";
    print $fh render_doc( $doc, \@vars, $shared_by_pkg{$pkg} // [] ), "\n";
    close $fh or die "$file: $!\n";
    say STDERR "wrote $file (", scalar(@vars), " variables, ",
      scalar( @{ $shared_by_pkg{$pkg} // [] } ), " shared values)";
}

#------------------------------------------------------------------------------

sub package_file {
    my $pkg = shift;
    ( my $f = $pkg ) =~ s/::/-/g;
    return "$f.json";
}

# The package a variable id or shared-value path belongs to.
sub owner_package {
    my $id = shift;
    $id =~ /^(?:my )?[%\@\$]((?:\w+::)*\w+)/ or die "Bad id: $id\n";
    ( my $pkg = $1 ) =~ s/::\w+$//;
    return $pkg;
}

# [ id, container ref ] for each non-empty hash or array and defined scalar.
sub package_vars {
    my $pkg = shift;
    no strict 'refs';
    my $stash = \%{"${pkg}::"};
    my @vars;
    for my $name ( sort keys %$stash ) {
        next if $name =~ /::$/;
        my $glob = $stash->{$name};
        next unless ref \$glob eq 'GLOB';
        my $full = "${pkg}::$name";
        my $h = *{$glob}{HASH};
        my $a = *{$glob}{ARRAY};
        my $s = *{$glob}{SCALAR};
        push @vars, [ "%$full",  $h ] if $h and %$h and not $Slice::EXCLUDED{"%$full"};
        push @vars, [ "\@$full", $a ] if $a and @$a and not $Slice::EXCLUDED{"\@$full"};
        push @vars, [ "\$$full", $s ] if defined $$s and not $Slice::EXCLUDED{"\$$full"};
    }
    return @vars;
}

# [ id, container ref ] for each non-empty hash or array, or defined scalar,
# that a sub closes over from an enclosing (file) scope: the pad entries Perl
# flags PADNAMEf_OUTER.
sub captured_lexicals {
    my $code = shift;
    my $cv   = B::svref_2object($code);
    return () if $cv->XSUB or !${ $cv->ROOT };
    my $pkg = $cv->STASH->NAME;
    die "Sub in package $pkg captures lexicals, outside the slice's packages\n" unless $slice_pkg{$pkg};
    my ( $names, $pad ) = ( $cv->PADLIST->ARRAY )[ 0, 1 ];
    my @names  = $names->ARRAY;
    my @values = $pad->ARRAY;
    my @out;
    for my $i ( 1 .. $#names ) {
        my $pn = $names[$i];
        next unless $pn->can('PVX') and defined $pn->PVX and $pn->FLAGS & B::PADNAMEf_OUTER();
        my ( $sigil, $name ) = $pn->PVX =~ /^([%\@\$])(\w+)$/ or next;
        my $ref = $values[$i]->object_2svref;
        my $has = $sigil eq '%' ? %$ref : $sigil eq '@' ? @$ref : defined $$ref;
        next unless $has;
        my $id = "my $sigil${pkg}::$name";
        $excluded_lexical{$id} = 1, next if $Slice::EXCLUDED{$id};
        push @out, [ $id, $ref ];
    }
    return @out;
}

# Lexicals captured by the named subs defined in a package.
sub named_sub_lexicals {
    my $pkg = shift;
    no strict 'refs';
    my $stash = \%{"${pkg}::"};
    my @out;
    for my $name ( sort keys %$stash ) {
        next if $name =~ /::$/;
        my $glob = $stash->{$name};
        next unless ref \$glob eq 'GLOB' and my $code = *{$glob}{CODE};
        my $cv = B::svref_2object($code);
        next if $cv->XSUB or $cv->STASH->NAME ne $pkg or index( $cv->FILE, "$lib/" ) != 0;
        push @out, captured_lexicals($code);
    }
    return unique_roots(@out);
}

# Lexicals captured by anonymous subs reachable from the roots, repeated until
# no new lexical turns up (a captured lexical can hold more anonymous subs).
sub add_anon_sub_lexicals {
    my %scanned;
    for ( ; ; ) {
        my ( %seen, %anon );
        my $find;
        $find = sub {
            my $v = shift;
            return unless ref $v and not( blessed $v and ref $v eq 'Regexp' );
            return if $seen{ refaddr $v }++;
            my $t = reftype $v;
            if    ( $t eq 'CODE' )  { $anon{ refaddr $v } = $v if B::svref_2object($v)->CvFLAGS & B::CVf_ANON() }
            elsif ( $t eq 'HASH' )  { $find->( $v->{$_} ) for sort keys %$v }
            elsif ( $t eq 'ARRAY' ) { $find->($_) for @$v }
            elsif ( $t eq 'SCALAR' or $t eq 'REF' ) { $find->($$v) }
        };
        $find->( $_->[1] ) for @roots;
        my @new_subs = map { $anon{$_} } sort { location_of( $anon{$a} ) cmp location_of( $anon{$b} ) }
          grep { !$scanned{$_}++ } keys %anon;
        last unless @new_subs;
        my %have = map { refaddr( $_->[1] ) => 1 } @roots;
        push @roots, grep { !$have{ refaddr $_->[1] } } unique_roots( map { captured_lexicals($_) } @new_subs );
    }
}

sub location_of {
    my $cv = B::svref_2object(shift);
    my $op = $cv->START;
    $op = $op->next while $$op and ref $op ne 'B::COP';
    return $cv->FILE . ':' . ( $$op ? sprintf( '%09d', $op->line ) : '' );
}

# Drop repeats of a container; fail when one id names two containers.
sub unique_roots {
    my ( %by_id, @out );
    for (@_) {
        my ( $id, $ref ) = @$_;
        if ( my $prev = $by_id{$id} ) {
            die "Two lexicals are named $id\n" if refaddr $prev != refaddr $ref;
            next;
        }
        $by_id{$id} = $ref;
        push @out, $_;
    }
    return sort { $a->[0] cmp $b->[0] } @out;
}

sub register_vars {
    my $pkg = shift;
    no strict 'refs';
    my $stash = \%{"${pkg}::"};
    for my $name ( keys %$stash ) {
        if ( $name =~ /^(.*)::$/ ) {
            next if $pkg eq 'main' and $1 eq 'main';
            register_vars( $pkg eq 'main' ? $1 : "${pkg}::$1" );
            next;
        }
        my $glob = $stash->{$name};
        next unless ref \$glob eq 'GLOB';
        my $full = $pkg eq 'main' ? "main::$name" : "${pkg}::$name";
        $var_name{ refaddr *{$glob}{HASH} }   //= "%$full"  if *{$glob}{HASH};
        $var_name{ refaddr *{$glob}{ARRAY} }  //= "\@$full" if *{$glob}{ARRAY};
        $var_name{ refaddr *{$glob}{SCALAR} } //= "\$$full";
    }
}

# Walk the contents of a container (hash, array or scalar ref) at $path.
sub walk_container {
    my ( $ref, $path ) = @_;
    my $type = reftype $ref;
    if ( $type eq 'HASH' ) {
        walk_value( \$ref->{$_}, "$path\{$_}" ) for sort keys %$ref;
    }
    elsif ( $type eq 'ARRAY' ) {
        walk_value( \$ref->[$_], "$path\[$_]" ) for 0 .. $#$ref;
    }
    else {
        walk_value( $ref, "$path\${}" );
    }
}

# Walk one scalar slot (given by reference, so its flags are seen unchanged).
sub walk_value {
    my ( $slot, $path ) = @_;
    my $v = $$slot;
    return unless ref $v;
    die "Blessed object at $path: " . blessed($v) . "\n" if blessed $v and ref $v ne 'Regexp';
    my $type = reftype $v;
    if ( $type eq 'CODE' ) {
        my ( $kind, $where ) = code_identity( $v, $path );
        $code_at{$where}{ refaddr $v } = 1 if $kind eq 'anon';
        return;
    }
    return if ref $v eq 'Regexp' or $type eq 'GLOB';
    my $addr = refaddr $v;
    if ( my $var = $var_name{$addr} ) {
        my $owner = owner_package($var);
        die "$path refers to $var, outside the slice's packages\n" unless $slice_pkg{$owner};
        die "$path refers to package scalar $var; the encoding has no form for that yet\n"
          if $var =~ /^(?:my )?\$/;
        return;
    }
    die "$path is a $type reference; only HASH, ARRAY, SCALAR, CODE, GLOB and Regexp are handled\n"
      unless $type eq 'HASH' or $type eq 'ARRAY' or $type eq 'SCALAR' or $type eq 'REF';
    return if $count{$addr}++;
    $first_path{$addr}   = $path;
    $container_of{$addr} = $v;
    walk_container( $v, $path );
}

# ('named', 'Pkg::Sub') or ('anon', 'Image/ExifTool/X.pm:LINE').
sub code_identity {
    my ( $code, $path ) = @_;
    my $cv = B::svref_2object($code);
    if ( !( $cv->CvFLAGS & B::CVf_ANON() ) ) {
        my $gv = $cv->GV;
        return ( 'named', $gv->STASH->NAME . '::' . $gv->NAME );
    }
    my $file = $cv->FILE;
    my $prefix = "$lib/";
    index( $file, $prefix ) == 0 or die "Anonymous sub at $path is defined outside $lib: $file\n";
    $file = substr( $file, length $prefix );
    my $op = $cv->START;
    $op = $op->next while $$op and ref $op ne 'B::COP';
    die "Anonymous sub at $path has no statement to give its line\n" unless $$op;
    return ( 'anon', "$file:" . $op->line );
}

#------------------------------------------------------------------------------
# Rendering. Each function returns JSON text; $ind is the indent of the line
# the value starts on.

sub render_doc {
    my ( $doc, $vars, $shared_ids ) = @_;
    my @lines;
    for my $key (qw(exiftool_version format hash_key_order package load_time_calls)) {
        my $v = $doc->{$key};
        push @lines, ' ' . json_string($key) . ': ' . ( $key eq 'format' ? $v : render_plain($v) );
    }
    push @lines, ' "shared": ' . render_members( [ map { [ $_, $container_of{ $addr_of_id{$_} } ] } @$shared_ids ], 1, 'ref' );
    push @lines, ' "vars": ' . render_members( [ map { [ $_->[0], $_->[1] ] } @$vars ], 1, 'var' );
    return "{\n" . join( ",\n", @lines ) . "\n}";
}

# An object whose members are [ id, container ] pairs (vars or shared values).
sub render_members {
    my ( $members, $ind, $kind ) = @_;
    return '{}' unless @$members;
    my $pad = ' ' x ( $ind + 1 );
    my @items;
    for my $m (@$members) {
        my ( $id, $ref ) = @$m;
        my $body = ( $kind eq 'var' and $id =~ /^(?:my )?\$/ )
          ? render_slot( $ref, $ind + 1 )         # scalar variable: its value
          : render_container( $ref, $ind + 1 );    # hash or array contents
        push @items, $pad . json_string($id) . ': ' . $body;
    }
    return "{\n" . join( ",\n", @items ) . "\n" . ( ' ' x $ind ) . '}';
}

# Plain Perl data with no references to track (the document header).
sub render_plain {
    my $v = shift;
    return json_string($v) unless ref $v;
    return '[' . join( ', ', map { render_plain($_) } @$v ) . ']';
}

# The contents of a hash, array or scalar container.
sub render_container {
    my ( $ref, $ind ) = @_;
    my $type = reftype $ref;
    if ( $type eq 'HASH' ) {
        my @pairs = map { [ json_string( escape_key($_) ), render_slot( \$ref->{$_}, $ind + 1 ) ] } sort keys %$ref;
        return layout( '{', '}', [ map { "$_->[0]: $_->[1]" } @pairs ], $ind );
    }
    if ( $type eq 'ARRAY' ) {
        return layout( '[', ']', [ map { render_slot( \$ref->[$_], $ind + 1 ) } 0 .. $#$ref ], $ind );
    }
    return '{"@scalar_ref": ' . render_slot( $ref, $ind ) . '}';
}

sub layout {
    my ( $open, $close, $items, $ind ) = @_;
    return "$open$close" unless @$items;
    my $flat = $open . join( ', ', @$items ) . $close;
    return $flat if length($flat) + $ind <= 100 and $flat !~ /\n/;
    my $pad = ' ' x ( $ind + 1 );
    return "$open\n" . join( ",\n", map { "$pad$_" } @$items ) . "\n" . ( ' ' x $ind ) . $close;
}

sub escape_key {
    my $k = shift;
    return $k =~ /^\@/ ? "\@$k" : $k;
}

# One scalar slot, given by reference.
sub render_slot {
    my ( $slot, $ind ) = @_;
    my $v = $$slot;
    return 'null' unless defined $v;
    if ( !ref $v ) {
        return '{"@glob": ' . json_string("$v") . '}' if ref \$v eq 'GLOB';
        return render_number( $slot ) if created_as_number($v);
        return utf8::is_utf8($v) ? '{"@utf8": ' . json_string($v) . '}' : json_string($v);
    }
    if ( blessed $v and ref $v eq 'Regexp' ) {
        my ( $pat, $mods ) = re::regexp_pattern($v);
        return '{"@regexp": [' . render_string($pat) . ', ' . json_string($mods) . ']}';
    }
    my $type = reftype $v;
    return '{"@glob_ref": ' . json_string( "" . *{$v} ) . '}' if $type eq 'GLOB';
    if ( $type eq 'CODE' ) {
        my ( $kind, $name ) = code_identity( $v, '' );
        return '{"@' . ( $kind eq 'anon' ? 'anon_sub' : 'sub' ) . '": ' . json_string($name) . '}';
    }
    my $addr = refaddr $v;
    if ( my $id = $var_name{$addr} // $shared_id{$addr} ) {
        return '{"@ref": ' . json_string($id) . '}';
    }
    return render_container( $v, $ind );
}

sub render_string {
    my $s = shift;
    return utf8::is_utf8($s) ? '{"@utf8": ' . json_string($s) . '}' : json_string($s);
}

sub render_number {
    my $slot = shift;
    my $sv   = B::svref_2object($slot);
    my $f    = $sv->FLAGS;
    if ( $f & B::SVf_IOK() ) {
        die "Unsigned integer above the signed 64-bit range: $$slot\n" if $f & B::SVf_IVisUV() and $$slot > 9223372036854775807;
        return sprintf( '%d', $$slot );
    }
    my $nv = $$slot;
    die "Non-finite number: $nv\n" if $nv != $nv or $nv * 0 != 0;
    for my $p ( 15 .. 17 ) {
        my $s = sprintf( "%.${p}g", $nv );
        next unless $s + 0 == $nv;
        $s .= '.0' unless $s =~ /[.eE]/;
        return $s;
    }
    die "No round-trip representation for $nv\n";
}

# JSON string literal, ASCII only: other code points are \u escapes.
sub json_string {
    my $s = shift;
    my $out = '"';
    for my $c ( split //, $s ) {
        my $o = ord $c;
        if    ( $c eq '"' )               { $out .= '\\"' }
        elsif ( $c eq '\\' )              { $out .= '\\\\' }
        elsif ( $o >= 0x20 && $o < 0x7f ) { $out .= $c }
        elsif ( $o == 0x0a )              { $out .= '\\n' }
        elsif ( $o == 0x09 )              { $out .= '\\t' }
        elsif ( $o < 0x10000 )            { $out .= sprintf( '\\u%04x', $o ) }
        else {
            my $u = $o - 0x10000;
            $out .= sprintf( '\\u%04x\\u%04x', 0xd800 + ( $u >> 10 ), 0xdc00 + ( $u & 0x3ff ) );
        }
    }
    return "$out\"";
}
