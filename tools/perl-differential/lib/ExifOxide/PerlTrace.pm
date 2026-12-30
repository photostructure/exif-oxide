#------------------------------------------------------------------------------
# File:         ExifOxide/PerlTrace.pm
#
# Description:  Record what vendored ExifTool computes at each eval site
#
# Notes:        Loaded only by a staged, patched copy of ExifTool (see
#               ExifOxide/StageExifTool.pm). The patched sites call Begin/End
#               around each table expression or code-ref conversion, Lookup
#               after each PrintConv/ValueConv hash lookup, and FoundTag at the
#               start of Image::ExifTool::FoundTag. Records are JSON text, one
#               object per evaluation; docs/guides/PERL-DIFFERENTIAL.md
#               describes the schema.
#
#               This module must not change what ExifTool computes or prints:
#               it never writes to ExifTool's data, reads values only through
#               copies (stringifying or numifying the original would change its
#               flags), localizes $@, $! and $_, chains every warning to the
#               handler that was installed before it, and runs without
#               warnings of its own.
#------------------------------------------------------------------------------

package ExifOxide::PerlTrace;

use strict;
no warnings;

use B ();
use Scalar::Util ();

my $outFh;          # JSONL file handle (recorder mode)
my $capture;        # in-memory capture (function harness mode)
my @stack;          # active Begin frames, innermost last
my $seq = 0;        # start order of records within this process
my %readPaths;      # expression text => [ [ path, dynamic ], ... ]
my %codeInfo;       # refaddr of CODE => { json => ..., reads => [...] }
my $stagedRoot;     # prefix stripped from source file names
my $blobDir;        # where byte strings of BLOB_MIN bytes or more are stored
my %blobWritten;    # SHA-256 => 1 for blobs written by this process

# Byte strings this long are stored once per content in the blob directory
# instead of inline as hex (preview images and whole maker-note blocks would
# otherwise make one record megabytes long). Only where the bytes are stored
# depends on it; every byte is still recorded.
use constant BLOB_MIN => 4096;

($stagedRoot = __FILE__) =~ s{/lib/ExifOxide/PerlTrace\.pm$}{/};

if (defined $ENV{EXIF_OXIDE_PERL_TRACE} and length $ENV{EXIF_OXIDE_PERL_TRACE}) {
    open($outFh, '>', $ENV{EXIF_OXIDE_PERL_TRACE})
        or die "ExifOxide::PerlTrace: can't write $ENV{EXIF_OXIDE_PERL_TRACE}: $!\n";
    binmode $outFh;
    $blobDir = $ENV{EXIF_OXIDE_PERL_TRACE_BLOBS};
    $blobDir = "$ENV{EXIF_OXIDE_PERL_TRACE}.blobs" unless defined $blobDir and length $blobDir;
}

END {
    if ($outFh) {
        # frames left open were abandoned by a die that no eval caught
        Emit($_, 1) foreach reverse @stack;
        @stack = ();
        close($outFh) or die "ExifOxide::PerlTrace: error writing trace: $!\n";
    }
}

# Stop the whole process: a die here could be caught by an ExifTool eval and
# turn into a warning in ExifTool's output
sub Fatal
{
    print STDERR "ExifOxide::PerlTrace: $_[0]\n";
    CORE::exit(70);
}

#------------------------------------------------------------------------------
# Function harness API: collect records in memory instead of a file
# Returns: capture hash ref { evals => [ JSON... ], found => [ JSON... ] }
sub StartCapture
{
    $capture = { evals => [ ], found => [ ] };
    return $capture;
}

# Frames still open were left by a code-ref conversion that died; record them
# in this capture so they don't leak into the next one
sub StopCapture
{
    while (@stack) {
        my $frame = pop @stack;
        RestoreWarn($frame);
        Emit($frame, 1);
    }
    my $c = $capture;
    undef $capture;
    return $c;
}

