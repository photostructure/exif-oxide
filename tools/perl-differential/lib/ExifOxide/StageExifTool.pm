#------------------------------------------------------------------------------
# File:         ExifOxide/StageExifTool.pm
#
# Description:  Copy vendored ExifTool to a staging directory and patch its
#               eval sites to call ExifOxide::PerlTrace
#
# Notes:        third-party/exiftool is never modified. Each patch replaces
#               text that must occur exactly once in its file and keeps every
#               line on the same line number, so __LINE__, warning text and
#               the file:line of anonymous subs match the vendored copy. A
#               release whose text no longer matches fails staging loudly;
#               update the table below by reading the new eval site.
#------------------------------------------------------------------------------

package ExifOxide::StageExifTool;

use strict;
use warnings;

use Cwd qw(abs_path);
use Digest::SHA ();
use File::Basename qw(dirname);
use File::Copy qw(copy);
use File::Find qw(find);
use File::Path qw(make_path remove_tree);
use File::Temp qw(tempdir);

my $B = 'ExifOxide::PerlTrace::Begin';
my $E = 'ExifOxide::PerlTrace::End';

# Perl source for the eval kind: a literal name, or a variable such as $convType
sub KindCode
{
    my $kind = shift;
    return $kind =~ /^\$/ ? $kind : "'$kind'";
}

# Wrap a value-context eval: "eval EXPR" becomes End(Begin(...), scalar(eval EXPR))
sub Wrap
{
    my ($kind, $site, $et, $exprVar, $tagInfo, $inputs, $evalText) = @_;
    return "$E($B(" . KindCode($kind) . ", '$site', $et, $exprVar, $tagInfo, {$inputs}), scalar($evalText))";
}

# Wrap a void-context eval in a do block so the eval keeps its void context
sub WrapVoid
{
    my ($kind, $site, $et, $exprVar, $tagInfo, $inputs, $evalText) = @_;
    return "do { my \$exifOxideTraceFrame = $B(" . KindCode($kind) .
           ", '$site', $et, $exprVar, $tagInfo, {$inputs}); $evalText; $E(\$exifOxideTraceFrame) };";
}

my $getValue = 'Image::ExifTool::GetValue';
my $rawConvInputs = q{'$val'=>\$val, '$tag'=>\$tag, '$priority'=>\$priority, '@grps'=>\@grps};

