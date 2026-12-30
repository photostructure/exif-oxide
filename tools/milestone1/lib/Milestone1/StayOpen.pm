#------------------------------------------------------------------------------
# File:         StayOpen.pm
#
# Description:  Drive one `-stay_open True -@ -` process, as exiftool-vendored
#               does: one argument per stdin line, then -executeN, then read
#               stdout up to the {readyN} line
#
# Notes:        The child's stderr goes to a file; after each {readyN} the
#               bytes added since the previous command are that command's
#               stderr (ExifTool and the exif-oxide CLI flush stderr before
#               printing the ready token).
#------------------------------------------------------------------------------
package Milestone1::StayOpen;

use strict;
use warnings;

use IO::Handle ();
use POSIX ();
use Time::HiRes ();

# a command that takes longer than this is a hang, not a result
use constant COMMAND_TIMEOUT_SECONDS => 300;

# The environment exiftool-vendored gives ExifTool (LANG=C and nothing else),
# plus a fixed Perl hash seed so Perl's output is reproducible
use constant CHILD_ENV => { LANG => 'C', PERL_HASH_SEED => '0', PERL_PERTURB_KEYS => '0' };

#------------------------------------------------------------------------------
# Inputs: 0) class, 1) array ref: the program and its arguments before
#         "-stay_open True -@ -", 2) file to collect the child's stderr in
sub new
{
    my ($class, $program, $stderrPath) = @_;
    # a stale file could be read before the child truncates it
    unlink $stderrPath;
    die "cannot remove $stderrPath\n" if -e $stderrPath;
    pipe(my $childIn, my $toChild) or die "pipe: $!";
    pipe(my $fromChild, my $childOut) or die "pipe: $!";
    my $pid = fork;
    die "fork: $!" unless defined $pid;
    unless ($pid) {
        close $toChild;
        close $fromChild;
        open(STDIN, '<&', $childIn) or POSIX::_exit(126);
        open(STDOUT, '>&', $childOut) or POSIX::_exit(126);
        open(STDERR, '>', $stderrPath) or POSIX::_exit(126);
        %ENV = %{ CHILD_ENV() };
        { exec { $$program[0] } @$program, '-stay_open', 'True', '-@', '-' }
        print STDERR "exec $$program[0]: $!\n";
        POSIX::_exit(127);
    }
    close $childIn;
    close $childOut;
    $toChild->autoflush(1);
    # wait for the child to create the stderr file
    for (my $i = 0; not -e $stderrPath; ++$i) {
        die "$$program[0] did not start\n" if $i > 500;
        Time::HiRes::sleep(0.01);
    }
    open(my $stderr, '<', $stderrPath) or die "open $stderrPath: $!";
    return bless { pid => $pid, in => $toChild, out => $fromChild, err => $stderr,
                   program => $$program[0], count => 0 }, $class;
}

#------------------------------------------------------------------------------
# Run one command
# Inputs: 0) self, 1) array ref of arguments (none may contain a newline)
# Returns: { stdout, stderr, seconds }; dies if the process exits or hangs
sub Run
{
    my ($self, $args) = @_;
    my $n = ++$$self{count};
    foreach (@$args) {
        die "argument contains a newline: $_\n" if /\n/;
    }
    # a child that exits makes the write fail instead of killing us
    local $SIG{PIPE} = 'IGNORE';
    my $start = Time::HiRes::time();
    print { $$self{in} } map("$_\n", @$args), "-execute$n\n" or die "write to $$self{program}: $!\n";
    my $stdout = '';
    my $ready = "{ready$n}\n";
    local $SIG{ALRM} = sub { die "$$self{program} gave no {ready$n} in " . COMMAND_TIMEOUT_SECONDS . " s\n" };
    alarm COMMAND_TIMEOUT_SECONDS;
    for (;;) {
        my $line = readline($$self{out});
        unless (defined $line) {
            alarm 0;
            die "$$self{program} exited before {ready$n}; stdout so far:\n$stdout\nstderr:\n" . $self->ReadStderr;
        }
        last if $line eq $ready;
        $stdout .= $line;
    }
    alarm 0;
    my $seconds = Time::HiRes::time() - $start;
    return { stdout => $stdout, stderr => $self->ReadStderr, seconds => $seconds };
}

# Returns: stderr bytes written since the last call
sub ReadStderr
{
    my $self = shift;
    my $fh = $$self{err};
    seek($fh, 0, 1);    # clear EOF so new bytes are seen
    local $/;
    my $bytes = readline($fh);
    return $bytes // '';
}

#------------------------------------------------------------------------------
# End the process
# Returns: its exit status ($?); ExifTool exits 1 when any command had an error
sub Close
{
    my $self = shift;
    local $SIG{PIPE} = 'IGNORE';
    print { $$self{in} } "-stay_open\nFalse\n";
    close $$self{in};
    close $$self{out};
    waitpid($$self{pid}, 0);
    return $?;
}

1;
