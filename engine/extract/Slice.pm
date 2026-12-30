# Which ExifTool modules the engine's tables come from, and how they are loaded.
#
# Shared by extract_tables.pl (the emitter) and validate_tables.pl (the check),
# so both see the same post-load state. Everything else in the two scripts is
# written separately.
package Slice;

use strict;
use warnings;
use FindBin qw($Bin);
use Cwd ();

our $EXIFTOOL_LIB = Cwd::abs_path("$Bin/../../third-party/exiftool/lib")
  // die "No ExifTool lib beside $Bin\n";

# Modules (or .pl files under lib) required after Image::ExifTool, in this
# order. The milestone-1 slice: EXIF, GPS, maker-note dispatch, Canon, and the
# JPEG segment tables; plus what the exiftool script loads for
# `-j -struct -G`: XMPStruct.pl (which uses XMP.pm, whose Composite tags
# reach every BuildCompositeTags run) and Shortcuts.pm (ExpandShortcuts).
# XMP2.pl holds XMP tables that GetTagTable loads on demand; loading it
# changes none of XMP.pm's variables, and leaving it out would make its
# tables look absent rather than not extracted.
# Unknown.pm holds the table for maker notes that match no maker's Condition.
# Photoshop.pm and IPTC.pm read the APP13 segment many Canon JPEGs carry, and
# MPF.pm the APP2 MPF segment; IPTC and MPF also add Composite tags.
# ICC_Profile.pm reads the APP2 ICC_Profile segment and Exif's ICC_Profile tag.
# PhotoMechanic.pm holds the table for XMP in Photo Mechanic's namespace.
# PrintIM.pm reads IFD0's PrintIM tag and the one in many makers' notes.
# APP12.pm and Scalado.pm read the JPEG APP12 and APP4 "SCALADO" segments
# (Scalado.pm uses PLIST.pm).
# QuickTime.pm's MovieHeader table is the milestone's second ProcessBinaryData
# check. QuickTimeStream.pl, like XMP2.pl, holds tables GetTagTable loads on
# demand (QuickTime::Stream) and changes none of QuickTime.pm's variables.
# Nikon.pm reads Nikon's maker notes; it uses NikonCustom.pm. Its
# NikonSettings tag needs NikonSettings.pm, and its NikonCaptureData tag
# NikonCapture.pm.
# Charset.pm holds %csType, which Decode reads for UTF-16 text such as
# Photoshop VersionInfo's. Charset/Latin.pm adds the translation table for the
# text of PNG and RIFF files, and Charset/MacRoman.pm the one for QuickTime's;
# the others under Charset/ are not in the slice.
# Sony.pm reads Sony's maker notes. It uses Minolta.pm, whose lens table it
# copies into its own while loading; the DSLR-A100 also has a Minolta block.
# Microsoft.pm holds the tables for XMP in Microsoft Photo's namespaces and for
# Exif's StitchInfo.
# ARW files hold a block in Minolta's raw format (MinoltaRaw.pm) and a
# directory for Sony's Image Data Converter (SonyIDC.pm).
# Olympus.pm reads Olympus's maker notes, and Epson's and some of Sony's,
# Minolta's and Pentax's.
# FujiFilm.pm reads FujiFilm's maker notes, which some Leica, Minolta, Sharp
# and GE models share, and RAF files.
# Panasonic.pm reads Panasonic's maker notes, and Leica's. PanasonicRaw.pm
# reads their RAW, RW2 and RWL files.
# FlashPix.pm reads the FPXR segments of JPEG files. It uses ASF.pm, which reads
# ASF, WMV and WMA files and uses RIFF.pm, which adds Composite tags while
# loading.
# GE.pm reads the maker notes of some General Imaging cameras.
# Samsung.pm reads Samsung's maker notes and JPEG trailer. It uses JSON.pm,
# whose sub reads some trailer entries, and which uses Import.pm.
# HP.pm reads HP's maker notes, which many other makes share, and the JPEG APP6
# "TDHD" segment. Pentax.pm reads Pentax's maker notes, which some Samsung and
# Ricoh models share, and uses HP.pm.
# Apple.pm reads Apple's maker notes. It uses PLIST.pm, which reads the binary
# property lists in them, property list files and AAE files.
# Kodak.pm reads Kodak's maker notes, which some HP, Pentax and Minolta models
# share, the Kodak directories of raw files and the JPEG APP3 "Meta" segment.
# Motorola.pm reads Motorola's maker notes.
# Google.pm holds the tables for XMP in Google's namespaces. The tables for its
# HDR+ maker notes come with it, but no ported sub reads those.
# MWG.pm holds the tables for XMP face regions, hierarchical keywords and
# collections. Its Composite table comes with it, but nothing uses that:
# MWG::Load, which adds it to ExifTool's, isn't ported.
# JVC.pm and Sanyo.pm read those makers' notes. Ricoh.pm reads Ricoh's, and the
# JPEG APP5 "RMETA" segment. Casio.pm reads Casio's, which some Concord and
# Pentax models share, and the JPEG APP1 "QVCI" segment. Sigma.pm reads Sigma's,
# and names the Sigma lenses that Sony cameras report through an adapter.
# DJI.pm reads DJI's maker notes, debug information, thermal parameters and
# XMP. It uses Protobuf.pm, whose subs read only the telemetry in DJI's videos
# and aren't ported.
# Font.pm names the Macintosh languages of QuickTime tracks. Its tables come
# with it, but no ported sub reads those.
# PNG.pm reads PNG files.
# BMP.pm reads BMP files, and its tables describe the bitmap header of an AVI
# file's video stream.
# GIF.pm reads GIF files.
# FLIR.pm reads the maker notes of FLIR's cameras, the JPEG APP1 "FLIR" segment,
# FFF, SEQ and FPF files, and the user data of FLIR's MP4 videos.
# SigmaRaw.pm reads Sigma's X3F files. It uses Sigma.pm, for its lens names.
# CanonRaw.pm reads CRW files, and the JPEG APP0 "HEAPJPGM" segment.
# Jpeg2000.pm reads JPEG 2000 and JPEG XL files, and the JUMBF boxes that hold
# C2PA data in JPEG, PNG and other files. The CBOR in those boxes needs CBOR.pm,
# which uses JSON.pm.
# GeoTiff.pm reads the map coordinates of TIFF and JPEG 2000 files.
# Qualcomm.pm reads the JPEG APP4 and APP7 segments of phones with Qualcomm's
# camera software.
# PLUS.pm holds the table for XMP in the namespace of the Picture Licensing
# Universal System.
# GoPro.pm reads the JPEG APP6 "GoPro" segment and the GPMF box of GoPro's
# videos. The tables of their timed metadata come with it, but no ported sub
# reads those.
# APE.pm, ISO.pm, ID3.pm and MPEG.pm are loaded for every file that its own
# type's reader refuses, while ExtractInfo tries the other types. Loading them
# adds their Composite tags; no ported sub reads files of the first three.
# MPEG.pm reads MPEG-1 and MPEG-2 files, and the audio and video in M2TS files.
# DNG.pm reads the private data that Adobe's converter writes in DNG files, and
# the parts of an original raw file inside one.
# M2TS.pm reads AVCHD video, and H264.pm the camera's information in it.
# Matroska.pm reads MKV, MKA, MKS and WebM files.
# MNG.pm holds the tables for the chunks of MNG and JNG files, which PNG.pm reads.
# Other.pm reads Portable FloatMap files, and is loaded for every file that the
# readers of the types before it refuse.
# Radiance.pm reads Radiance RGBE files.
# ICO.pm reads Windows icons and cursors.
# PCX.pm reads PC Paintbrush files.
# OpenEXR.pm reads OpenEXR files.
our @MODULES = qw(
  Image::ExifTool::Exif
  Image::ExifTool::GPS
  Image/ExifTool/XMPStruct.pl
  Image/ExifTool/XMP2.pl
  Image::ExifTool::Shortcuts
  Image::ExifTool::MakerNotes
  Image::ExifTool::Unknown
  Image::ExifTool::Canon
  Image::ExifTool::CanonCustom
  Image::ExifTool::Nikon
  Image::ExifTool::NikonSettings
  Image::ExifTool::JPEG
  Image::ExifTool::Photoshop
  Image::ExifTool::IPTC
  Image::ExifTool::MPF
  Image::ExifTool::ICC_Profile
  Image::ExifTool::PhotoMechanic
  Image::ExifTool::PrintIM
  Image::ExifTool::APP12
  Image::ExifTool::Scalado
  Image::ExifTool::QuickTime
  Image/ExifTool/QuickTimeStream.pl
  Image::ExifTool::Charset
  Image::ExifTool::Charset::Latin
  Image::ExifTool::Charset::MacRoman
  Image::ExifTool::Sony
  Image::ExifTool::Microsoft
  Image::ExifTool::MinoltaRaw
  Image::ExifTool::SonyIDC
  Image::ExifTool::NikonCapture
  Image::ExifTool::Olympus
  Image::ExifTool::FujiFilm
  Image::ExifTool::Panasonic
  Image::ExifTool::PanasonicRaw
  Image::ExifTool::RIFF
  Image::ExifTool::ASF
  Image::ExifTool::FlashPix
  Image::ExifTool::GE
  Image::ExifTool::Samsung
  Image::ExifTool::HP
  Image::ExifTool::Pentax
  Image::ExifTool::Apple
  Image::ExifTool::Kodak
  Image::ExifTool::Motorola
  Image::ExifTool::Google
  Image::ExifTool::JVC
  Image::ExifTool::Sanyo
  Image::ExifTool::MWG
  Image::ExifTool::Ricoh
  Image::ExifTool::Casio
  Image::ExifTool::Sigma
  Image::ExifTool::Protobuf
  Image::ExifTool::DJI
  Image::ExifTool::Font
  Image::ExifTool::PNG
  Image::ExifTool::BMP
  Image::ExifTool::GIF
  Image::ExifTool::FLIR
  Image::ExifTool::SigmaRaw
  Image::ExifTool::CanonRaw
  Image::ExifTool::Jpeg2000
  Image::ExifTool::CBOR
  Image::ExifTool::GeoTiff
  Image::ExifTool::Qualcomm
  Image::ExifTool::PLUS
  Image::ExifTool::GoPro
  Image::ExifTool::APE
  Image::ExifTool::ISO
  Image::ExifTool::ID3
  Image::ExifTool::MPEG
  Image::ExifTool::DNG
  Image::ExifTool::M2TS
  Image::ExifTool::H264
  Image::ExifTool::Matroska
  Image::ExifTool::MNG
  Image::ExifTool::Other
  Image::ExifTool::Radiance
  Image::ExifTool::ICO
  Image::ExifTool::PCX
  Image::ExifTool::OpenEXR
);