# [ file, original text (must occur once), replacement (same number of lines) ]
our @PATCHES = (
    [ 'lib/Image/ExifTool.pm',
      "use strict;\nrequire 5.004;",
      "use strict; use ExifOxide::PerlTrace ();\nrequire 5.004;" ],
    # GetValue: PrintConv/ValueConv code ref, expression, OTHER and hash lookup
    [ 'lib/Image/ExifTool.pm',
      "                    if (ref \$conv eq 'CODE') {\n                        \$value = &\$conv(\$val, \$self);",
      "                    if (ref \$conv eq 'CODE') {\n                        \$value = " .
        Wrap('$convType', $getValue, '$self', '$conv', '$tagInfo', q{'$val'=>\$val}, '&$conv($val, $self)') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "                        #### eval ValueConv/PrintConv (\$val, \$self, \@val, \@prt, \@raw)\n" .
      "                        \$value = eval \$conv;",
      "                        #### eval ValueConv/PrintConv (\$val, \$self, \@val, \@prt, \@raw)\n" .
      "                        \$value = " . Wrap('$convType', $getValue, '$self', '$conv', '$tagInfo',
        q{'$val'=>\$val, '@val'=>\@val, '@prt'=>\@prt, '@raw'=>\@raw}, 'eval $conv') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "                                \$value = &{\$\$conv{OTHER}}(\$val, undef, \$conv);",
      "                                \$value = " . Wrap('OTHER', $getValue, '$self', '$$conv{OTHER}', '$tagInfo',
        q{'$val'=>\$val}, '&{$$conv{OTHER}}($val, undef, $conv)') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "            last unless \$vals;",
      "            ExifOxide::PerlTrace::Lookup(\$convType, '$getValue', \$conv, \$tagInfo, \$val, \$value) " .
        "if ref \$conv eq 'HASH'; last unless \$vals;" ],
    [ 'lib/Image/ExifTool.pm',
      "        #### eval Filter (\$_, \$self)\n        eval \$filter;",
      "        #### eval Filter (\$_, \$self)\n        " .
        WrapVoid('Filter', 'Image::ExifTool::Filter', '$self', '$filter', 'undef', q{'$_'=>\$_}, 'eval $filter') ],
    [ 'lib/Image/ExifTool.pm',
      "            unless (eval \$condition) {",
      "            unless (" . Wrap('Condition', 'Image::ExifTool::GetTagInfo', '$self', '$condition', '$tagInfo',
        q{'$valPt'=>\$valPt, '$format'=>\$format, '$count'=>\$count}, 'eval $condition') . ') {' ],
    # HandleTag: RawConv of a SubDirectory tag, and SubDirectory Start
    [ 'lib/Image/ExifTool.pm',
      "                if (ref \$conv eq 'CODE') {\n                    \$val = &\$conv(\$val, \$self);",
      "                if (ref \$conv eq 'CODE') {\n                    \$val = " .
        Wrap('RawConv', 'Image::ExifTool::HandleTag', '$self', '$conv', '$tagInfo', q{'$val'=>\$val},
        '&$conv($val, $self)') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "                    #### eval RawConv (\$self, \$val, \$tag, \$tagInfo, \$priority, \@grps)\n" .
      "                    \$val = eval \$conv;",
      "                    #### eval RawConv (\$self, \$val, \$tag, \$tagInfo, \$priority, \@grps)\n" .
      "                    \$val = " . Wrap('RawConv', 'Image::ExifTool::HandleTag', '$self', '$conv', '$tagInfo',
        $rawConvInputs, 'eval $conv') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "                my \$off = eval \$\$subdir{Start};",
      "                my \$off = " . Wrap('Start', 'Image::ExifTool::HandleTag', '$self', '$$subdir{Start}',
        '$tagInfo', q{'$valuePtr'=>\$valuePtr}, 'eval $$subdir{Start}') . ';' ],
    # FoundTag: record tags found while an expression runs, then RawConv
    [ 'lib/Image/ExifTool.pm',
      "sub FoundTag(\$\$\$;\@)\n{\n    local \$_;\n    my (\$self, \$tagInfo, \$value, \@grps) = \@_;",
      "sub FoundTag(\$\$\$;\@)\n{\n    local \$_;\n    my (\$self, \$tagInfo, \$value, \@grps) = \@_; " .
        "ExifOxide::PerlTrace::FoundTag(\$self, \$tagInfo, \$value);" ],
    [ 'lib/Image/ExifTool.pm',
      "        if (ref \$conv eq 'CODE') {\n            \$value = &\$conv(\$value, \$self);",
      "        if (ref \$conv eq 'CODE') {\n            \$value = " .
        Wrap('RawConv', 'Image::ExifTool::FoundTag', '$self', '$conv', '$tagInfo', q{'$val'=>\$value},
        '&$conv($value, $self)') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "            #### eval RawConv (\$self, \$val, \$tag, \$tagInfo, \$priority, \@grps)\n" .
      "            \$value = eval \$conv;",
      "            #### eval RawConv (\$self, \$val, \$tag, \$tagInfo, \$priority, \@grps)\n" .
      "            \$value = " . Wrap('RawConv', 'Image::ExifTool::FoundTag', '$self', '$conv', '$tagInfo',
        $rawConvInputs . q{, '@val'=>\@val}, 'eval $conv') . ';' ],
    # ProcessBinaryData
    [ 'lib/Image/ExifTool.pm',
      "                #### eval Format size (%val, \$size, \$varSize, \$self)\n                \$count = eval \$count;",
      "                #### eval Format size (%val, \$size, \$varSize, \$self)\n                \$count = " .
        Wrap('Format size', 'Image::ExifTool::ProcessBinaryData', '$self', '$count', '$tagInfo',
        q{'%val'=>\%val, '$size'=>\$size, '$varSize'=>\$varSize}, 'eval $count') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "            eval \$\$tagInfo{Hook};",
      '            ' . WrapVoid('Hook', 'Image::ExifTool::ProcessBinaryData', '$self', '$$tagInfo{Hook}', '$tagInfo',
        q{'$format'=>\$format, '$varSize'=>\$varSize, '$size'=>\$size, '$dataPt'=>\$dataPt, '$pos'=>\$pos},
        'eval $$tagInfo{Hook}') ],
    [ 'lib/Image/ExifTool.pm',
      "                \$subdirBase = eval(\$\$subdir{Base}) + \$base;",
      "                \$subdirBase = " . Wrap('Base', 'Image::ExifTool::ProcessBinaryData', '$self', '$$subdir{Base}',
        '$tagInfo', q{'$start'=>\$start, '$base'=>\$base}, 'eval($$subdir{Base})') . ' + $base;' ],
    [ 'lib/Image/ExifTool.pm',
      "                \$start = eval(\$start);",
      "                \$start = " . Wrap('Start', 'Image::ExifTool::ProcessBinaryData', '$self', '$start', '$tagInfo',
        q{'$val'=>\$val, '$dirStart'=>\$dirStart}, 'eval($start)') . ';' ],
    [ 'lib/Image/ExifTool.pm',
      "            \$val += \$base + \$\$self{BASE} if eval \$\$tagInfo{IsOffset};",
      "            \$val += \$base + \$\$self{BASE} if " . Wrap('IsOffset', 'Image::ExifTool::ProcessBinaryData', '$self',
        '$$tagInfo{IsOffset}', '$tagInfo', q{'$val'=>\$val}, 'eval $$tagInfo{IsOffset}') . ';' ],
    # Exif::ProcessExif
    [ 'lib/Image/ExifTool/Exif.pm',
      "                eval \$\$dirInfo{FixOffsets};",
      '                ' . WrapVoid('FixOffsets', 'Image::ExifTool::Exif::ProcessExif', '$et', '$$dirInfo{FixOffsets}',
        'undef', q{'$valuePtr'=>\$valuePtr, '$valEnd'=>\$valEnd, '$size'=>\$size, '$tagID'=>\$tagID, '$wFlag'=>\$wFlag},
        'eval $$dirInfo{FixOffsets}') ],
    [ 'lib/Image/ExifTool/Exif.pm',
      "                        my \$newBase = eval \$\$tagInfo{ChangeBase};",
      "                        my \$newBase = " . Wrap('ChangeBase', 'Image::ExifTool::Exif::ProcessExif', '$et',
        '$$tagInfo{ChangeBase}', '$tagInfo', q{'$dirStart'=>\$dirStart, '$dataPos'=>\$dataPos},
        'eval $$tagInfo{ChangeBase}') . ';' ],
    [ 'lib/Image/ExifTool/Exif.pm',
      "                    my \$newStart = eval(\$\$subdir{Start});",
      "                    my \$newStart = " . Wrap('Start', 'Image::ExifTool::Exif::ProcessExif', '$et', '$$subdir{Start}',
        '$tagInfo', q{'$valuePtr'=>\$valuePtr, '$val'=>\$val}, 'eval($$subdir{Start})') . ';' ],
    [ 'lib/Image/ExifTool/Exif.pm',
      "                    \$subdirBase = eval(\$\$subdir{Base}) + \$base;",
      "                    \$subdirBase = " . Wrap('Base', 'Image::ExifTool::Exif::ProcessExif', '$et', '$$subdir{Base}',
        '$tagInfo', q{'$start'=>\$start, '$base'=>\$base}, 'eval($$subdir{Base})') . ' + $base;' ],
    [ 'lib/Image/ExifTool/Exif.pm',
      "                    my \$pos = eval \$\$subdir{OffsetPt};",
      "                    my \$pos = " . Wrap('OffsetPt', 'Image::ExifTool::Exif::ProcessExif', '$et',
        '$$subdir{OffsetPt}', '$tagInfo', q{'$valuePtr'=>\$valuePtr}, 'eval $$subdir{OffsetPt}') . ';' ],
    [ 'lib/Image/ExifTool/Exif.pm',
      "                my \$ok = 0;\n                if (defined \$\$subdir{Validate} and not eval \$\$subdir{Validate}) {",
      "                my \$ok = 0;\n                if (defined \$\$subdir{Validate} and not " .
        Wrap('Validate', 'Image::ExifTool::Exif::ProcessExif', '$et', '$$subdir{Validate}', '$tagInfo',
        q{'$val'=>\$val, '$dirData'=>\$dirData, '$subdirStart'=>\$subdirStart, '$size'=>\$size},
        'eval $$subdir{Validate}') . ') {' ],
    [ 'lib/Image/ExifTool/Exif.pm',
      "        if (\$\$tagInfo{IsOffset} and eval \$\$tagInfo{IsOffset}) {",
      "        if (\$\$tagInfo{IsOffset} and " . Wrap('IsOffset', 'Image::ExifTool::Exif::ProcessExif', '$et',
        '$$tagInfo{IsOffset}', '$tagInfo', q{'$val'=>\$val}, 'eval $$tagInfo{IsOffset}') . ') {' ],
    [ 'lib/Image/ExifTool/Exif.pm',
      "                \$offsetBase += eval \$\$tagInfo{WrongBase} || 0;",
      "                \$offsetBase += " . Wrap('WrongBase', 'Image::ExifTool::Exif::ProcessExif', '$et',
        '$$tagInfo{WrongBase}', '$tagInfo', '', 'eval $$tagInfo{WrongBase}') . ' || 0;' ],
    # maker notes and other formats
    [ 'lib/Image/ExifTool/Canon.pm',
      "                #### eval Format (%val, \$size)\n                \$count = eval \$count;",
      "                #### eval Format (%val, \$size)\n                \$count = " .
        Wrap('Format', 'Image::ExifTool::Canon::ProcessSerialData', '$et', '$count', '$tagInfo',
        q{'%val'=>\%val, '$size'=>\$size}, 'eval $count') . ';' ],
    [ 'lib/Image/ExifTool/MakerNotes.pm',
      "                \$newStart = eval(\$\$subdir{Start});",
      "                \$newStart = " . Wrap('Start', 'Image::ExifTool::MakerNotes::LocateIFD', '$et', '$$subdir{Start}',
        '$tagInfo', q{'$valuePtr'=>\$valuePtr}, 'eval($$subdir{Start})') . ';' ],
    [ 'lib/Image/ExifTool/MakerNotes.pm',
      "                my \$baseShift = eval(\$\$subdir{Base});",
      "                my \$baseShift = " . Wrap('Base', 'Image::ExifTool::MakerNotes::LocateIFD', '$et', '$$subdir{Base}',
        '$tagInfo', q{'$start'=>\$start, '$base'=>\$base}, 'eval($$subdir{Base})') . ';' ],
    [ 'lib/Image/ExifTool/MakerNotes.pm',
      "                \$ifdOffsetPos = eval(\$\$subdir{OffsetPt}) - \$dirStart;",
      "                \$ifdOffsetPos = " . Wrap('OffsetPt', 'Image::ExifTool::MakerNotes::LocateIFD', '$et',
        '$$subdir{OffsetPt}', '$tagInfo', q{'$valuePtr'=>\$valuePtr}, 'eval($$subdir{OffsetPt})') . ' - $dirStart;' ],
    [ 'lib/Image/ExifTool/RIFF.pm',
      "                    \$newBase = eval \$newBase;",
      "                    \$newBase = " . Wrap('Base', 'Image::ExifTool::RIFF::ProcessChunks', '$et', '$newBase',
        '$tagInfo', q{'$start'=>\$start}, 'eval $newBase') . ';' ],
    [ 'lib/Image/ExifTool/Jpeg2000.pm',
      "                \$subdirStart = eval(\$\$subdir{Start});",
      "                \$subdirStart = " . Wrap('Start', 'Image::ExifTool::Jpeg2000::ProcessJpeg2000Box', '$et',
        '$$subdir{Start}', '$tagInfo', q{'$valuePtr'=>\$valuePtr, '$dataPt'=>\$dataPt}, 'eval($$subdir{Start})') . ';' ],
    [ 'lib/Image/ExifTool/CanonRaw.pm',
      "            #### eval Start ()\n            \$subdirStart = eval \$\$subdir{Start} if \$\$subdir{Start};",
      "            #### eval Start ()\n            \$subdirStart = " . Wrap('Start', 'Image::ExifTool::CanonRaw::ProcessCanonRaw',
        '$et', '$$subdir{Start}', '$tagInfo', '', 'eval $$subdir{Start}') . ' if $$subdir{Start};' ],
    [ 'lib/Image/ExifTool/CanonRaw.pm',
      "            #### eval Validate (\$dirData, \$subdirStart, \$size)\n" .
      "            if (defined \$\$subdir{Validate} and not eval \$\$subdir{Validate}) {",
      "            #### eval Validate (\$dirData, \$subdirStart, \$size)\n" .
      "            if (defined \$\$subdir{Validate} and not " . Wrap('Validate',
        'Image::ExifTool::CanonRaw::ProcessCanonRaw', '$et', '$$subdir{Validate}', '$tagInfo',
        q{'$dirData'=>\$dirData, '$subdirStart'=>\$subdirStart, '$size'=>\$size}, 'eval $$subdir{Validate}') . ') {' ],
    [ 'lib/Image/ExifTool/ICC_Profile.pm',
      "            if (defined \$\$subdir{Validate} and not eval \$\$subdir{Validate}) {",
      "            if (defined \$\$subdir{Validate} and not " . Wrap('Validate',
        'Image::ExifTool::ICC_Profile::ProcessICC_Profile', '$et', '$$subdir{Validate}', '$tagInfo',
        q{'$type'=>\$type}, 'eval $$subdir{Validate}') . ') {' ],
    # (no "#### eval" comment upstream; $start and $dataPos are what Base strings use here)
    [ 'lib/Image/ExifTool/QuickTime.pm',
      "                        \$dPos -= eval \$\$subdir{Base};",
      "                        \$dPos -= " . Wrap('Base', 'Image::ExifTool::QuickTime::ProcessMOV', '$et',
        '$$subdir{Base}', '$tagInfo', q{'$start'=>\$start, '$dataPos'=>\$dataPos}, 'eval $$subdir{Base}') . ';' ],
    [ 'lib/Image/ExifTool/Validate.pm',
      "        my \$wrn = eval \$\$tagInfo{Validate};",
      "        my \$wrn = " . Wrap('Validate', 'Image::ExifTool::Validate::ValidateRaw', '$self',
        '$$tagInfo{Validate}', '$tagInfo', q{'$val'=>\$val}, 'eval $$tagInfo{Validate}') . ';' ],
);