#------------------------------------------------------------------------------
# Start recording one evaluation
# Inputs: 0) eval kind, 1) site (fully qualified sub), 2) ExifTool object or undef,
#         3) expression string or CODE ref, 4) tagInfo hash ref or undef,
#         5) hash ref of input name => reference to the variable
# Returns: frame to pass to End, or undef when not recording
sub Begin
{
    return undef unless $outFh or $capture;
    my ($kind, $site, $et, $expr, $tagInfo, $inputs) = @_;
    local ($@, $!, $_);
    my %frame = (
        seq    => $seq++,
        depth  => scalar(@stack),
        kind   => $kind,
        site   => $site,
        et     => $et,
        inputs => $inputs || { },
    );
    my $reads;
    if (ref $expr eq 'CODE') {
        my $info = CodeInfo($expr);
        $frame{conv_type} = 'code';
        $frame{code} = $$info{json};
        $reads = $$info{reads};
    } else {
        my $text = $expr;
        $frame{conv_type} = 'string';
        $frame{expr} = EncodeString($text);
        $reads = ($readPaths{$text} ||= ReadPaths($text));
    }
    $frame{tag} = TagIdent($tagInfo) if ref $tagInfo eq 'HASH';
    my %before;
    $before{$_} = EncodeInput($$inputs{$_}) foreach keys %{$frame{inputs}};
    $frame{inputs_before} = \%before;
    if ($et) {
        $frame{reads} = $reads;
        $frame{reads_before} = [ map { ReadMember($et, $_) } @$reads ];
        $frame{fingerprint} = Fingerprint($et);
    }
    # chain warnings: record them here, then pass them to the previous handler
    my $old = $SIG{'__WARN__'};
    my $frameRef = \%frame;
    my $handler = sub {
        push @{$$frameRef{warnings}}, $_[0];
        if (ref $old eq 'CODE') {
            &$old(@_);
        } elsif (defined $old and length $old and $old ne 'DEFAULT' and $old ne 'IGNORE') {
            no strict 'refs';
            &{$old}(@_);
        } else {
            print STDERR $_[0];
        }
    };
    $frame{old_warn} = $old;
    $frame{handler} = $handler;
    $SIG{'__WARN__'} = $handler;
    push @stack, $frameRef;
    return $frameRef;
}

#------------------------------------------------------------------------------
# Finish recording one evaluation
# Inputs: 0) frame from Begin, 1) result (omitted for void-context sites)
# Returns: the result, unchanged
sub End
{
    my $frame = $_[0];
    return $_[1] unless $frame;
    my $died = $@;
    local ($@, $!, $_);
    $$frame{has_result} = @_ > 1;
    if ($$frame{has_result}) {
        my $r = $_[1];
        $$frame{result} = Encode($r);
    }
    # code refs are called without eval, so $@ belongs to someone else there
    $$frame{die} = EncodeString(Relative($died)) if $$frame{conv_type} eq 'string' and length $died;
    # frames above this one were abandoned by a die caught inside this eval
    while (@stack and $stack[-1] != $frame) {
        my $abandoned = pop @stack;
        RestoreWarn($abandoned);
        Emit($abandoned, 1);
    }
    pop @stack;
    RestoreWarn($frame);
    Emit($frame, 0);
    return $_[1];
}

# Put back the warning handler Begin replaced, unless something else has
# replaced ours since
sub RestoreWarn
{
    my $frame = shift;
    my $current = $SIG{'__WARN__'};
    if (ref $current eq 'CODE' and $current == $$frame{handler}) {
        $SIG{'__WARN__'} = $$frame{old_warn};
    }
    # the handler closes over the frame; drop it so the frame (and the reader
    # it holds) can be freed
    delete $$frame{handler};
}

#------------------------------------------------------------------------------
# Record a PrintConv/ValueConv hash lookup (after BITMASK, OTHER and the
# "Unknown (...)" fallback have run)
# Inputs: 0) conversion type, 1) site, 2) conversion hash, 3) tagInfo,
#         4) input value, 5) converted value
sub Lookup
{
    return unless $outFh or $capture;
    my ($kind, $site, $conv, $tagInfo, $val, $value) = @_;
    local ($@, $!, $_);
    my %rec = (
        seq       => $seq++,
        depth     => scalar(@stack),
        kind      => EncodeString($kind),
        site      => EncodeString($site),
        conv_type => '"hash"',
    );
    $rec{tag} = TagIdent($tagInfo) if ref $tagInfo eq 'HASH';
    my $in = $val;
    $rec{inputs} = '{"$val":' . Encode($in) . '}';
    my $out = $value;
    $rec{result} = Encode($out);
    my $hit = $$conv{$in};
    $rec{hit} = defined $hit ? 'true' : 'false';
    $rec{bitmask} = 'true' if $$conv{BITMASK};
    if (ref $$conv{OTHER} eq 'CODE') {
        $rec{other} = CodeInfo($$conv{OTHER})->{json};
    }
    Write(\%rec);
}