# Packages whose variables are dumped, one JSON file each. ExifTool.pm declares
# tables in Image::ExifTool::JPEG and Image::ExifTool::JFIF as well as its own.
# In load order: the extractor keeps a value shared between packages in the
# file of the first of them.
our @PACKAGES = qw(
  Image::ExifTool
  Image::ExifTool::JFIF
  Image::ExifTool::Exif
  Image::ExifTool::GPS
  Image::ExifTool::XMP
  Image::ExifTool::Shortcuts
  Image::ExifTool::MakerNotes
  Image::ExifTool::Unknown
  Image::ExifTool::Canon
  Image::ExifTool::CanonCustom
  Image::ExifTool::NikonCustom
  Image::ExifTool::Nikon
  Image::ExifTool::NikonSettings
  Image::ExifTool::JPEG
  Image::ExifTool::Photoshop
  Image::ExifTool::IPTC
  Image::ExifTool::MPF
  Image::ExifTool::ICC_Profile
  Image::ExifTool::PhotoMechanic
  Image::ExifTool::PrintIM
  Image::ExifTool::APP12
  Image::ExifTool::PLIST
  Image::ExifTool::Scalado
  Image::ExifTool::QuickTime
  Image::ExifTool::Charset
  Image::ExifTool::Minolta
  Image::ExifTool::Sony
  Image::ExifTool::Microsoft
  Image::ExifTool::MinoltaRaw
  Image::ExifTool::SonyIDC
  Image::ExifTool::NikonCapture
  Image::ExifTool::Olympus
  Image::ExifTool::FujiFilm
  Image::ExifTool::Panasonic
  Image::ExifTool::PanasonicRaw
  Image::ExifTool::RIFF
  Image::ExifTool::ASF
  Image::ExifTool::FlashPix
  Image::ExifTool::GE
  Image::ExifTool::Import
  Image::ExifTool::JSON
  Image::ExifTool::Samsung
  Image::ExifTool::HP
  Image::ExifTool::Pentax
  Image::ExifTool::Apple
  Image::ExifTool::Kodak
  Image::ExifTool::Motorola
  Image::ExifTool::Google
  Image::ExifTool::JVC
  Image::ExifTool::Sanyo
  Image::ExifTool::MWG
  Image::ExifTool::Ricoh
  Image::ExifTool::Casio
  Image::ExifTool::Sigma
  Image::ExifTool::Protobuf
  Image::ExifTool::DJI
  Image::ExifTool::Font
  Image::ExifTool::PNG
  Image::ExifTool::BMP
  Image::ExifTool::GIF
  Image::ExifTool::FLIR
  Image::ExifTool::SigmaRaw
  Image::ExifTool::CanonRaw
  Image::ExifTool::Jpeg2000
  Image::ExifTool::CBOR
  Image::ExifTool::GeoTiff
  Image::ExifTool::Qualcomm
  Image::ExifTool::PLUS
  Image::ExifTool::GoPro
  Image::ExifTool::APE
  Image::ExifTool::ISO
  Image::ExifTool::ID3
  Image::ExifTool::MPEG
  Image::ExifTool::DNG
  Image::ExifTool::M2TS
  Image::ExifTool::H264
  Image::ExifTool::Matroska
  Image::ExifTool::MNG
  Image::ExifTool::Other
  Image::ExifTool::Radiance
  Image::ExifTool::ICO
  Image::ExifTool::PCX
  Image::ExifTool::OpenEXR
);

