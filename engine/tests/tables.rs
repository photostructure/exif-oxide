//! Tag tables decoded from engine/data/tables, checked against values Perl
//! holds after loading vendored ExifTool 13.59. Each expected value names the
//! command that printed it (run from the repository root; `L` is
//! `third-party/exiftool/lib`).

use exif_oxide_engine::tables::{
    self, CodeRef, Conv, Directive, NotExtracted, PerlData, TagEntry, TagInfoKey,
};

fn table(name: &str) -> tables::TagTable {
    tables::get_tag_table(name)
        .expect("package is embedded")
        .unwrap_or_else(|| panic!("no table {name}"))
}

fn info(entry: TagEntry) -> tables::TagInfo {
    match entry {
        TagEntry::Info(info) => info,
        other => panic!("expected one tag info, got {other:?}"),
    }
}

fn s(data: &PerlData) -> &[u8] {
    data.follow().as_str().expect("string").as_bytes()
}

// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::Exif; my $t=\%Image::ExifTool::Exif::Main;
//   print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t)'      => 597
#[test]
fn exif_main_has_every_entry() {
    assert_eq!(table("Image::ExifTool::Exif::Main").entries().count(), 597);
}

// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::Exif;
//   print $Image::ExifTool::Exif::Main{0xa300}{PrintConv}{"\x03\0\0\0"}'      => Sigma Digital Camera
#[test]
fn binary_hash_keys_survive() {
    let file_source = info(
        table("Image::ExifTool::Exif::Main")
            .entry(b"41728")
            .unwrap(),
    );
    assert_eq!(file_source.name().unwrap().as_bytes(), b"FileSource");
    let Some(Conv::Hash(print_conv)) = file_source.print_conv() else {
        panic!("FileSource PrintConv is a hash")
    };
    assert_eq!(
        s(print_conv.get(b"\x03\0\0\0").unwrap()),
        b"Sigma Digital Camera"
    );
}

// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::Canon; my $t=\%Image::ExifTool::Canon::CameraSettings;
//   print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t), " $$t{FORMAT} $$t{FIRST_ENTRY} $$t{1}{Name} ",
//   join(",", map {"$_=$$t{1}{PrintConv}{$_}"} sort keys %{$$t{1}{PrintConv}})'
//   => 40 int16s 1 MacroMode 1=Macro,2=Normal
#[test]
fn canon_camera_settings_directives_and_entries() {
    let t = table("Image::ExifTool::Canon::CameraSettings");
    assert_eq!(t.entries().count(), 40);
    assert_eq!(s(t.directive(Directive::Format).unwrap()), b"int16s");
    assert_eq!(
        t.directive(Directive::FirstEntry).unwrap().as_int(),
        Some(1)
    );
    assert_eq!(
        t.directive(Directive::ProcessProc).unwrap().as_code(),
        Some(&CodeRef::Named("Image::ExifTool::ProcessBinaryData".into()))
    );
    let macro_mode = info(t.entry(b"1").unwrap());
    assert_eq!(macro_mode.name().unwrap().as_bytes(), b"MacroMode");
    let Some(Conv::Hash(pc)) = macro_mode.print_conv() else {
        panic!("hash PrintConv")
    };
    let pairs: Vec<_> = pc.iter().map(|(k, v)| (k.as_bytes(), s(v))).collect();
    assert_eq!(pairs, vec![(&b"1"[..], &b"Macro"[..]), (b"2", b"Normal")]);
}

// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::MakerNotes; my $m=\@Image::ExifTool::MakerNotes::Main;
//   print scalar(@$m), " $$m[0]{Name} [$$m[0]{Condition}] W=$$m[0]{Writable} B=$$m[0]{Binary}\n";
//   print "$$m[2]{Name} [$$m[2]{Condition}] $$m[2]{SubDirectory}{TagTable}\n"; require Image::ExifTool::Exif;
//   print \@Image::ExifTool::MakerNotes::Main == $Image::ExifTool::Exif::Main{0x927c} ? "same\n":"diff\n"'
//   => 94 MakerNoteApple [$$valPt =~ /^Apple iOS\0/] W=undef B=1
//      MakerNoteCanon [$$self{Make} =~ /^Canon/] Image::ExifTool::Canon::Main
//      same
#[test]
fn maker_notes_variants_carry_post_load_fields() {
    let TagEntry::Variants(variants) = table("Image::ExifTool::Exif::Main")
        .entry(b"37500")
        .unwrap()
    else {
        panic!("0x927c is a variant list")
    };
    assert_eq!(variants.len(), 94);
    let apple = variants.get(0);
    assert_eq!(apple.name().unwrap().as_bytes(), b"MakerNoteApple");
    assert_eq!(
        apple.condition().unwrap().as_bytes(),
        b"$$valPt =~ /^Apple iOS\\0/"
    );
    // Set by MakerNotes.pm's loop after the array is declared.
    assert_eq!(s(apple.get(TagInfoKey::Writable).unwrap()), b"undef");
    assert_eq!(apple.get(TagInfoKey::Binary).unwrap().as_int(), Some(1));
    let canon = variants.get(2);
    assert_eq!(canon.name().unwrap().as_bytes(), b"MakerNoteCanon");
    assert_eq!(
        canon.condition().unwrap().as_bytes(),
        b"$$self{Make} =~ /^Canon/"
    );
    let sub_dir = canon.sub_directory().unwrap();
    assert_eq!(
        sub_dir.tag_table().unwrap().as_bytes(),
        b"Image::ExifTool::Canon::Main"
    );
    // The Exif::Main entry is the package array itself, not a copy.
    let var = tables::package_var("@Image::ExifTool::MakerNotes::Main")
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(variants.raw(), var.as_array().unwrap()));
}

// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::Exif; my $t=\%Image::ExifTool::Exif::Main;
//   my $v=$$t{0x122}{PrintConv}; print join(" ", map {"$_=$$v{$_}"} sort keys %$v), " ",
//   (B::svref_2object(\$$v{4})->FLAGS & B::SVf_IOK) ? "int" : "float", " ", $$t{0x122}{Name}' -MB
//   => 1=0.1 2=0.001 3=0.0001 4=1e-05 5=1e-06 float GrayResponseUnit
#[test]
fn floats_stay_floats() {
    let unit = info(table("Image::ExifTool::Exif::Main").entry(b"290").unwrap());
    assert_eq!(unit.name().unwrap().as_bytes(), b"GrayResponseUnit");
    let Some(Conv::Hash(pc)) = unit.print_conv() else {
        panic!("hash PrintConv")
    };
    assert_eq!(pc.get(b"4"), Some(&PerlData::Float(1e-05)));
    assert_eq!(pc.get(b"1"), Some(&PerlData::Float(0.1)));
}

// perl -I$L -MImage::ExifTool -MB -e 'require Image::ExifTool::GPS; my $cv=B::svref_2object(
//   $Image::ExifTool::GPS::Main{1}{PrintConv}{OTHER}); my $op=$cv->START; $op=$op->next while ref $op ne "B::COP";
//   print $cv->FILE, ":", $op->line'
//   => third-party/exiftool/lib/Image/ExifTool/GPS.pm:27
#[test]
fn anonymous_subs_are_named_by_location() {
    let lat_ref = info(table("Image::ExifTool::GPS::Main").entry(b"1").unwrap());
    let Some(Conv::Hash(pc)) = lat_ref.print_conv() else {
        panic!("hash PrintConv")
    };
    assert_eq!(
        pc.get(b"OTHER").unwrap().as_code(),
        Some(&CodeRef::Anon {
            file: "Image/ExifTool/GPS.pm".into(),
            line: 27
        })
    );
}

// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::GPS; my $t=\%Image::ExifTool::GPS::Main;
//   print $$t{1}{PrintConv} == $$t{19}{PrintConv} ? "same" : "diff", " ",
//   $$t{1}{PrintConv} == $$t{3}{PrintConv} ? "same" : "diff"'      => same diff
#[test]
fn shared_lookup_hashes_keep_their_identity() {
    let gps = table("Image::ExifTool::GPS::Main");
    let pc = |id: &[u8]| match info(gps.entry(id).unwrap()).print_conv() {
        Some(Conv::Hash(h)) => h as *const _,
        other => panic!("hash PrintConv, got {other:?}"),
    };
    assert_eq!(pc(b"1"), pc(b"19"));
    assert_ne!(pc(b"1"), pc(b"3"));
}

// The global Composite table as ExifTool.pm declares it, and the
// AddCompositeTags calls each module makes while loading:
// grep -n "^Image::ExifTool::AddCompositeTags" $L/Image/ExifTool/{Exif,GPS,Canon}.pm
//   => Exif.pm:...('Image::ExifTool::Exif'); GPS.pm:...('Image::ExifTool::GPS'); Canon.pm:...('Image::ExifTool::Canon')
#[test]
fn composite_tables_are_as_declared() {
    let global = table("Image::ExifTool::Composite");
    assert_eq!(global.entries().count(), 0);
    assert_eq!(
        s(global.directive(Directive::TableName).unwrap()),
        b"Image::ExifTool::Composite"
    );
    assert_eq!(
        table("Image::ExifTool::Canon::Composite").entries().count(),
        13
    );
    let calls = tables::load_time_calls("Image::ExifTool::Canon").unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].sub, "Image::ExifTool::AddCompositeTags");
    assert_eq!(calls[0].args.len(), 1);
    assert_eq!(calls[0].args[0].as_bytes(), b"Image::ExifTool::Canon");
    assert!(tables::load_time_calls("Image::ExifTool::CanonCustom")
        .unwrap()
        .is_empty());
}

#[test]
fn lookups_outside_the_slice_say_so() {
    assert_eq!(
        tables::get_tag_table("Image::ExifTool::NoSuchModule::Main").unwrap_err(),
        NotExtracted {
            package: "Image::ExifTool::NoSuchModule".into()
        }
    );
    // Perl's GetTagTable returns undef for a missing table in a loaded module.
    assert!(tables::get_tag_table("Image::ExifTool::Canon::NoSuchTable")
        .unwrap()
        .is_none());
    // An array is not a tag table.
    assert!(tables::get_tag_table("Image::ExifTool::MakerNotes::Main")
        .unwrap()
        .is_none());
}

// perl -I$L -MImage::ExifTool -e 'print join " ", sort keys %Image::ExifTool::specialTags'
#[test]
fn directives_are_exactly_special_tags() {
    let special = tables::package_var("%Image::ExifTool::specialTags")
        .unwrap()
        .unwrap();
    let mut from_perl: Vec<&[u8]> = special
        .as_hash()
        .unwrap()
        .iter()
        .map(|(k, _)| k.as_bytes())
        .collect();
    from_perl.sort();
    let mut ours: Vec<&[u8]> = Directive::ALL.iter().map(|d| d.name().as_bytes()).collect();
    ours.sort();
    assert_eq!(ours, from_perl);
}

// perl engine/extract/validate_tables.pl | tail -1
//   => OK: 1083 tag tables, 19176 entries, 20151 tag infos, 362 variant lists; ...
#[test]
fn every_tag_table_in_the_slice_decodes() {
    let (mut n_tables, mut n_entries, mut n_infos, mut n_lists) = (0, 0, 0, 0);
    for name in tables::tag_table_names() {
        let t = table(name);
        n_tables += 1;
        for (_, entry) in t.entries() {
            n_entries += 1;
            match entry {
                TagEntry::Name(_) | TagEntry::Info(_) => n_infos += 1,
                TagEntry::Variants(v) => {
                    n_lists += 1;
                    n_infos += v.len();
                }
            }
        }
    }
    assert_eq!(
        (n_tables, n_entries, n_infos, n_lists),
        (1083, 19176, 20151, 362)
    );
}