#------------------------------------------------------------------------------
# Record a FoundTag call made while an evaluation is running (or while the
# function harness is capturing)
# Inputs: 0) ExifTool object, 1) tagInfo hash ref or tag name, 2) value
sub FoundTag
{
    return unless @stack or $capture;
    local ($@, $!, $_);
    my ($et, $tagInfo, $value) = @_;
    my $tag = ref $tagInfo eq 'HASH' ? TagIdent($tagInfo) : EncodeString($tagInfo);
    my $v = $value;
    my $json = '{"tag":' . $tag . ',"value":' . Encode($v) . '}';
    push @{$stack[-1]{found}}, $json if @stack;
    push @{$$capture{found}}, $json if $capture;
}

#------------------------------------------------------------------------------
# Build and write the record for a finished (or abandoned) frame
sub Emit
{
    my ($frame, $abandoned) = @_;
    my %rec;
    $rec{$_} = $$frame{$_} foreach qw(seq depth);
    $rec{kind} = EncodeString($$frame{kind});
    $rec{site} = EncodeString($$frame{site});
    $rec{conv_type} = EncodeString($$frame{conv_type});
    $rec{expr} = $$frame{expr} if defined $$frame{expr};
    $rec{code} = $$frame{code} if defined $$frame{code};
    $rec{tag} = $$frame{tag} if defined $$frame{tag};
    my $inputs = $$frame{inputs};
    my $before = $$frame{inputs_before};
    $rec{inputs} = JsonObject($before);
    my %changed;
    foreach my $name (keys %$inputs) {
        my $after = EncodeInput($$inputs{$name});
        $changed{$name} = $after if $after ne $$before{$name};
    }
    $rec{inputs_after} = JsonObject(\%changed) if %changed;
    if ($abandoned) {
        $rec{abandoned} = 'true';
    } elsif ($$frame{has_result}) {
        $rec{result} = $$frame{result};
    } else {
        $rec{context} = '"void"';
    }
    $rec{die} = $$frame{die} if defined $$frame{die};
    my $et = $$frame{et};
    if ($et) {
        my $reads = $$frame{reads};
        my $readsBefore = $$frame{reads_before};
        my (@reads, @changes, %readTop);
        for (my $i = 0; $i < @$reads; ++$i) {
            my $path = '[' . join(',', map { EncodeString($_) } @{$$reads[$i][0]}) . ']';
            my $dynamic = $$reads[$i][1] ? ',"dynamic":true' : '';
            push @reads, '{"path":' . $path . $dynamic . ',"value":' . $$readsBefore[$i] . '}';
            $readTop{$$reads[$i][0][0]} = 1 if @{$$reads[$i][0]} == 1;
            my $after = ReadMember($et, $$reads[$i]);
            if ($after ne $$readsBefore[$i]) {
                push @changes, '{"path":' . $path . ',"before":' . $$readsBefore[$i] .
                               ',"after":' . $after . '}';
            }
        }
        # members already reported through a read path aren't repeated here
        push @changes, FingerprintChanges($et, $$frame{fingerprint}, \%readTop);
        $rec{self_reads} = '[' . join(',', @reads) . ']' if @reads;
        $rec{self_changes} = '[' . join(',', @changes) . ']' if @changes;
    }
    if ($$frame{warnings}) {
        $rec{warnings} = '[' . join(',', map { EncodeString(Relative($_)) } @{$$frame{warnings}}) . ']';
    }
    $rec{found_tags} = '[' . join(',', @{$$frame{found}}) . ']' if $$frame{found};
    Write(\%rec);
}