#------------------------------------------------------------------------------
# The staged copy of an ExifTool tree, made on first use and shared by every
# later run in this checkout, so a run leaves nothing behind however it ends,
# unless it is killed while making the copy. Nothing may write to the copy.
# Inputs: 0) ExifTool root (contains exiftool and lib/)
# Returns: the copy's root, named by a digest of all that goes into it
sub SharedCopy
{
    my $src = abs_path(shift);
    my $lib = abs_path(dirname(__FILE__));
    my $root = abs_path("$lib/../../../..") . '/.cache/perl-differential/staged';
    my @files = ("$src/exiftool", "$lib/PerlTrace.pm", "$lib/StageExifTool.pm");
    find({ no_chdir => 1, wanted => sub { push @files, $_ if -f } }, "$src/lib");
    my %path = map { s/^(?:\Q$src\E|\Q$lib\E)\///r => $_ } @files;
    my $sha = Digest::SHA->new(256);
    foreach my $name (sort keys %path) {
        $sha->add($name, "\0", Digest::SHA->new(256)->addfile($path{$name}, 'b')->digest);
    }
    my $copy = "$root/" . $sha->hexdigest;
    return $copy if -d $copy;
    # another run may be making the same copy, so make it aside, rename it, and
    # remove what is left now: a run is often killed as soon as it has answered
    make_path($root);
    my $new = tempdir('new-XXXXXX', DIR => $root, CLEANUP => 1);
    Stage($src, "$new/copy");
    rename("$new/copy", $copy) or -d $copy or die "rename to $copy: $!\n";
    remove_tree($new);
    return $copy;
}

#------------------------------------------------------------------------------
# Stage a patched copy
# Inputs: 0) vendored ExifTool root (contains exiftool and lib/),
#         1) destination directory (created; must not already contain a copy)
# Returns: nothing; dies on any mismatch
sub Stage
{
    my ($src, $dest) = @_;
    die "Not an ExifTool root: $src\n" unless -f "$src/exiftool" and -f "$src/lib/Image/ExifTool.pm";
    die "Staging directory already has a copy: $dest\n" if -e "$dest/lib";
    make_path($dest);
    system('cp', '-a', "$src/lib", "$src/exiftool", $dest) == 0
        or die "cp of $src to $dest failed\n";
    my $traceSrc = dirname(__FILE__) . '/PerlTrace.pm';
    make_path("$dest/lib/ExifOxide");
    copy($traceSrc, "$dest/lib/ExifOxide/PerlTrace.pm") or die "copy $traceSrc: $!\n";

    my %byFile;
    push @{$byFile{$$_[0]}}, $_ foreach @PATCHES;
    foreach my $file (sort keys %byFile) {
        my $path = "$dest/$file";
        open(my $in, '<', $path) or die "Can't read $path: $!\n";
        binmode $in;
        my $text = do { local $/; <$in> };
        close $in;
        foreach my $patch (@{$byFile{$file}}) {
            my (undef, $old, $new) = @$patch;
            my $count = () = $text =~ /\Q$old\E/g;
            die "Patch site in $file found $count times (expected once):\n$old\n" unless $count == 1;
            die "Patch for $file changes the line count:\n$old\n"
                unless ($old =~ tr/\n//) == ($new =~ tr/\n//);
            my $pos = index($text, $old);
            substr($text, $pos, length $old) = $new;
        }
        open(my $out, '>', $path) or die "Can't write $path: $!\n";
        binmode $out;
        print $out $text or die "Can't write $path: $!\n";
        close $out or die "Can't write $path: $!\n";
    }
}

1;