// Sony.pm fills %sonyLensTypes from Minolta.pm's lens types while it loads
// (SortLensTypes orders the 5-digit IDs), and later IDs share 4 digits:
// perl -I$L -MImage::ExifTool -MImage::ExifTool::Sony -e 'my %t=%Image::ExifTool::Sony::sonyLensTypes;
//   print scalar(keys %t), " ", scalar(keys %Image::ExifTool::Minolta::minoltaLensTypes);
//   print " [$t{$_}]" for 2551, "2551.1", 25511;
//   print " ", scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %Image::ExifTool::Sony::Main)'
#[test]
fn sony_lens_types_are_filled_in_from_minolta() {
    let types = |id: &str| tables::package_var(id).unwrap().unwrap().as_hash().unwrap();
    let sony = types("%Image::ExifTool::Sony::sonyLensTypes");
    assert_eq!(sony.len(), 433);
    let minolta = types("%Image::ExifTool::Minolta::minoltaLensTypes");
    assert_eq!(minolta.len(), 297);
    for (id, lens) in [
        ("2551", "Minolta AF 35-70mm F4 or Other Lens"),
        ("2551.1", "Sigma UC AF 28-70mm F3.5-4.5"),
        ("25511", "Minolta AF 35-70mm F4 or Other Lens"),
    ] {
        assert_eq!(s(sony.get(id.as_bytes()).unwrap()), lens.as_bytes(), "{id}");
    }
    let main = table("Image::ExifTool::Sony::Main");
    assert_eq!(main.entries().count(), 114);
    for (package, calls) in [
        ("Image::ExifTool::Minolta", 0),
        ("Image::ExifTool::Sony", 1),
    ] {
        assert_eq!(tables::load_time_calls(package).unwrap().len(), calls);
    }
}

#[test]
fn embedded_files_match_the_data_directory() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/data/tables");
    let mut on_disk: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|f| f.ends_with(".json"))
        .collect();
    on_disk.sort();
    let mut embedded: Vec<String> = tables::embedded_packages()
        .map(|p| format!("{}.json", p.replace("::", "-")))
        .collect();
    embedded.sort();
    assert_eq!(embedded, on_disk);
    // The data must come from the vendored ExifTool, not an older checkout.
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../third-party/exiftool/lib/Image/ExifTool.pm"
    ))
    .unwrap();
    let vendored = source
        .lines()
        .find_map(|l| l.strip_prefix("$VERSION = '")?.strip_suffix("';"))
        .unwrap();
    for package in tables::embedded_packages() {
        assert_eq!(tables::exiftool_version(package).unwrap(), vendored);
    }
}

// File-scope `my` tables that ExifTool.pm's subs read.
// perl -MPadWalker=closed_over -I$L -MImage::ExifTool -e 'my $h=closed_over(\&Image::ExifTool::ProcessJPEG);
//   print scalar(keys %{$h->{"%markerLenBytes"}}), "\n"; my $r=closed_over(\&Image::ExifTool::ReadValue);
//   print scalar(keys %{$r->{"%readValueProc"}}), " ", $r->{"%formatSize"}{int16s}, "\n"'
//   => 35
//      24 2
#[test]
fn captured_lexicals_are_extracted() {
    let lexical = |id: &str| tables::package_var(id).unwrap().unwrap().as_hash().unwrap();
    assert_eq!(lexical("my %Image::ExifTool::markerLenBytes").len(), 35);
    assert_eq!(lexical("my %Image::ExifTool::readValueProc").len(), 24);
    assert_eq!(
        lexical("my %Image::ExifTool::formatSize").get(b"int16s"),
        Some(&PerlData::Int(2))
    );
}

// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::Exif; print $Image::ExifTool::Extra{Error}{Groups}{2}'
//   => ExifTool   (the hash is ExifTool.pm's `my %allGroupsExifTool`)
#[test]
fn references_to_lexicals_resolve_to_them() {
    let error = info(table("Image::ExifTool::Extra").entry(b"Error").unwrap());
    let groups = error.groups().unwrap();
    assert_eq!(s(groups.get(b"2").unwrap()), b"ExifTool");
    let lexical = tables::package_var("my %Image::ExifTool::allGroupsExifTool")
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(groups, lexical.as_hash().unwrap()));
}

// perl -I$L -MImage::ExifTool -e 'print *{ (grep { $$_[0] eq "TextOut" }
//   @{ Image::ExifTool::AvailableOptions() })[0][1] }'   => *main::STDOUT
// (AvailableOptions returns \@availableOptions.)
#[test]
fn glob_references_are_named() {
    let options = tables::package_var("my @Image::ExifTool::availableOptions")
        .unwrap()
        .unwrap();
    let text_out = options
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_array().unwrap())
        .find(|o| s(o.get(0).unwrap()) == b"TextOut")
        .unwrap();
    assert_eq!(
        text_out.get(1),
        Some(&PerlData::GlobRef("*main::STDOUT".into()))
    );
}

// perl -MPadWalker=closed_over -I$L -MImage::ExifTool -e 'my $r = closed_over(
//   \&Image::ExifTool::AddTagToTable)->{q($purgeFlag)}; print ref($$r) ? "ref" : "plain $$r"'
//   => plain 0
#[test]
fn lexical_scalars_are_their_values() {
    let purge_flag = tables::package_var("my $Image::ExifTool::purgeFlag")
        .unwrap()
        .unwrap();
    assert_eq!(purge_flag, &PerlData::Int(0));
}

// The exiftool script requires XMPStruct.pl under -struct, which loads XMP.pm.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::XMP; my $t=\%Image::ExifTool::XMP::Composite;
//   print join(" ", sort grep { !$Image::ExifTool::specialTags{$_} } keys %$t)'
//   => Flash GPSDestLatitudeRef GPSDestLongitudeRef GPSLatitudeRef GPSLongitudeRef LensID
// grep -n "^Image::ExifTool::AddCompositeTags" $L/Image/ExifTool/{XMP.pm,XMPStruct.pl,XMP2.pl,Shortcuts.pm}
//   => $L/Image/ExifTool/XMP.pm:2846:Image::ExifTool::AddCompositeTags('Image::ExifTool::XMP');
#[test]
fn xmp_composite_table_and_its_load_time_call() {
    let names: Vec<&[u8]> = table("Image::ExifTool::XMP::Composite")
        .entries()
        .map(|(k, _)| k.as_bytes())
        .collect();
    assert_eq!(
        names,
        [
            &b"Flash"[..],
            b"GPSDestLatitudeRef",
            b"GPSDestLongitudeRef",
            b"GPSLatitudeRef",
            b"GPSLongitudeRef",
            b"LensID"
        ]
    );
    let calls = tables::load_time_calls("Image::ExifTool::XMP").unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].sub, "Image::ExifTool::AddCompositeTags");
    assert_eq!(calls[0].args[0].as_bytes(), b"Image::ExifTool::XMP");
}

// GetTagTable loads XMP2.pl for the namespaces it defines.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::XMP; require "Image/ExifTool/XMP2.pl";
//   my $t=\%Image::ExifTool::XMP::iptcExt; print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t),
//   " $$t{NAMESPACE}"'      => 115 Iptc4xmpExt
#[test]
fn xmp2_tables_are_embedded() {
    let t = table("Image::ExifTool::XMP::iptcExt");
    assert_eq!(t.entries().count(), 115);
    assert_eq!(
        s(t.directive(Directive::Namespace).unwrap()),
        b"Iptc4xmpExt"
    );
}