# Package variables, and file-scope lexicals that subs use ("my $Pkg::name"),
# left out of the dump, with the reason. Each must exist.
our %EXCLUDED = (
    '$Image::ExifTool::configFile' =>
      "set to '' by load() so that no ~/.ExifTool_config changes the tables",
    '@Image::ExifTool::EXPORT_OK' =>
      'Exporter list built from keys %EXPORT_TAGS, so its order changes from run to run',
    '%Image::ExifTool::Nikon::buttonsZ8' =>
      'imported: the same hash as %Image::ExifTool::NikonCustom::buttonsZ8',
    '%Image::ExifTool::Nikon::buttonsZ9' =>
      'imported: the same hash as %Image::ExifTool::NikonCustom::buttonsZ9',
    'my $Image::ExifTool::Protobuf::intMax' =>
      "above the signed 64-bit range, which the files can't hold; only ProcessProtobuf, which isn't ported, uses it",
    'my $Image::ExifTool::Protobuf::int64sMin' =>
      "above the signed 64-bit range, which the files can't hold; only ProcessProtobuf, which isn't ported, uses it",
    'my %Image::ExifTool::ID3::otherTable' =>
      'its keys are the addresses of tables, which differ in each run; only ProcessID3v2, which isn\'t ported, uses it',
);