# Strip the staging directory from a message (its name depends on the
# checkout and the ExifTool version), leaving paths such as lib/Image/ExifTool/GPS.pm
sub Relative
{
    my $s = shift;
    $s =~ s/\Q$stagedRoot\E//g;
    return $s;
}

#------------------------------------------------------------------------------
# Write one record (hash of key => JSON text) with keys in sorted order
sub Write
{
    my $rec = shift;
    my $json = JsonObject($rec);
    if ($capture) {
        push @{$$capture{evals}}, $json;
    } else {
        print $outFh $json, "\n" or Fatal("error writing trace: $!");
    }
}

sub JsonObject
{
    my $h = shift;
    return '{' . join(',', map { EncodeString($_) . ':' . $$h{$_} } sort keys %$h) . '}';
}

#------------------------------------------------------------------------------
# Encode the variable an input reference points to
sub EncodeInput
{
    my $ref = shift;
    my $type = ref $ref;
    if ($type eq 'ARRAY') {
        return '{"array":[' . join(',', map { my $e = $$ref[$_]; Encode($e) } 0..$#$ref) . ']}';
    } elsif ($type eq 'HASH') {
        return EncodeHash($ref, { });
    }
    my $v = $$ref;
    return Encode($v);
}

#------------------------------------------------------------------------------
# Encode a Perl value as JSON text (see PERL-DIFFERENTIAL.md, "Value encoding")
# Inputs: 0) a copy of the value, 1) hash of refaddrs being encoded (cycle check)
sub Encode
{
    my ($v, $seen) = @_;
    return 'null' unless defined $v;
    return EncodeRef($v, $seen || { }) if ref $v;
    my $flags = B::svref_2object(\$v)->FLAGS;
    if ($flags & B::SVf_POK) {
        return Blob($v) if $blobDir and length($v) >= BLOB_MIN and not utf8::is_utf8($v);
        my $str = EncodeString($v);
        return $str unless $flags & (B::SVf_NOK | B::SVf_IOK);
        # a string that was also used as a number: record the number only if
        # it isn't what the string numifies to (a true dualvar)
        my $s = "$v";
        my $fromString = do { no warnings; 0 + $s };
        my $num = NumberJson($v, $flags);
        my $n = $v;
        return $str if $fromString == 0 + $n;
        return '{"str":' . $str . ',' . substr($num, 1);
    }
    return NumberJson($v, $flags) if $flags & (B::SVf_NOK | B::SVf_IOK);
    return '{"other":' . EncodeString("$v") . '}';
}

# Store a byte string in the blob directory, named by its SHA-256
# Returns: {"blob":{"length":N,"sha256":"..."}}
sub Blob
{
    my $bytes = shift;
    require Digest::SHA;
    my $sha = Digest::SHA::sha256_hex($bytes);
    unless ($blobWritten{$sha}) {
        my $file = "$blobDir/$sha";
        unless (-e $file) {
            mkdir $blobDir unless -d $blobDir;
            # write under a temporary name so concurrent recorders sharing the
            # directory never see a partial blob
            my $tmp = "$file.tmp$$";
            open(my $fh, '>', $tmp) or Fatal("can't write $tmp: $!");
            binmode $fh;
            print $fh $bytes or Fatal("can't write $tmp: $!");
            close $fh or Fatal("can't write $tmp: $!");
            rename($tmp, $file) or Fatal("can't rename $tmp: $!");
        }
        $blobWritten{$sha} = 1;
    }
    return '{"blob":{"length":' . length($bytes) . ',"sha256":"' . $sha . '"}}';
}

# Encode the numeric slot of a scalar: {"iv":"..."} or {"nv":"..."}. Perl
# sets the public IOK flag only when the integer is exact, so an integer that
# was also used as a double (gaining NOK) still encodes as iv.
sub NumberJson
{
    my ($v, $flags) = @_;
    unless ($flags & B::SVf_IOK) {
        my $n = 0 + $v;
        # shortest of %.15g/%.16g/%.17g that round-trips the double exactly
        my $s;
        foreach my $p (15, 16, 17) {
            $s = sprintf("%.${p}g", $n);
            last if $s == $n;
        }
        return '{"nv":"' . $s . '"}';
    }
    return '{"iv":"' . ($flags & B::SVf_IVisUV ? sprintf('%u', $v) : sprintf('%d', $v)) . '"}';
}

# Encode a string: plain JSON string if all ASCII, {"chars":...} for character
# strings with code points >= 0x80, {"bytes":"hex"} for byte strings with
# bytes >= 0x80. The JSON text itself is always ASCII.
sub EncodeString
{
    my $s = shift;
    return 'null' unless defined $s;
    if ($s =~ /[^\x00-\x7f]/) {
        if (utf8::is_utf8($s)) {
            return '{"chars":' . JsonString($s) . '}';
        }
        return '{"bytes":"' . unpack('H*', $s) . '"}';
    }
    return JsonString($s);
}

sub JsonString
{
    my $s = shift;
    $s =~ s/([\\"])/\\$1/g;
    $s =~ s/([\x00-\x1f\x7f])/sprintf('\\u%.4x', ord $1)/ge;
    $s =~ s/([^\x00-\x7f])/JsonChar(ord $1)/ge;
    return '"' . $s . '"';
}

sub JsonChar
{
    my $c = shift;
    return sprintf('\\u%.4x', $c) if $c < 0x10000;
    $c -= 0x10000;
    return sprintf('\\u%.4x\\u%.4x', 0xd800 + ($c >> 10), 0xdc00 + ($c & 0x3ff));
}

sub EncodeRef
{
    my ($r, $seen) = @_;
    my $class = Scalar::Util::blessed($r);
    return '{"object":' . EncodeString($class) . '}' if defined $class;
    my $type = Scalar::Util::reftype($r);
    return '{"code":' . CodeInfo($r)->{json} . '}' if $type eq 'CODE';
    my $addr = Scalar::Util::refaddr($r);
    return '{"cycle":true}' if $$seen{$addr};
    local $$seen{$addr} = 1;
    if ($type eq 'SCALAR' or $type eq 'REF' or $type eq 'VSTRING' or $type eq 'LVALUE') {
        my $v = $$r;
        return '{"scalar_ref":' . Encode($v, $seen) . '}';
    } elsif ($type eq 'ARRAY') {
        return '{"array":[' . join(',', map { my $e = $$r[$_]; Encode($e, $seen) } 0..$#$r) . ']}';
    } elsif ($type eq 'HASH') {
        return TagIdent($r) if IsTagInfo($r);
        return '{"table":' . EncodeString($$r{TABLE_NAME}) . '}' if defined $$r{TABLE_NAME};
        return EncodeHash($r, $seen);
    }
    return '{"ref":' . EncodeString($type) . '}';
}

# Pairs are sorted by their encoded text, so keys that are stringified tag
# information hashes (LIST_TAGS) sort the same in every process
sub EncodeHash
{
    my ($r, $seen) = @_;
    my @pairs;
    foreach my $k (keys %$r) {
        my $v = $$r{$k};
        my $key = $k =~ /^HASH\(0x[0-9a-f]+\)$/ ? RefKey($k) : EncodeString($k);
        push @pairs, '[' . $key . ',' . Encode($v, $seen) . ']';
    }
    return '{"hash":[' . join(',', sort @pairs) . ']}';
}

# Encode a hash key that is a stringified reference. ExifTool keys some
# members by tag information hash; the address differs from run to run, so
# name the tag instead, looking it up among the loaded tag tables.
my %tagInfoByAddress;
sub RefKey
{
    my $key = shift;
    # tags can be added to loaded tables at any time (unknown XMP properties),
    # so re-index on every miss
    unless ($tagInfoByAddress{$key}) {
        foreach my $table (values %Image::ExifTool::allTables) {
            foreach my $entry (values %$table) {
                foreach my $info (ref $entry eq 'ARRAY' ? @$entry : $entry) {
                    $tagInfoByAddress{"$info"} = $info if ref $info eq 'HASH' and IsTagInfo($info);
                }
            }
        }
    }
    my $info = $tagInfoByAddress{$key};
    return $info ? TagIdent($info) : '{"unknown_ref":' . JsonString(substr($key, 0, 4)) . '}';
}

sub IsTagInfo
{
    my $r = shift;
    return defined $$r{Name} && ref $$r{Table} eq 'HASH';
}

# Identify a tag by table name, tag ID and Name, plus its position in the
# table's list of conditional entries when the ID has several:
# {"tag_info":{"table","id","name"[,"index"]}}
sub TagIdent
{
    my $tagInfo = shift;
    my %id = (name => EncodeString($$tagInfo{Name}));
    my $table = $$tagInfo{Table};
    $id{table} = EncodeString($$table{TABLE_NAME}) if ref $table eq 'HASH';
    if (defined $$tagInfo{TagID}) {
        $id{id} = EncodeString('' . $$tagInfo{TagID});
        my $entry = ref $table eq 'HASH' ? $$table{$$tagInfo{TagID}} : undef;
        if (ref $entry eq 'ARRAY') {
            for (my $i = 0; $i < @$entry; ++$i) {
                $id{index} = $i, last if ref $$entry[$i] and $$entry[$i] == $tagInfo;
            }
        }
    }
    return '{"tag_info":' . JsonObject(\%id) . '}';
}

#------------------------------------------------------------------------------
# Identify a CODE ref by sub name and the file:line of its first statement,
# and find the reader members its deparsed body reads
sub CodeInfo
{
    my $code = shift;
    my $addr = Scalar::Util::refaddr($code);
    return $codeInfo{$addr} if $codeInfo{$addr};
    my $cv = B::svref_2object($code);
    my %id;
    my $gv = $cv->GV;
    $id{name} = EncodeString($gv->STASH->NAME . '::' . $gv->NAME) if $gv and $gv->can('STASH');
    my $file = $cv->FILE;
    if (defined $file) {
        $file = substr($file, length $stagedRoot) if index($file, $stagedRoot) == 0;
        $id{file} = EncodeString($file);
    }
    my $start = $cv->START;
    $id{line} = $start->line if $start and $start->isa('B::COP');
    my $reads = [ ];
    unless ($cv->XSUB) {
        my $text = DeparseInChild($code);
        if (defined $text) {
            $reads = ReadPaths($text);
        } else {
            $id{reads_unknown} = 'true';
        }
    }
    return $codeInfo{$addr} = { json => JsonObject(\%id), reads => $reads };
}

# Deparse a code ref in a forked child. Loading B::Deparse (or POSIX) runs
# string evals, which would advance the traced process's eval counter and
# change the "(eval N)" in warnings ExifTool prints.
# Returns: source text, or undef if deparsing failed
sub DeparseInChild
{
    my $code = shift;
    local $?;
    pipe(my $from, my $to) or Fatal("pipe: $!");
    my $pid = fork;
    Fatal("fork: $!") unless defined $pid;
    unless ($pid) {
        # child: never flush ExifTool's buffers or run END blocks
        close $from;
        open(STDERR, '>', '/dev/null');
        my $text = eval { require B::Deparse; B::Deparse->new->coderef2text($code) };
        my $ok = defined $text;
        if ($ok) {
            utf8::encode($text) if utf8::is_utf8($text);
            binmode $to;
            $ok = (print $to $text) && close($to);
        }
        require POSIX;
        POSIX::_exit($ok ? 0 : 1);
    }
    close $to;
    binmode $from;
    my $text = do { local $/; <$from> };
    close $from;
    waitpid($pid, 0);
    return $? == 0 ? $text : undef;
}

#------------------------------------------------------------------------------
# Find the reader members an expression reads: $$self{X}, $self->{X},
# $$et{X}{Y}, $self->Options('X') ... Literal keys only; for a member followed
# by a computed subscript ($$self{X}{$id}) the path stops at X, marked dynamic,
# so the whole of X is recorded and compared.
# Returns: [ [ [ path... ], dynamic ], ... ] sorted, unique
my $keyRe = qr/\{\s*(?:'([^'\\]*)'|"([^"\\\$\@]*)"|(\w+))\s*\}/;
sub ReadPaths
{
    my $text = shift;
    my %paths;
    while ($text =~ /\$(?:\$(?:self|et)|(?:self|et)\s*->)\s*$keyRe((?:\s*->)?\s*\{)?/g) {
        my $first = defined $1 ? $1 : defined $2 ? $2 : $3;
        my $subscript = defined $4;
        my @path = ($first);
        my $dynamic = 0;
        if ($subscript) {
            if (substr($text, pos($text)) =~ /^\s*(?:'([^'\\]*)'|"([^"\\\$\@]*)"|(\w+))\s*\}/) {
                push @path, defined $1 ? $1 : defined $2 ? $2 : $3;
            } else {
                $dynamic = 1;
            }
        }
        $paths{join("\0", @path)} = [ \@path, $dynamic ];
    }
    while ($text =~ /\$(?:self|et)\s*->\s*Options\(\s*['"]?(\w+)/g) {
        $paths{"OPTIONS\0$1"} = [ [ 'OPTIONS', $1 ], 0 ];
    }
    return [ map { $paths{$_} } sort keys %paths ];
}

# Read a member path without autovivifying anything
# Returns: JSON text, {"absent":true} if a key doesn't exist
sub ReadMember
{
    my ($et, $read) = @_;
    my ($path) = @$read;
    my $h = $et;
    my $v;
    for (my $i = 0; $i < @$path; ++$i) {
        return '{"absent":true}' unless ref $h eq 'HASH' or Scalar::Util::reftype($h) eq 'HASH';
        return '{"absent":true}' unless exists $$h{$$path[$i]};
        $v = $$h{$$path[$i]};
        $h = $v;
    }
    return Encode($v);
}

#------------------------------------------------------------------------------
# Shallow snapshot of the reader's top-level members: copies of plain scalars
# (Perl shares the string buffer, so this is cheap), and address, type and
# element count of references
sub Fingerprint
{
    my $et = shift;
    my %fp;
    foreach my $k (keys %$et) {
        my $v = $$et{$k};
        if (ref $v) {
            my $type = Scalar::Util::reftype($v);
            my $count = $type eq 'HASH' ? scalar(keys %$v) : $type eq 'ARRAY' ? scalar(@$v) : -1;
            $fp{$k} = [ 1, Scalar::Util::refaddr($v), $type, $count ];
        } else {
            $fp{$k} = [ 0, $v ];
        }
    }
    return \%fp;
}

sub FingerprintChanges
{
    my ($et, $before, $skip) = @_;
    my $after = Fingerprint($et);
    my @changes;
    my %keys = (%$before, %$after);
    foreach my $k (sort keys %keys) {
        next if $$skip{$k};
        my ($b, $a) = ($$before{$k}, $$after{$k});
        next if $b and $a and SameEntry($b, $a);
        push @changes, '{"member":' . EncodeString($k) . ',"before":' . EntryJson($b) .
                       ',"after":' . EntryJson($a) . '}';
    }
    return @changes;
}

sub SameEntry
{
    my ($b, $a) = @_;
    return 0 unless $$b[0] == $$a[0];
    if ($$b[0]) {
        return $$b[1] == $$a[1] && $$b[2] eq $$a[2] && $$b[3] == $$a[3];
    }
    return 1 if not defined $$b[1] and not defined $$a[1];
    return 0 unless defined $$b[1] and defined $$a[1];
    my $mask = B::SVf_POK | B::SVf_NOK | B::SVf_IOK;
    my $sameFlags = (B::svref_2object(\$$b[1])->FLAGS & $mask) == (B::svref_2object(\$$a[1])->FLAGS & $mask);
    # compare copies: "eq" would add a string slot to whatever it reads
    my ($x, $y) = ($$b[1], $$a[1]);
    return 0 unless $x eq $y;
    return 1 if $sameFlags;
    return Encode($$b[1]) eq Encode($$a[1]);
}

sub EntryJson
{
    my $e = shift;
    return '{"absent":true}' unless $e;
    if ($$e[0]) {
        return '{"ref":' . EncodeString($$e[2]) . ($$e[3] >= 0 ? ',"count":' . $$e[3] : '') . '}';
    }
    my $v = $$e[1];
    return Encode($v);
}

1;