// ParseArguments -> ExpandShortcuts requires Image::ExifTool::Shortcuts.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::Shortcuts; my $m=\%Image::ExifTool::Shortcuts::Main;
//   print scalar(keys %$m), " ", join(",", @{$$m{Common}}[0..2])'      => 11 FileName,FileSize,Model
#[test]
fn shortcuts_are_embedded() {
    let main = tables::package_var("%Image::ExifTool::Shortcuts::Main")
        .unwrap()
        .unwrap()
        .as_hash()
        .unwrap();
    assert_eq!(main.len(), 11);
    let common: Vec<&[u8]> = main
        .get(b"Common")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .take(3)
        .map(s)
        .collect();
    assert_eq!(common, [&b"FileName"[..], b"FileSize", b"Model"]);
}

// APP13 (Photoshop IRB with IPTC) and APP2 MPF segments of Canon JPEGs.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::Photoshop; my $t=\%Image::ExifTool::Photoshop::Main;
//   print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t), " $$t{0x0404}{Name} $$t{0x0404}{SubDirectory}{TagTable}"'
//   => 86 IPTCData Image::ExifTool::IPTC::Main
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::IPTC; my $t=\%Image::ExifTool::IPTC::ApplicationRecord;
//   print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t), " $$t{25}{Name}"'      => 70 Keywords
#[test]
fn photoshop_and_iptc_tables_are_embedded() {
    let photoshop = table("Image::ExifTool::Photoshop::Main");
    assert_eq!(photoshop.entries().count(), 86);
    let iptc_data = info(photoshop.entry(b"1028").unwrap());
    assert_eq!(iptc_data.name().unwrap().as_bytes(), b"IPTCData");
    assert_eq!(
        iptc_data
            .sub_directory()
            .unwrap()
            .tag_table()
            .unwrap()
            .as_bytes(),
        b"Image::ExifTool::IPTC::Main"
    );
    let record = table("Image::ExifTool::IPTC::ApplicationRecord");
    assert_eq!(record.entries().count(), 70);
    assert_eq!(
        info(record.entry(b"25").unwrap())
            .name()
            .unwrap()
            .as_bytes(),
        b"Keywords"
    );
}

// XMP in Photo Mechanic's namespace (XMP::Main's photomech entry). ColorClass
// has the same PrintConv hash, `my %colorClasses`, in two tables.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::PhotoMechanic;
//   my ($m, $s, $x) = map { \%{"Image::ExifTool::PhotoMechanic::$_"} } qw(Main SoftEdit XMP);
//   for my $t ($m, $s, $x) { print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t), " " }
//   print $$s{222}{PrintConv} == $$x{ColorClass}{PrintConv} ? "same" : "diff",
//   " $$x{ColorClass}{PrintConv}{8} ", join("=", %{$$x{NAMESPACE}})'
//   => 1 19 8 same 8 (Trash) photomechanic=http://ns.camerabits.com/photomechanic/1.0/
// grep -c AddCompositeTags $L/Image/ExifTool/PhotoMechanic.pm      => 0
#[test]
fn photomechanic_tables_are_embedded() {
    let entries = |t: &str| {
        table(&format!("Image::ExifTool::PhotoMechanic::{t}"))
            .entries()
            .count()
    };
    assert_eq!(
        (entries("Main"), entries("SoftEdit"), entries("XMP")),
        (1, 19, 8)
    );
    let color_classes = |t: &str, id: &[u8]| {
        let t = table(&format!("Image::ExifTool::PhotoMechanic::{t}"));
        match info(t.entry(id).unwrap()).print_conv() {
            Some(Conv::Hash(h)) => h,
            other => panic!("hash PrintConv, got {other:?}"),
        }
    };
    let xmp_classes = color_classes("XMP", b"ColorClass");
    assert!(std::ptr::eq(xmp_classes, color_classes("SoftEdit", b"222")));
    assert_eq!(s(xmp_classes.get(b"8").unwrap()), b"8 (Trash)");
    let xmp = table("Image::ExifTool::PhotoMechanic::XMP");
    let namespace = xmp.directive(Directive::Namespace).unwrap();
    assert_eq!(
        s(namespace.as_hash().unwrap().get(b"photomechanic").unwrap()),
        b"http://ns.camerabits.com/photomechanic/1.0/"
    );
    assert!(tables::load_time_calls("Image::ExifTool::PhotoMechanic")
        .unwrap()
        .is_empty());
}

