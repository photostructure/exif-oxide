#!/usr/bin/env perl
#------------------------------------------------------------------------------
# File:         damage-compare.pl
#
# Description:  Compare the read engine with vendored ExifTool on damaged
#               copies of images
#
# Usage:        damage-compare.pl --engine BINARY [--engine BINARY2] [options]
#                   [IMAGE...]
#               damage-compare.pl --engine BINARY --edit EDIT [--edit EDIT...]
#                   [--command all|ps] IMAGE
#
#   --engine BINARY   an exif-oxide built with `--features test-helpers`. Give a
#                     debug and a release build to compare them with each other
#   --command NAME    all: -j -struct -G -all (the default)
#                     ps:  photostructure_argv in tools/milestone1/requests.json
#   --copies N        damaged copies of each image (200), besides those cut in
#                     the first 64 bytes, which are always made
#   --seed N          the same seed makes the same copies (1)
#   --jobs N          images read at the same time (4)
#   --out DIR         where to write findings.jsonl, one line for each finding
#                     and each copy on which ExifTool failed
#   --seconds N       a longer answer counts as slow (20)
#   --megabytes N     a larger process counts as large (1024)
#   --list            print the copies' edits and run nothing
#   --edit EDIT       run only these edits of one image, in one session, and
#                     print how the last answer differs
#   --reduce          with --edit: first look for a smaller edit, or a shorter
#                     session, with the same difference
#   IMAGE...          default: every file in third-party/exiftool/t/images
#
# An EDIT is one of
#   none              the intact image
#   cut:N             only the first N bytes
#   N:OLD=NEW         at offset N (decimal), the bytes OLD (hex) become NEW. An
#                     empty OLD inserts bytes and an empty NEW removes them
#
# Notes:        Each image has its own sessions, which start with the intact
#               image, so a result doesn't depend on --jobs or on which other
#               images are read. An answer that isn't ExifTool's, or that the
#               engine left out only because of an earlier file, is run alone (in
#               new processes) before it is counted. All programs start again
#               after one exits, is stopped or differs only in the session.
#               Needs Linux's /proc for the memory limit.
#------------------------------------------------------------------------------
use strict;
use warnings;

use Cwd qw(abs_path);
use Digest::SHA qw(sha256_hex);
use File::Basename qw(basename dirname);
use File::Temp qw(tempdir);
use Getopt::Long qw(GetOptions);
use IO::Handle ();
use JSON::PP ();
use POSIX ();
use Time::HiRes ();

my $repo = abs_path(dirname(__FILE__) . '/../..');
my $json = JSON::PP->new->utf8->canonical;

# what a copy is counted as, in the order of the summary
my @classes = qw(identical unsupported different order session session-order
    crash slow large exiftool-failed);
my %isFinding = map { $_ => 1 } qw(different order session session-order crash slow large);
$isFinding{builds} = 1;    # the engines' answers differ from each other

# a file whose tables an earlier unanswered file may have changed
# (engine/src/reader.rs, known_if)
my $sessionRule = qr/, after a command that the engine didn't answer$/m;

my %opt = (command => 'all', copies => 200, seed => 1, jobs => 4, seconds => 20, megabytes => 1024);
GetOptions(\%opt, 'engine=s@', 'command=s', 'copies=i', 'seed=i', 'jobs=i', 'out=s',
    'seconds=i', 'megabytes=i', 'list', 'edit=s@', 'reduce') or die "See the usage at the top of $0\n";