# Subs that module bodies call while loading and that the engine ports (T3).
# They are replaced by recorders during the load so the dumped tables are the
# declared ones; the recorded calls are dumped instead.
#   AddCompositeTags (ExifTool.pm) copies a module's Composite table into the
#   global %Image::ExifTool::Composite, rewriting each tag info (TagID, Table,
#   Groups, Require). Which modules have been loaded decides its result, so it
#   is runtime behavior, not table data.
our @LOAD_TIME_SUBS = qw(Image::ExifTool::AddCompositeTags);

# Load the slice. Returns a hash ref: package => [ [sub, args...], ... ], the
# load-time calls each package made, in order.
sub load {
    unshift @INC, $EXIFTOOL_LIB;
    # ExifTool.pm loads ~/.ExifTool_config at the end of its body unless this
    # is the empty string.
    no warnings 'once';
    $Image::ExifTool::configFile = '';
    require Image::ExifTool;
    my %calls;
    for my $sub (@LOAD_TIME_SUBS) {
        no strict 'refs';
        no warnings 'redefine';
        my $proto = prototype($sub);
        my $recorder = sub {
            my ($pkg) = caller;
            push @{ $calls{$pkg} }, [ $sub, @_ ];
        };
        *{$sub} = defined $proto ? Sub::Util::set_prototype( $proto, $recorder ) : $recorder;
    }
    for my $module (@MODULES) {
        my $ok = $module =~ /\.pl$/ ? eval { require $module; 1 } : eval "require $module; 1";
        $ok or die "require $module: $@";
    }
    check_packages();
    return \%calls;
}

# Fail if a package outside @PACKAGES holds data after the load: the slice
# would be missing tables.
sub check_packages {
    my %listed = map { $_ => 1 } @PACKAGES;
    my @stray;
    my @todo = ('Image');
    while ( my $pkg = shift @todo ) {
        no strict 'refs';
        my $stash = \%{"${pkg}::"};
        for my $name ( sort keys %$stash ) {
            if ( $name =~ /^(.*)::$/ ) { push @todo, "${pkg}::$1"; next }
            next if $listed{$pkg};
            my $glob = $stash->{$name};
            next unless ref \$glob eq 'GLOB';
            my $has = ( *{$glob}{HASH} && %{ *{$glob}{HASH} } )
              || ( *{$glob}{ARRAY} && @{ *{$glob}{ARRAY} } )
              || defined ${ *{$glob}{SCALAR} };
            push @stray, "${pkg}::$name" if $has;
        }
    }
    die "Packages outside \@Slice::PACKAGES hold data: @stray\n" if @stray;
}

require Sub::Util;

1;