// The APP2 ICC_Profile segment and Exif's ICC_Profile tag. The header's three
// signature tags share one PrintConv hash, `my %manuSig`.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::ICC_Profile;
//   for my $n (qw(Main Header ColorRep ViewingConditions Measurement Chromaticity ColorantTable Metadata)) {
//     my $t = \%{"Image::ExifTool::ICC_Profile::$n"};
//     print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t), " " }
//   my $h = \%Image::ExifTool::ICC_Profile::Header;
//   print $$h{4}{PrintConv} == $$h{80}{PrintConv} ? "same" : "diff", " $$h{4}{PrintConv}{lcms}"'
//   => 158 16 4 3 5 6 7 4 same Little CMS
// grep -c AddCompositeTags $L/Image/ExifTool/ICC_Profile.pm      => 0
#[test]
fn icc_profile_tables_are_embedded() {
    for (name, entries) in [
        ("Main", 158),
        ("Header", 16),
        ("ColorRep", 4),
        ("ViewingConditions", 3),
        ("Measurement", 5),
        ("Chromaticity", 6),
        ("ColorantTable", 7),
        ("Metadata", 4),
    ] {
        let t = table(&format!("Image::ExifTool::ICC_Profile::{name}"));
        assert_eq!(t.entries().count(), entries, "{name}");
    }
    let header = table("Image::ExifTool::ICC_Profile::Header");
    let signatures = |id: &[u8]| match info(header.entry(id).unwrap()).print_conv() {
        Some(Conv::Hash(h)) => h,
        other => panic!("hash PrintConv, got {other:?}"),
    };
    let cmm_type = signatures(b"4");
    assert!(std::ptr::eq(cmm_type, signatures(b"80")));
    assert_eq!(s(cmm_type.get(b"lcms").unwrap()), b"Little CMS");
    assert!(tables::load_time_calls("Image::ExifTool::ICC_Profile")
        .unwrap()
        .is_empty());
}

// IPTC.pm and MPF.pm add Composite tags while loading.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::IPTC; require Image::ExifTool::MPF;
//   print join(",", sort grep { !$Image::ExifTool::specialTags{$_} } keys %Image::ExifTool::IPTC::Composite), " ",
//   join(",", sort grep { !$Image::ExifTool::specialTags{$_} } keys %Image::ExifTool::MPF::Composite)'
//   => DateTimeCreated,DigitalCreationDateTime MPImage
// grep -n "^Image::ExifTool::AddCompositeTags" $L/Image/ExifTool/{Photoshop,IPTC,MPF,QuickTime}.pm
//   => IPTC.pm:966:...('Image::ExifTool::IPTC'); MPF.pm:184:...('Image::ExifTool::MPF');
//      QuickTime.pm:8743:...('Image::ExifTool::QuickTime')
#[test]
fn iptc_and_mpf_composites_and_the_new_modules_load_time_calls() {
    let names = |t: &str| -> Vec<Vec<u8>> {
        table(t)
            .entries()
            .map(|(k, _)| k.as_bytes().to_vec())
            .collect()
    };
    assert_eq!(
        names("Image::ExifTool::IPTC::Composite"),
        [
            b"DateTimeCreated".to_vec(),
            b"DigitalCreationDateTime".to_vec()
        ]
    );
    assert_eq!(
        names("Image::ExifTool::MPF::Composite"),
        [b"MPImage".to_vec()]
    );
    for (package, calls) in [
        ("Image::ExifTool::Photoshop", 0),
        ("Image::ExifTool::IPTC", 1),
        ("Image::ExifTool::MPF", 1),
        ("Image::ExifTool::QuickTime", 1),
    ] {
        let made = tables::load_time_calls(package).unwrap();
        assert_eq!(made.len(), calls, "{package}");
        for call in made {
            assert_eq!(call.sub, "Image::ExifTool::AddCompositeTags");
            assert_eq!(call.args[0].as_bytes(), package.as_bytes());
        }
    }
}