my @images = map { abs_path($_) // die "$_: $!\n" } @ARGV;
@images = grep { -f } sort glob("$repo/third-party/exiftool/t/images/*") unless @images;
die "No images\n" unless @images;

if ($opt{list}) {
    foreach my $image (@images) {
        print basename($image), "\t$_\n" foreach MakeEdits($image, ReadFile($image));
    }
    exit 0;
}
-r "/proc/$$/status" or die "No /proc to read a process's memory from\n";
my @engines = map { abs_path($_) // die "$_: $!\n" } @{ $opt{engine} || die "--engine is needed\n" };
my @argv = Argv($opt{command});
my @exiftool = ($^X, "$repo/third-party/exiftool/exiftool");
my $tmp = tempdir('damage-compare-XXXXXX', TMPDIR => 1, CLEANUP => 1);

exit($opt{edit} ? RunEdits() : RunImages());

#------------------------------------------------------------------------------
# The arguments of a command, with {file} for the image
sub Argv
{
    my $name = shift;
    return qw(-j -struct -G -all {file}) if $name eq 'all';
    die "--command is all or ps\n" unless $name eq 'ps';
    my $requests = JSON::PP->new->decode(ReadFile("$repo/tools/milestone1/requests.json"));
    return @{ $$requests{photostructure_argv} };
}

sub ReadFile
{
    my $path = shift;
    open my $fh, '<:raw', $path or die "$path: $!\n";
    local $/;
    my $data = <$fh>;
    return $data // '';
}

#------------------------------------------------------------------------------
# The damaged copies of an image
# Inputs: 0) path, 1) the image's bytes
# Returns: a list of edits, all different
sub MakeEdits
{
    my ($path, $data) = @_;
    my $size = length $data;
    # each image has its own series, so it doesn't matter which others are read
    srand(hex substr(sha256_hex("$opt{seed} " . basename($path)), 0, 8));
    my %seen = (none => 1);
    my @edits = grep { !$seen{$_}++ } map { "cut:$_" } 0 .. ($size < 64 ? $size : 64) - 1;
    # an offset that is even for sizes and offsets: TIFF aligns them to 2 bytes
    # only. Every other change is in the first 4 KB, where most headers are.
    my $offset = sub {
        my ($n, $align) = @_;
        my $end = $n % 2 && $size > 4096 ? 4096 : $size;
        return $align * int(rand($end) / $align);
    };
    my @kinds = (
        sub {
            my ($n, $of) = @_;
            return 'cut:' . int(($n + rand) * $size / $of);
        },
        sub {
            my $at = $offset->(shift, 1);
            my $old = ord substr($data, $at, 1);
            my $new = (0, 0xff, $old ^ (1 << int rand 8))[int rand 3];
            return Replace($data, $at, 1, chr $new);
        },
        sub {
            my $at = $offset->(shift, 2);
            my $width = (2, 4, 8)[int rand 3];
            my $value = (0, 1, 0x7fffffff, 0x80000000, 0xffffffff)[int rand 5];
            # (the same limits for a 2-byte size)
            $value = $value == 0x80000000 ? 0x8000 : $value & 0x7fff | $value >> 16 & 0x8000
                if $width == 2;
            my $new = pack({ 2 => 'n', 4 => 'N', 8 => 'Q>' }->{$width}, $value);
            $new = reverse $new if rand() < 0.5;
            return $at + $width > $size ? undef : Replace($data, $at, $width, $new);
        },
        sub {
            my $at = $offset->(shift, 1);
            my $width = 1 + int rand 32;
            my $bytes = substr($data, $at, $width);
            return rand() < 0.5 ? Replace($data, $at, length $bytes, '')
                                : Replace($data, $at, 0, $bytes);
        },
    );
    foreach my $k (0 .. $#kinds) {
        my $of = int(($opt{copies} + $k) / @kinds);
        for (my $n = 0; $n < $of; ++$n) {
            # draw again after a change that changes nothing or was made before
            # (a tiny file doesn't have enough different ones)
            for (1 .. 100) {
                my $edit = $size ? $kinds[$k]->($n, $of) : undef;
                next if not defined $edit or $seen{$edit}++;
                next if Damage($data, $edit) eq $data;
                push @edits, $edit;
                last;
            }
        }
    }
    return @edits;
}

sub Replace
{
    my ($data, $at, $length, $new) = @_;
    return "$at:" . unpack('H*', substr($data, $at, $length)) . '=' . unpack('H*', $new);
}

# Returns: the bytes of an edited copy
sub Damage
{
    my ($data, $edit) = @_;
    return $data if $edit eq 'none';
    return substr($data, 0, $1) if $edit =~ /^cut:(\d+)$/ and $1 <= length $data;
    my ($at, $old, $new) = $edit =~ /^(\d+):((?:[0-9a-f]{2})*)=((?:[0-9a-f]{2})*)$/
        or die "Not an edit of this image: $edit\n";
    ($old, $new) = map { pack 'H*', $_ } $old, $new;
    die "The image has other bytes at this offset: $edit\n"
        unless $at <= length $data and substr($data, $at, length $old) eq $old;
    substr($data, $at, length $old) = $new;
    return $data;
}

# Write a copy under the image's own name
# Returns: its path
sub WriteCopy
{
    my ($dir, $image, $data, $edit) = @_;
    my $path = "$dir/" . basename($image);
    open my $fh, '>:raw', $path or die "$path: $!\n";
    print $fh Damage($data, $edit);
    close $fh or die "$path: $!\n";
    # An access time after the change time stays as it is when the file is read
    # (Linux's relatime), so every reader sees the same one
    utime time + 3600, 1767225600, $path or die "$path: $!\n";
    ReadFile($path);
    return $path;
}

#------------------------------------------------------------------------------
# Start `-stay_open True -@ -` processes
# Inputs: numbers of engines, or -1 for ExifTool
# Returns: hash ref of the processes by number
sub Start
{
    my %session;
    foreach my $n (@_) {
        my @program = $n < 0 ? @exiftool : $engines[$n];
        my $errPath = "$tmp/stderr.$$.$n";
        pipe(my $childIn, my $in) or die "pipe: $!";
        pipe(my $out, my $childOut) or die "pipe: $!";
        open my $childErr, '>', $errPath or die "$errPath: $!\n";
        open my $err, '<:raw', $errPath or die "$errPath: $!\n";
        my $pid = fork;
        die "fork: $!" unless defined $pid;
        unless ($pid) {
            open STDIN, '<&', $childIn or POSIX::_exit(126);
            open STDOUT, '>&', $childOut or POSIX::_exit(126);
            open STDERR, '>&', $childErr or POSIX::_exit(126);
            # the environment of exiftool-vendored, and a fixed order for
            # Perl's hashes (as in tools/milestone1/lib/Milestone1/StayOpen.pm)
            %ENV = (LANG => 'C', PERL_HASH_SEED => 0, PERL_PERTURB_KEYS => 0);
            $ENV{EXIF_OXIDE_TEST_NEW_ENGINE} = 1 unless $n < 0;
            { exec { $program[0] } @program, qw(-stay_open True -@ -) }
            print STDERR "$program[0]: $!\n";
            POSIX::_exit(127);
        }
        binmode $_ foreach $in, $out;
        $in->autoflush(1);
        $session{$n} = { pid => $pid, in => $in, out => $out, err => $err, count => 0 };
    }
    return \%session;
}

sub Stop
{
    foreach my $process (values %{ $_[0] }) {
        next if $$process{gone};
        kill 'KILL', $$process{pid};
        waitpid $$process{pid}, 0;
    }
}

# Run the command on a file in every process of a session
# Returns: hash ref of the answers by number: { stdout, stderr }, and if there
#          was no answer, `failed` (crash, slow or large) and `why`
sub Ask
{
    my ($session, $path) = @_;
    local $SIG{PIPE} = 'IGNORE';    # (Receive sees that a process is gone)
    foreach my $process (values %$session) {
        ++$$process{count};
        print { $$process{in} } map { $_ eq '{file}' ? "$path\n" : "$_\n" } @argv,
            "-execute$$process{count}";
    }
    my $deadline = Time::HiRes::time() + $opt{seconds};
    return { map { $_ => Receive($$session{$_}, $deadline) } sort { $a <=> $b } keys %$session };
}

sub Receive
{
    my ($process, $deadline) = @_;
    my $ready = "{ready$$process{count}}\n";
    my %answer = (stdout => '');
    my $bits = '';
    vec($bits, fileno $$process{out}, 1) = 1;
    until ($answer{failed}) {
        if (select(my $readable = $bits, undef, undef, 0.05)) {
            my $n = sysread $$process{out}, $answer{stdout}, 1 << 16, length $answer{stdout};
            $answer{failed} = 'crash' unless $n;
            last if $answer{stdout} =~ s/(^|\n)\Q$ready\E\z/$1/;
        } elsif (Time::HiRes::time() > $deadline) {
            @answer{qw(failed why)} = ('slow', "over $opt{seconds} s");
        } elsif (IsLarge($process)) {
            last;
        }
    }
    @answer{qw(failed why)} = ('large', "over $opt{megabytes} MB")
        if not $answer{failed} and IsLarge($process);
    if ($answer{failed}) {
        kill 'KILL', $$process{pid} unless $answer{failed} eq 'crash';
        waitpid $$process{pid}, 0;
        $answer{why} //= 'exit status ' . ($? >> 8) . ', signal ' . ($? & 127);
        $$process{gone} = 1;
    }
    seek $$process{err}, 0, 1;    # clear the end-of-file state
    $answer{stderr} = do { local $/; readline $$process{err} } // '';
    # (src/cli/stay_open.rs catches a panic, and the session goes on)
    if ($answer{stderr} =~ /^Error: internal error: /m) {
        $answer{failed} = 'crash';
        $answer{why} = $answer{stderr} =~ /panicked at (\S+?):?$/m ? $1 : 'a panic';
    }
    return \%answer;
}

# The most memory that a process has used is over the limit
sub IsLarge
{
    my $process = shift;
    open my $fh, '<', "/proc/$$process{pid}/status" or return 0;
    while (my $line = <$fh>) {
        return $1 > $opt{megabytes} * 1024 if $line =~ /^VmHWM:\s*(\d+)/;
    }
    return 0;
}

# Run the command on one file in new processes, one after the other
sub AskAlone
{
    my ($path, @numbers) = @_;
    my %answers;
    foreach my $n (@numbers) {
        my $session = Start($n);
        $answers{$n} = Ask($session, $path)->{$n};
        Stop($session);
    }
    return \%answers;
}

#------------------------------------------------------------------------------
# What an engine's answer counts as
sub Class
{
    my ($engine, $exiftool) = @_;
    return 'exiftool-failed' if $$exiftool{failed};
    return $$engine{failed} if $$engine{failed};
    return 'unsupported' if $$engine{stdout} =~ /^\{unsupported\}/;
    return 'different' if $$engine{stderr} ne $$exiftool{stderr};
    return 'identical' if $$engine{stdout} eq $$exiftool{stdout};
    my @sorted = map { join "\n", sort map { s/,$//r } split /\n/, $$_{stdout} } $engine, $exiftool;
    return $sorted[0] eq $sorted[1] ? 'order' : 'different';
}

# Whether two engines give the same answer, or fail in the same way
sub SameAnswer
{
    my ($one, $two) = @_;
    return $$one{failed} eq $$two{failed} && $$one{why} eq $$two{why} if $$one{failed} and $$two{failed};
    return !$$one{failed} && !$$two{failed} && $$one{stdout} eq $$two{stdout} && $$one{stderr} eq $$two{stderr};
}

# The lines that only one of two answers has
sub DifferentLines
{
    my @answers = @_;
    my @sides;
    foreach my $answer (@answers) {
        my %lines;
        ++$lines{s/,$//r} foreach split /\n/, $$answer{stdout};
        ++$lines{"stderr: $_"} foreach split /\n/, $$answer{stderr};
        $lines{$$answer{failed} . ": $$answer{why}"} = 1 if $$answer{failed};
        push @sides, \%lines;
    }
    my @lines;
    foreach my $side (0, 1) {
        my ($mine, $other) = @sides[$side, 1 - $side];
        push @lines, map { ($side ? '> ' : '< ') . substr($_, 0, 400) }
            grep { ($$other{$_} || 0) < $$mine{$_} } sort keys %$mine;
    }
    return @lines;
}

# A short text that two findings with the same cause are likely to share
sub Signature
{
    my ($class, $answers, $n, $m) = @_;
    my ($mine, $other) = @$answers{$n, $m};
    return "$class: $$other{failed} $$other{why}, engine: "
        . ($$mine{failed} ? "$$mine{failed} $$mine{why}"
            : $$mine{stdout} =~ /^\{unsupported\}/ ? 'unsupported' : 'an answer') if $class eq 'exiftool-failed';
    return "$class: $$mine{why}" if $$mine{failed} and $class ne 'builds';
    return "$class: " . join(' and ', map { $$_{failed} ? "$$_{failed} $$_{why}" : 'an answer' } $mine, $other)
        if $$mine{failed} or $$other{failed};
    my %names;
    foreach (DifferentLines($mine, $other)) {
        ++$names{ /^. +"([^"]+)":/ ? $1 : s/\d+/N/gr =~ s/^. //r =~ s/^stderr: .*\K - .*//sr };
    }
    return join ' ', "$class:", sort keys %names;
}

#------------------------------------------------------------------------------
# Look for a smaller edit with the same finding
# Inputs: 0) the edit, 1) code ref: whether an edit shows the finding
# Returns: the edit
sub ReduceEdit
{
    my ($edit, $shows) = @_;
    my ($at, $old, $new) = $edit =~ /^(\d+):(.*)=(.*)$/ or return $edit;
    if (length $old == length $new) {
        # give the bytes their old values, one by one
        for (my $i = 0; $i < length $new; $i += 2) {
            my $try = $new;
            substr($try, $i, 2) = substr($old, $i, 2);
            $new = $try if $try ne $new and $try ne $old and $shows->("$at:$old=$try");
        }
        while (substr($old, 0, 2) eq substr($new, 0, 2)) {
            ++$at;
            substr($_, 0, 2) = '' foreach $old, $new;
        }
        while (substr($old, -2) eq substr($new, -2)) {
            substr($_, -2) = '' foreach $old, $new;
        }
        return "$at:$old=$new";
    }
    # remove or repeat fewer bytes
    my $bytes = $old . $new;
    my $make = sub { my ($i, $b) = @_; length $old ? "$i:$b=" : "$i:=$b" };
    while (length $bytes > 2) {
        if ($shows->($make->($at, substr($bytes, 0, -2)))) {
            substr($bytes, -2) = '';
        } elsif ($shows->($make->($at + (length $old ? 1 : 0), substr($bytes, 2)))) {
            ++$at if length $old;
            substr($bytes, 0, 2) = '';
        } else {
            last;
        }
    }
    return $make->($at, $bytes);
}

# Run edits of an image in one new session
# Returns: the answers for the last one
sub AskInSession
{
    my ($dir, $image, $data, $numbers, @edits) = @_;
    my $session = Start(@$numbers);
    my $answers;
    foreach my $edit (@edits) {
        $answers = Ask($session, WriteCopy($dir, $image, $data, $edit));
        last if grep { $$_{gone} } values %$session;
    }
    Stop($session);
    return $answers;
}

# Make a finding smaller
# Inputs: 0) scratch directory, 1) image, 2) its bytes, 3) the finding
sub Reduce
{
    my ($dir, $image, $data, $finding) = @_;
    # (the copy that is being compared stays as it is)
    $dir .= '/reduce';
    -d $dir or mkdir $dir or die "$dir: $!\n";
    my ($n, $m) = @$finding{qw(n m)};
    my $class = $$finding{class} =~ s/^session-//r;
    $class = 'different' if $class eq 'session';
    # (a session's difference has the class that it would have alone)
    my $shows = sub {
        my $answers = AskInSession($dir, $image, $data, [ $n, $m ], @_);
        my $now = $class ne 'builds' ? Class(@$answers{$n, $m})
            : SameAnswer(@$answers{$n, $m}) ? 'identical' : 'builds';
        return $isFinding{$now} && Signature($now, $answers, $n, $m) eq $$finding{alike};
    };
    my @edits = @{ $$finding{edits} };
    my $last = pop @edits;
    if (@edits) {
        # one earlier file is usually enough
        foreach my $edit (reverse @edits) {
            next unless $shows->($edit, $last);
            @edits = ($edit);
            last;
        }
        return @edits, $last if @edits > 1;
        @edits = ReduceEdit($edits[0], sub { $shows->($_[0], $last) });
    }
    return @edits, ReduceEdit($last, sub { $shows->(@edits, $_[0]) });
}

#------------------------------------------------------------------------------
# Compare an image and its copies
# Inputs: 0) scratch directory, 1) image
# Returns: hash ref: counts by engine and class, and the findings
sub CompareImage
{
    my ($dir, $image) = @_;
    my $data = ReadFile($image);
    my (@findings, @counts, %reduced);
    my $add = sub {
        my ($class, $answers, $n, $m, @edits) = @_;
        my $told = $class =~ /^session/ ? Class(@$answers{$n, $m}) : $class;
        my %finding = (
            image => basename($image), class => $class, n => $n, m => $m, edits => \@edits,
            alike => Signature($told, $answers, $n, $m),
            lines => [ DifferentLines(@$answers{$n, $m}) ],
        );
        # the first finding of each kind in the image stands for the others
        $finding{reduced} = $isFinding{$class} ? [ Reduce($dir, $image, $data, \%finding) ] : [ $edits[-1] ]
            unless $reduced{"$class $n $finding{alike}"}++;
        push @findings, \%finding;
    };
    my @numbers = (0 .. $#engines, -1);
    my $session = Start(@numbers);
    my @edits;    # in this session
    foreach my $edit ('none', MakeEdits($image, $data)) {
        push @edits, $edit;
        my $path = WriteCopy($dir, $image, $data, $edit);
        my $answers = Ask($session, $path);
        my %alone;
        my $restart = grep { $$_{gone} } values %$session;
        my $askAlone = sub {
            $alone{$_} //= AskAlone($path, $_)->{$_} foreach @_;
        };
        foreach my $n (0 .. $#engines) {
            my $class = Class(@$answers{$n, -1});
            if ($class ne 'identical'
                and ($class ne 'unsupported' or $$answers{$n}{stderr} =~ $sessionRule)) {
                $askAlone->($n, -1);
                my $only = Class(@alone{$n, -1});
                if ($only ne 'identical' and $only ne 'unsupported') {
                    $class = $only;
                    $add->($class, \%alone, $n, -1, $edit);
                } elsif ($isFinding{$class}) {
                    $class = $class eq 'order' ? 'session-order' : 'session';
                    $restart = 1;
                    $add->($class, $answers, $n, -1, @edits);
                } else {
                    $class = $only;
                }
            }
            # (an image that the engine doesn't answer isn't damaged)
            if ($edit eq 'none' and $n == 0 and $class eq 'unsupported') {
                Stop($session);
                return undef;
            }
            # (the counts are of damaged copies)
            ++$counts[$n]{$class} unless $edit eq 'none';
        }
        foreach my $n (1 .. $#engines) {
            next if SameAnswer(@$answers{0, $n});
            $askAlone->(0, $n);
            next if SameAnswer(@alone{0, $n});
            ++$counts[$n]{builds};
            $add->('builds', \%alone, 0, $n, $edit);
        }
        if ($restart) {
            Stop($session);
            $session = Start(@numbers);
            @edits = ();
        }
    }
    Stop($session);
    return { counts => \@counts, findings => \@findings };
}

#------------------------------------------------------------------------------
# Compare all images and print the counts
# Returns: exit status: 1 if there are findings
sub RunImages
{
    local $| = 1;
    my (%running, %result);
    my @waiting = @images;
    while (@waiting or %running) {
        while (@waiting and keys %running < $opt{jobs}) {
            my $image = shift @waiting;
            my $pid = fork;
            die "fork: $!" unless defined $pid;
            unless ($pid) {
                my $dir = "$tmp/$$";
                mkdir $dir or die "$dir: $!\n";
                my $result = eval { $json->encode({ result => CompareImage($dir, $image) }) };
                print STDERR basename($image), ": $@" unless defined $result;
                if (defined $result) {
                    open my $fh, '>:raw', "$dir.json" or die "$dir.json: $!\n";
                    print $fh $result;
                    close $fh or die "$dir.json: $!\n";
                }
                POSIX::_exit(defined $result ? 0 : 2);    # (the parent removes $tmp)
            }
            $running{$pid} = $image;
        }
        my $pid = wait;
        my $image = delete $running{$pid} // next;
        die "Stopped at ", basename($image), "\n" if $?;
        $result{$image} = $json->decode(ReadFile("$tmp/$pid.json"))->{result};
    }
    my (%table, @findings);
    my $native = 0;
    foreach my $image (@images) {
        my $result = $result{$image} or next;
        ++$native;
        my $type = basename($image) =~ /\.(\w+)$/ ? lc $1 : 'none';
        push @findings, @{ $$result{findings} };
        foreach my $n (0 .. $#engines) {
            my $counts = $$result{counts}[$n];
            foreach my $row ($type, 'total') {
                my $cells = $table{$n}{$row} //= { };
                ++$$cells{images};
                $$cells{$_} += $$counts{$_} foreach keys %$counts;
            }
        }
    }
    print "command $opt{command}, seed $opt{seed}, $opt{copies} copies and the cuts in the ",
        "first 64 bytes; ", scalar(@images), " images, $native native\n";
    foreach my $n (0 .. $#engines) {
        print "\nengine $engines[$n]\n";
        my @columns = ('images', @classes, $n ? 'builds' : ());
        print join("\t", 'type', @columns), "\n";
        foreach my $row ((sort grep { $_ ne 'total' } keys %{ $table{$n} }), 'total') {
            print join("\t", $row, map { $table{$n}{$row}{$_} || 0 } @columns), "\n";
        }
    }
    my %groups;
    foreach (@findings) {
        push @{ $groups{"engine $$_{n}: " . ($$_{class} =~ /^session/ ? "$$_{class}: " : '')
            . $$_{alike}} }, $_;
    }
    my $total = grep { $isFinding{$$_{class}} } @findings;
    print "\n$total findings; kinds, with the copies on which ExifTool failed:\n";
    foreach my $kind (sort { @{ $groups{$b} } <=> @{ $groups{$a} } || $a cmp $b } keys %groups) {
        my $first = $groups{$kind}[0];
        my %in = map { $$_{image} => 1 } @{ $groups{$kind} };
        print scalar(@{ $groups{$kind} }), "\t$kind\n\tin: ", join(' ', sort keys %in),
            "\n\t$$first{image} ", join(' then ', @{ $$first{reduced} }), "\n";
    }
    if (defined $opt{out}) {
        mkdir $opt{out} unless -d $opt{out};
        open my $fh, '>:raw', "$opt{out}/findings.jsonl" or die "$opt{out}/findings.jsonl: $!\n";
        print $fh $json->encode($_), "\n" foreach @findings;
        close $fh or die "$opt{out}/findings.jsonl: $!\n";
    }
    return $total ? 1 : 0;
}

# Run the --edit edits of one image, and print the differences
# Returns: exit status: 1 if there are any
sub RunEdits
{
    die "--edit takes one image\n" unless @images == 1;
    my $image = $images[0];
    my $data = ReadFile($image);
    my @edits = @{ $opt{edit} };
    my $found = 0;
    foreach my $pair ((map { [ $_, -1 ] } 0 .. $#engines), (map { [ 0, $_ ] } 1 .. $#engines)) {
        my ($n, $m) = @$pair;
        my @use = @edits;
        my $answers = AskInSession($tmp, $image, $data, $pair, @use);
        my $class = $m < 0 ? Class(@$answers{$n, $m})
            : SameAnswer(@$answers{$n, $m}) ? 'identical' : 'builds';
        if ($opt{reduce} and $isFinding{$class}) {
            @use = Reduce($tmp, $image, $data, {
                class => $class, n => $n, m => $m, edits => \@use,
                alike => Signature($class, $answers, $n, $m),
            });
            $answers = AskInSession($tmp, $image, $data, $pair, @use);
        }
        print "$engines[$n] (<) and ", $m < 0 ? 'ExifTool' : $engines[$m], " (>), ",
            join(' then ', @use), ": $class\n";
        next if $class eq 'identical';
        if ($class eq 'unsupported') {
            print $$answers{$n}{stderr};
            next;
        }
        ++$found if $isFinding{$class};
        print "$_\n" foreach DifferentLines(@$answers{$n, $m});
        next if DifferentLines(@$answers{$n, $m});
        print $$answers{$n}{failed} ? "both $$answers{$n}{failed}: $$answers{$n}{why}\n"
            : "(the same lines in another order)\n";
    }
    return $found ? 1 : 0;
}