// MovieHeader is milestone 1's second ProcessBinaryData check (item 8).
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::QuickTime; my $t=\%Image::ExifTool::QuickTime::MovieHeader;
//   print "$$t{FORMAT} [$$t{0}{Name}] [$$t{0}{RawConv}] [$$t{1}{Hook}] $$t{1}{Name} ",
//   scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t)'
//   => int32u [MovieHeaderVersion] [$$self{MovieHeaderVersion} = $val]
//      [$$self{MovieHeaderVersion} and $format = "int64u", $varSize += 4] CreateDate 15
#[test]
fn quicktime_movie_header_keeps_its_hook() {
    let t = table("Image::ExifTool::QuickTime::MovieHeader");
    assert_eq!(t.entries().count(), 15);
    assert_eq!(s(t.directive(Directive::Format).unwrap()), b"int32u");
    let version = info(t.entry(b"0").unwrap());
    assert_eq!(version.name().unwrap().as_bytes(), b"MovieHeaderVersion");
    match version.raw_conv().unwrap() {
        Conv::Expr(e) => assert_eq!(e.as_bytes(), b"$$self{MovieHeaderVersion} = $val"),
        other => panic!("{other:?}"),
    }
    let create = info(t.entry(b"1").unwrap());
    assert_eq!(create.name().unwrap().as_bytes(), b"CreateDate");
    assert_eq!(
        create.hook().unwrap().as_bytes(),
        br#"$$self{MovieHeaderVersion} and $format = "int64u", $varSize += 4"#
    );
}

// GetTagTable loads QuickTimeStream.pl for QuickTime::Stream.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::QuickTime; require "Image/ExifTool/QuickTimeStream.pl";
//   my $t=\%Image::ExifTool::QuickTime::Stream; print scalar(grep { !$Image::ExifTool::specialTags{$_} } keys %$t),
//   " $$t{GROUPS}{2}"'      => 59 Location
#[test]
fn quicktime_stream_tables_are_embedded() {
    let t = table("Image::ExifTool::QuickTime::Stream");
    assert_eq!(t.entries().count(), 59);
    let groups = t.directive(Directive::Groups).unwrap().as_hash().unwrap();
    assert_eq!(s(groups.get(b"2").unwrap()), b"Location");
}

// A SubDirectory ProcessProc may be a sub's name instead of a code reference.
// perl -I$L -MImage::ExifTool -e 'require Image::ExifTool::QuickTime;
//   my $p=$Image::ExifTool::QuickTime::Keys{"smartstyle-info"}{SubDirectory}{ProcessProc}; print ref(\$p), " $p"'
//   => SCALAR Image::ExifTool::PLIST::ProcessBinaryPLIST
#[test]
fn sub_directory_process_proc_may_be_a_sub_name() {
    let t = table("Image::ExifTool::QuickTime::Keys");
    let sub = info(t.entry(b"smartstyle-info").unwrap())
        .sub_directory()
        .unwrap()
        .process_proc()
        .unwrap();
    assert_eq!(
        sub,
        CodeRef::Named("Image::ExifTool::PLIST::ProcessBinaryPLIST".into())
    );
}
